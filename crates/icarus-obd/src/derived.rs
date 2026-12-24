//! Values tuning reads that the vehicle does not give by themselves (ICA-119), worked out from the ones it does:
//!
//! - **manifold vacuum**: barometric pressure less manifold pressure (standard values 33 and 0B), in inches of mercury;
//! - **air/fuel ratio** from lambda (commanded, 44, and each bank's front wide-band sensor, 24/34 and 28/38): lambda x
//!   14.7, gasoline's scale, as a wide-band gauge shows it. It is a scale for lambda, not the fuel's own ratio (E10 is
//!   chemically correct near 14.1), and every name it is shown under says "lambda x 14.7";
//! - **total fuel trim** of each bank, short term plus long term (06+07, 08+09), live;
//! - **the gear in use**, as the transmission itself reports it where a recording holds that value, and by ratio:
//!   engine speed against road speed corrected for the tires (`garage::TireSetting`), the axle ratio and the
//!   transmission's ratios.
//!
//! The ratios are the ones I enter for the vehicle from its service manual, never guessed: `gearing.toml` in the
//! vehicle's folder, a plain file I can edit by hand (`icarus garage gears`, the Tools page):
//!
//! ```toml
//! transmission = [3.5, 2.0, 1.4, 1.0, 0.75]   # each forward gear's ratio, first gear first
//! axle = 4.1              # the axle ratio in it now; left out: the one saved with the tires (garage tires)
//! tire = "265/70R17"      # left out: the installed tire saved with the tires
//! revs_per_mile = 640     # optional: the tire maker's figure, in place of the one worked out from the size
//! ```
//!
//! **What the ratio can and cannot say.** Engine speed over road speed gives the ratio between the engine and the
//! driveshaft at that moment. With the torque converter locked (or a clutch engaged) that is the gear's own ratio, and
//! it holds from row to row; so a gear is named by ratio only where the ratio seen stays within `GEAR_TOLERANCE` of one
//! gear's for `GEAR_HOLD_ROWS` rows in a row. An unlocked converter turns the engine faster than the gear gives, by an
//! amount that moves with the load: such rows name no gear ("between gears or converter slipping"). But a higher gear
//! whose converter slips *steadily* by about the step between two ratios (sixth 0.59 slipping 22 % is 0.72, fifth's
//! ratio) reads exactly as the lower gear locked: the ratio alone cannot tell the two apart, and that is said wherever
//! a gear by ratio is shown. The transmission's own gear value settles it: a recording that holds it (a module value
//! whose name is a gear, whole numbers within the gears entered; the recorder reads "gear" every sweep by default) gives
//! the gear in use from that, and the gear by ratio is shown beside it as a cross-check, a row where the two differ
//! counted. Live data has the standard values only, so there the gear is by ratio.
//!
//! Without ratios no gear is worked out by ratio, and that is said. Keys Icarus does not know are kept when it saves
//! the file; one that does not read is reported and left as it is. Only arithmetic on values already read: nothing is
//! sent.

use crate::drivelog::Series;
use crate::garage::TireSetting;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Inches of mercury in a kilopascal.
pub const INHG_PER_KPA: f64 = 0.295_3;
/// Gasoline's chemically correct air/fuel ratio: the scale lambda is shown on as an AFR.
pub const STOICH_GASOLINE: f64 = 14.7;
/// What an AFR here is, said once wherever one is shown.
pub const AFR_NOTE: &str =
    "AFR here is lambda x 14.7, gasoline's scale, as a wide-band gauge shows it: a scale for \
                            lambda, not the fuel's own ratio (E10 is chemically correct near 14.1)";
/// Miles per hour in a kilometre per hour.
pub const MPH_PER_KMH: f64 = 0.621_371;
/// A gear is named by ratio where the ratio seen is within this share of the gear's (less where two gears sit closer
/// than that: `Drivetrain::tolerance`): what a locked converter holds, with room for the speed reading's whole km/h.
pub const GEAR_TOLERANCE: f64 = 0.02;
/// ... for this many rows in a row.
pub const GEAR_HOLD_ROWS: usize = 3;
/// No gear is worked out under this road speed (mph, corrected) or this engine speed: the ratio of two small numbers
/// says little, and a stopped vehicle is in no gear that shows.
pub const GEAR_MIN_MPH: f64 = 5.0;
pub const GEAR_MIN_RPM: f64 = 400.0;
/// The transmission's own gear value is used for this long (seconds) after it was read: it is read every sweep or
/// every other one, and a shift takes less than this.
pub const GEAR_REPORT_HOLD_S: f64 = 1.0;
/// A barometric reading is used for this long (seconds): it is read in turn, every few rows, and changes slowly.
pub const BARO_HOLD_S: f64 = 120.0;
/// A row counts for at most this many seconds toward the time in a gear: a gap in a recording is not driving.
pub const ROW_MAX_S: f64 = 1.0;

/// The gearing file in a vehicle's folder.
pub const FILE: &str = "gearing.toml";

/// Manifold vacuum in kPa: how far the manifold is below the outside air (under 0 with boost).
pub fn vacuum_kpa(baro_kpa: f64, map_kpa: f64) -> f64 {
    baro_kpa - map_kpa
}

/// Manifold vacuum in inches of mercury, from barometric and manifold pressure in kPa.
pub fn vacuum_inhg(baro_kpa: f64, map_kpa: f64) -> f64 {
    vacuum_kpa(baro_kpa, map_kpa) * INHG_PER_KPA
}

/// Lambda as an air/fuel ratio on gasoline's scale (`AFR_NOTE`).
pub fn afr(lambda: f64) -> f64 {
    lambda * STOICH_GASOLINE
}

/// A bank's total fuel trim: short term plus long term, when both were read.
pub fn total_trim(short: Option<f64>, long: Option<f64>) -> Option<f64> {
    Some(short? + long?)
}

/// What I entered about a vehicle's gearing; keys Icarus does not know are kept in `extra`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Gearing {
    /// Each forward gear's ratio, first gear first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transmission: Vec<f64>,
    /// The axle ratio in the vehicle now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axle: Option<f64>,
    /// The tire on it now ("265/70R17").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tire: Option<String>,
    /// The tire maker's revolutions per mile, in place of the figure worked out from the size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revs_per_mile: Option<f64>,
    /// What the accelerator pedal reads (standard value 49, percent) once it counts as pressed to the floor on this
    /// vehicle (ICA-270): the value is a share of the sensor's 5 V, and many a sensor stops near 70 % there. An older
    /// Icarus keeps the key as one of my own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_pedal: Option<f64>,
    #[serde(flatten)]
    pub extra: toml::Table,
}

const HEAD: &str = "# Icarus: this vehicle's gearing, entered from its service manual (never guessed), for the gear in use worked out\n\
# from engine speed and road speed. transmission = each forward gear's ratio, first gear first; axle = the axle ratio in\n\
# it now (left out: the one saved with the tires); tire = the tire on it now (left out: the installed tire saved with the\n\
# tires); revs_per_mile = the tire maker's figure (optional); full_pedal = what the accelerator pedal reads, in\n\
# percent, when it counts as floored (icarus garage pedal). Keys of your own are kept when Icarus saves; comments other\n\
# than these lines are not. On this computer only.\n";

impl Gearing {
    /// Every number in a range a vehicle can have, the ratios from first gear down: a typo is said, not used.
    pub fn check(&self) -> Result<(), String> {
        if self.transmission.len() > 12 {
            return Err("transmission: more than 12 forward gears".into());
        }
        for (i, r) in self.transmission.iter().enumerate() {
            if !(r.is_finite() && (0.2..=20.0).contains(r)) {
                return Err(format!(
                    "transmission: {r} is not a gear ratio (gear {})",
                    i + 1
                ));
            }
            if i > 0 && *r >= self.transmission[i - 1] {
                return Err(format!(
                    "transmission: gear {} ({r}) is not lower than gear {i} ({}): the ratios go first gear first",
                    i + 1,
                    self.transmission[i - 1]
                ));
            }
        }
        if let Some(a) = self.axle {
            if !(a.is_finite() && (1.0..=10.0).contains(&a)) {
                return Err(format!("axle = {a}: an axle ratio like 3.91 or 4.88"));
            }
        }
        if let Some(r) = self.revs_per_mile {
            if !(r.is_finite() && (200.0..=2000.0).contains(&r)) {
                return Err(format!(
                    "revs_per_mile = {r}: a tire's revolutions per mile, like 640"
                ));
            }
        }
        if let Some(p) = self.full_pedal {
            if !(p.is_finite() && (30.0..=100.0).contains(&p)) {
                return Err(format!(
                    "full_pedal = {p}: what the pedal reads pressed to the floor, 30 to 100 percent"
                ));
            }
        }
        if let Some(t) = &self.tire {
            icarus_core::tires::Tire::parse(t).map_err(|e| format!("tire: {e}"))?;
        }
        Ok(())
    }

    /// No gearing entered (the pedal's figure, `full_pedal`, is not gearing).
    pub fn is_empty(&self) -> bool {
        self.transmission.is_empty()
            && self.axle.is_none()
            && self.tire.is_none()
            && self.revs_per_mile.is_none()
    }

    /// "5 gears (3.5, 2, 1.4, 1, 0.75), axle 4.1".
    pub fn words(&self) -> String {
        let mut parts = vec![];
        if !self.transmission.is_empty() {
            parts.push(format!(
                "{} gear{} ({})",
                self.transmission.len(),
                if self.transmission.len() == 1 {
                    ""
                } else {
                    "s"
                },
                self.transmission
                    .iter()
                    .map(|r| r.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        if let Some(a) = self.axle {
            parts.push(format!("axle {a}"));
        }
        if let Some(t) = &self.tire {
            parts.push(format!("tire {t}"));
        }
        if let Some(r) = self.revs_per_mile {
            parts.push(format!("{r} revs/mile"));
        }
        if parts.is_empty() {
            "nothing entered".into()
        } else {
            parts.join(", ")
        }
    }
}

/// The gearing in a vehicle's folder (none yet: empty). A file that does not read, or holds a number no vehicle has,
/// says where and why and is never taken as empty.
pub fn load(dir: &Path) -> Result<Gearing, String> {
    let p = dir.join(FILE);
    let text = match std::fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Gearing::default()),
        Err(e) => return Err(format!("{}: {e}", p.display())),
    };
    let g: Gearing = toml::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))?;
    g.check().map_err(|e| format!("{}: {e}", p.display()))?;
    Ok(g)
}

/// Reads the gearing in a vehicle's folder, changes it and writes it back, the folder locked (flock) throughout, so the
/// window and the command line saving at once lose nothing. A file that does not read is refused, not replaced, and so
/// is a change that leaves a number no vehicle has. The gearing as saved, and its file.
pub fn update(
    dir: &Path,
    change: impl FnOnce(&mut Gearing) -> Result<(), String>,
) -> Result<(Gearing, PathBuf), String> {
    use std::os::unix::io::AsRawFd;
    // a guest's vehicle leaves nothing (ICA-172): asked before the folder is even made
    crate::guest::writes("the vehicle's gearing")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let held = std::fs::File::open(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if unsafe { libc::flock(held.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(format!(
            "{}: {}",
            dir.display(),
            std::io::Error::last_os_error()
        ));
    }
    let mut g = load(dir)?;
    change(&mut g)?;
    g.check()?;
    let body = toml::to_string(&g).map_err(|e| e.to_string())?;
    let path = dir.join(FILE);
    crate::vehicles::write_replacing(&path, &format!("{HEAD}\n{body}"))?;
    drop(held);
    Ok((g, path))
}

/// Ratios from text: "3.5 2.0 1.4 1.0 0.75" (spaces or commas between them).
pub fn parse_ratios(s: &str) -> Result<Vec<f64>, String> {
    s.split(|c: char| c == ',' || c.is_whitespace())
        .filter(|w| !w.is_empty())
        .map(|w| {
            w.parse::<f64>()
                .map_err(|_| format!("{w:?} is not a gear ratio like 3.54"))
        })
        .collect()
}

/// What working a gear out by ratio needs, each from what I entered: nothing here is guessed.
#[derive(Clone, Debug, PartialEq)]
pub struct Drivetrain {
    /// Each forward gear's ratio, first gear first.
    pub ratios: Vec<f64>,
    pub axle: f64,
    /// The tire's revolutions per mile.
    pub revs_per_mile: f64,
    /// What the vehicle's speed reading is multiplied by for the real speed (`TireSetting::factor`; 1 when the reading
    /// is taken as it is).
    pub speed_factor: f64,
    /// No tires are saved for the vehicle (`icarus garage tires`), so its speed reading is taken as it is: right only
    /// on the tires and axle ratio it left the factory with.
    pub speed_as_read: bool,
}

impl Drivetrain {
    /// From the vehicle's gearing file and its saved tires; what is missing is said, in words, with how to enter it.
    pub fn resolve(g: &Gearing, tires: Option<&TireSetting>) -> Result<Drivetrain, String> {
        g.check()?;
        if g.transmission.is_empty() {
            return Err(
                "no transmission ratios entered for this vehicle (icarus garage gears VIN 3.54 2.06 1.40 1.00 0.71 \
                 --axle 3.91, from its service manual)"
                    .into(),
            );
        }
        let axle = g
            .axle
            .or(tires.and_then(|t| t.installed_ratio.or(t.stock_ratio)))
            .ok_or(
                "no axle ratio entered for this vehicle (icarus garage gears VIN ... --axle 3.91, or the ratios saved \
                 with its tires)",
            )?;
        let revs_per_mile = match (g.revs_per_mile, g.tire.as_deref(), tires) {
            (Some(r), _, _) => r,
            (None, Some(t), _) => icarus_core::tires::Tire::parse(t)?.revs_per_mile(),
            (None, None, Some(t)) => icarus_core::tires::Tire::parse(&t.installed)?.revs_per_mile(),
            (None, None, None) => {
                return Err(
                    "no tire size entered for this vehicle (icarus garage gears VIN ... --tire 265/70R17, or its tires \
                     saved with icarus garage tires)"
                        .into(),
                )
            }
        };
        let speed_factor = match tires {
            Some(t) => t.factor()?,
            None => 1.0,
        };
        Ok(Drivetrain {
            ratios: g.transmission.clone(),
            axle,
            revs_per_mile,
            speed_factor,
            speed_as_read: tires.is_none(),
        })
    }

    /// What has to be said about how the gear by ratio is worked out: that the speed reading is taken as it is.
    pub fn caution(&self) -> Option<&'static str> {
        self.speed_as_read.then_some(
            "no tires are saved for this vehicle (icarus garage tires), so its speed reading is used as it is: if \
             the tires or the axle ratio are not the ones it left the factory with, the reading is off and no gear \
             will match by ratio",
        )
    }

    /// The real road speed in mph, from the vehicle's own reading in km/h.
    pub fn mph(&self, kmh_read: f64) -> f64 {
        kmh_read * self.speed_factor * MPH_PER_KMH
    }

    /// The transmission ratio the engine and the road speeds show: engine turns for one turn of the driveshaft. None
    /// while too slow to tell.
    pub fn ratio_seen(&self, rpm: f64, kmh_read: f64) -> Option<f64> {
        let mph = self.mph(kmh_read);
        if !(rpm.is_finite() && mph.is_finite()) || rpm < GEAR_MIN_RPM || mph < GEAR_MIN_MPH {
            return None;
        }
        // the wheels turn revs_per_mile times a mile: mph x revs/mile / 60 turns a minute
        let wheel_rpm = mph * self.revs_per_mile / 60.0;
        Some(rpm / (wheel_rpm * self.axle))
    }

    /// How close to a gear's ratio the one seen must be, as a share: `GEAR_TOLERANCE`, less than half the way to the
    /// nearest other gear where two sit closer than that.
    pub fn tolerance(&self) -> f64 {
        self.ratios
            .windows(2)
            .map(|w| (w[0] / w[1]).ln().abs() * 0.45)
            .fold(GEAR_TOLERANCE, f64::min)
    }

    /// The gear (1 is first) whose ratio the one seen at this moment is within the tolerance of. One moment alone
    /// names no gear (`held`, `held_runs`): a slipping converter passes through a lower gear's ratio.
    pub fn candidate(&self, rpm: f64, kmh_read: f64) -> Option<usize> {
        let seen = self.ratio_seen(rpm, kmh_read)?;
        let (k, off) = self
            .ratios
            .iter()
            .enumerate()
            .map(|(k, r)| (k, (seen / r).ln().abs()))
            .min_by(|a, b| a.1.total_cmp(&b.1))?;
        (off <= self.tolerance()).then_some(k + 1)
    }

    /// The gear by ratio from the latest readings (engine speed, road speed read; oldest first): the one gear all of
    /// the last `GEAR_HOLD_ROWS` of them are within the tolerance of. None with fewer readings, or when they do not
    /// hold one gear's ratio (stopped, neutral, between gears, the converter slipping).
    pub fn held(&self, rows: &[(f64, f64)]) -> Option<usize> {
        let last = rows.len().checked_sub(GEAR_HOLD_ROWS).map(|a| &rows[a..])?;
        let first = self.candidate(last[0].0, last[0].1)?;
        last.iter()
            .all(|(rpm, kmh)| self.candidate(*rpm, *kmh) == Some(first))
            .then_some(first)
    }

    /// The engine speed a gear (1 is first) gives at a real road speed in mph, the converter locked.
    pub fn rpm_in(&self, gear: usize, mph: f64) -> Option<f64> {
        let r = self.ratios.get(gear.checked_sub(1)?)?;
        Some(mph * self.revs_per_mile / 60.0 * self.axle * r)
    }
}

/// Each row's gear by ratio, from each row's candidate (`Drivetrain::candidate`): named in the rows of a run of
/// `GEAR_HOLD_ROWS` or more in a row with the same candidate, None everywhere else.
pub fn held_runs(candidates: &[Option<usize>]) -> Vec<Option<usize>> {
    let mut out = vec![None; candidates.len()];
    let mut a = 0;
    while a < candidates.len() {
        let mut b = a + 1;
        while b < candidates.len() && candidates[b] == candidates[a] {
            b += 1;
        }
        if candidates[a].is_some() && b - a >= GEAR_HOLD_ROWS {
            out[a..b].fill(candidates[a]);
        }
        a = b;
    }
    out
}

/// The gear by ratio as readings come in, one at a time (`icarus obd live`): named once the same candidate has come
/// `GEAR_HOLD_ROWS` times in a row.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GearHold {
    last: Option<usize>,
    rows: usize,
}

impl GearHold {
    /// The gear after this reading's candidate.
    pub fn row(&mut self, candidate: Option<usize>) -> Option<usize> {
        if candidate.is_some() && candidate == self.last {
            self.rows += 1;
        } else {
            self.last = candidate;
            self.rows = usize::from(candidate.is_some());
        }
        (self.rows >= GEAR_HOLD_ROWS).then_some(self.last).flatten()
    }
}

/// The folder of the vehicle a recording was made on, in `lib`: by its `# vehicle:` line (the folder's name, never a
/// VIN), else the vehicle folder whose Logs it sits in. None for a recording made with no vehicle behind the adapter
/// (`drivelog::made_on_stand_in`).
pub(crate) fn vehicle_dir(lib: &Path, path: Option<&Path>, text: &str) -> Option<PathBuf> {
    let hashes: Vec<String> = text
        .lines()
        .take_while(|l| l.starts_with('#'))
        .map(str::to_string)
        .collect();
    // a drive of the simulated vehicle or of a replayed capture is no vehicle's, wherever its file lies
    if crate::drivelog::made_on_stand_in(&hashes) {
        return None;
    }
    match crate::maintenance::vehicle_of(&hashes) {
        Some(label) if !label.is_empty() && !label.contains('/') && !label.contains("..") => {
            Some(lib.join(label))
        }
        _ => {
            let logs = path?.parent()?;
            let dir = logs.parent()?;
            (logs.file_name()? == "Logs" && dir.parent()? == lib).then(|| dir.to_path_buf())
        }
    }
}

/// The drivetrain of the vehicle whose folder is `dir`, its tires those saved for the VIN its `vehicle.toml` names (in
/// `tires`, the file `garage::tires_path` gives).
pub fn drivetrain_in(dir: &Path, tires: Option<&Path>) -> Result<Drivetrain, String> {
    let g = load(dir)?;
    Drivetrain::resolve(&g, tire_setting_in(dir, tires).as_ref())
}

/// The tires saved for the vehicle whose folder is `dir` (by the VIN its `vehicle.toml` names, in `tires`, the file
/// `garage::tires_path` gives), when there are any.
pub fn tire_setting_in(dir: &Path, tires: Option<&Path>) -> Option<TireSetting> {
    let vin = std::fs::read_to_string(dir.join("vehicle.toml"))
        .ok()
        .and_then(|t| toml::from_str::<toml::Table>(&t).ok())
        .and_then(|v| v.get("vin").and_then(|x| x.as_str()).map(str::to_string));
    vin.zip(tires).and_then(|(v, f)| {
        std::fs::read_to_string(f)
            .ok()
            .and_then(|t| {
                toml::from_str::<std::collections::BTreeMap<String, TireSetting>>(&t).ok()
            })
            .and_then(|mut all| all.remove(&v.trim().to_uppercase()))
    })
}

/// The drivetrain of the vehicle with this VIN (its folder's gearing file, its saved tires).
pub fn drivetrain(vin: &str) -> Result<Drivetrain, String> {
    let vin = vin.trim().to_uppercase();
    Drivetrain::resolve(
        &load(&crate::fuel::folder(&vin))?,
        crate::garage::tires(&vin).as_ref(),
    )
}

/// The drivetrain for a recording: its vehicle's (`vehicle_dir`), on this computer. None when the recording's vehicle is
/// not known; an error (in words) when its gearing is not entered or does not read.
pub fn drivetrain_of_recording(
    path: Option<&Path>,
    text: &str,
) -> Option<Result<Drivetrain, String>> {
    let dir = vehicle_dir(&crate::garage::library(), path, text)?;
    Some(drivetrain_in(&dir, crate::garage::tires_path().as_deref()))
}

/// The derived values, in the order `values` gives them, named as a recording's columns are (the unit in brackets).
/// An AFR's name says what it is (`AFR_NOTE`); the gear here is the one by ratio.
pub const NAMES: [&str; 7] = [
    "Manifold vacuum [inHg]",
    "AFR (lambda x 14.7), commanded [:1]",
    "AFR (lambda x 14.7), bank 1 [:1]",
    "AFR (lambda x 14.7), bank 2 [:1]",
    "Total fuel trim, bank 1 [%]",
    "Total fuel trim, bank 2 [%]",
    "Gear by ratio (engine speed against road speed) [gear]",
];
/// Where each sits in `NAMES`.
pub const VACUUM: usize = 0;
pub const AFR_COMMANDED: usize = 1;
pub const GEAR: usize = 6;
/// A recording's column for the gear as the transmission itself reports it (`reported_gear_column`).
pub const REPORTED_GEAR: &str = "Gear in use (as the transmission reports it) [gear]";

/// The standard values each derived value is worked out from: every group needs one of its values read (a vehicle
/// answers the voltage-type or the current-type wide-band value, not both).
const NEEDS: [&[&[u8]]; 7] = [
    &[&[0x33], &[0x0B]],
    &[&[0x44]],
    &[&[0x24, 0x34]],
    &[&[0x28, 0x38]],
    &[&[0x06], &[0x07]],
    &[&[0x08], &[0x09]],
    &[&[0x0C], &[0x0D]],
];

/// Which derived values can be worked out from these standard values (and, for the gear, a drivetrain): their places
/// in `NAMES`.
pub fn available(pids: &[u8], drivetrain: bool) -> Vec<usize> {
    (0..NAMES.len())
        .filter(|&k| k != GEAR || drivetrain)
        .filter(|&k| {
            NEEDS[k]
                .iter()
                .all(|group| group.iter().any(|p| pids.contains(p)))
        })
        .collect()
}

/// Every derived value from the standard values `get` gives (by PID, in the vehicle's own metric units), in the order
/// of `NAMES`; None where a value it needs was not read. The gear by ratio is the caller's (`Drivetrain::held`,
/// `GearHold`): it takes the readings before this one too.
pub fn values(get: &dyn Fn(u8) -> Option<f64>, gear: Option<usize>) -> [Option<f64>; 7] {
    let lambda = |a: u8, b: u8| get(a).or_else(|| get(b)).map(afr);
    [
        get(0x33).zip(get(0x0B)).map(|(b, m)| vacuum_inhg(b, m)),
        get(0x44).map(afr),
        lambda(0x24, 0x34),
        lambda(0x28, 0x38),
        total_trim(get(0x06), get(0x07)),
        total_trim(get(0x08), get(0x09)),
        gear.map(|g| g as f64),
    ]
}

/// A derived value's name without its unit ("Manifold vacuum").
pub fn label(k: usize) -> &'static str {
    NAMES[k].rsplit_once(" [").map_or(NAMES[k], |n| n.0)
}

/// A derived value as shown live: vacuum in inHg first where US units are the custom ("19.5 inHg (66 kPa)"), else
/// kPa first; an AFR as "13.23:1"; a trim signed; the gear as its number.
pub fn text(k: usize, v: f64, us_first: bool) -> String {
    match k {
        VACUUM if us_first => format!("{v:.1} inHg ({:.0} kPa)", v / INHG_PER_KPA),
        VACUUM => format!("{:.0} kPa ({v:.1} inHg)", v / INHG_PER_KPA),
        k if (AFR_COMMANDED..AFR_COMMANDED + 3).contains(&k) => format!("{v:.2}:1"),
        GEAR => format!("{v:.0}"),
        _ => format!("{v:+.1} %"),
    }
}

/// The column of a recording that holds standard value `pid`, by the name the recorder gives it.
fn column(s: &Series, pid: u8) -> Option<usize> {
    let d = crate::j1979::pid(pid)?;
    let want = format!("{} [{}]", d.name, d.unit).to_lowercase();
    s.names.iter().position(|n| n.to_lowercase() == want)
}

/// A module value's own name, from its column's (`"gear (701 22 1F11)"`, `"knock correction (700 22 1F01) [°]"`: the
/// name, then the module, the service and the identifier in hex); None for any other column.
fn module_value(column: &str) -> Option<&str> {
    let head = match column.strip_suffix(']') {
        Some(h) => h.rsplit_once(" [")?.0,
        None => column,
    };
    let (name, at) = head.strip_suffix(')')?.rsplit_once(" (")?;
    let words: Vec<&str> = at.split_whitespace().collect();
    (words.len() == 3
        && words
            .iter()
            .all(|w| !w.is_empty() && w.chars().all(|c| c.is_ascii_hexdigit())))
    .then_some(name.trim())
}

/// The recording's column holding the gear as the transmission itself reports it, when it has one: a module value
/// whose name has "gear" as a word of its own, and is not a ratio, the shift lever, a selector, a position or a range,
/// whose readings are all whole numbers from 0 to the number of gears (`gears`: those entered; 10 when none are), at
/// least one of them a gear. One known to be right on the vehicle is taken before one the recording marks unverified
/// (ICA-277), then a value named just "gear" before any other, then the one read most often.
pub fn reported_gear_column(s: &Series, gears: Option<usize>) -> Option<usize> {
    let top = gears.unwrap_or(10) as f64;
    let readings = |c: usize| s.cols[c].iter().flatten().count();
    (0..s.names.len())
        .filter(|&c| {
            module_value(&s.names[c]).is_some_and(|name| {
                crate::drive::watched(name, "gear")
                    && !["ratio", "lever", "selector", "shift", "position", "range"]
                        .iter()
                        .any(|w| crate::drive::watched(name, w))
            })
        })
        .filter(|&c| {
            let mut v = s.cols[c].iter().flatten();
            v.clone().any(|x| *x >= 1.0)
                && v.all(|x| (x - x.round()).abs() < 1e-6 && (0.0..=top).contains(x))
        })
        .max_by_key(|&c| {
            (
                s.mark(c).is_empty(),
                module_value(&s.names[c]).is_some_and(|n| n.eq_ignore_ascii_case("gear")),
                readings(c),
            )
        })
}

/// Each row's gear as the transmission reports it (column `c`): its reading, carried up to `GEAR_REPORT_HOLD_S` to the
/// rows between two readings; 0 (neutral, park) is no gear.
fn reported_gears(s: &Series, c: usize) -> Vec<Option<usize>> {
    let mut last: Option<(f64, f64)> = None;
    (0..s.t.len())
        .map(|i| {
            if let Some(v) = s.cols[c][i] {
                last = Some((s.t[i], v));
            }
            last.filter(|(t, _)| s.t[i] - t <= GEAR_REPORT_HOLD_S)
                .map(|(_, v)| v.round() as usize)
                .filter(|g| *g >= 1)
        })
        .collect()
}

/// Each row's gear by ratio (`held_runs` of each row's candidate); None for a recording without engine speed or
/// vehicle speed.
fn ratio_gears(s: &Series, d: &Drivetrain) -> Option<Vec<Option<usize>>> {
    let (rpm, speed) = (column(s, 0x0C)?, column(s, 0x0D)?);
    let candidates: Vec<Option<usize>> = (0..s.t.len())
        .map(|i| d.candidate(s.cols[rpm][i]?, s.cols[speed][i]?))
        .collect();
    Some(held_runs(&candidates))
}

/// The derived values of a recording as columns beside its own (`NAMES`), each only when the recording holds what it
/// needs (the gear by ratio: a drivetrain too), and the gear as the transmission reports it (`REPORTED_GEAR`) when the
/// recording holds that value. Barometric pressure, read in turn every few rows, is carried forward up to
/// `BARO_HOLD_S`; every other value must be in the row itself.
pub fn columns(s: &Series, d: Option<&Drivetrain>) -> Vec<(String, Vec<Option<f64>>)> {
    const PIDS: [u8; 13] = [
        0x33, 0x0B, 0x44, 0x24, 0x34, 0x28, 0x38, 0x06, 0x07, 0x08, 0x09, 0x0C, 0x0D,
    ];
    let cols: Vec<(u8, usize)> = PIDS
        .iter()
        .filter_map(|p| Some((*p, column(s, *p)?)))
        .filter(|(_, c)| s.cols[*c].iter().any(Option::is_some))
        .collect();
    let have: Vec<u8> = cols.iter().map(|c| c.0).collect();
    let by_ratio = d.and_then(|d| ratio_gears(s, d));
    let which = available(&have, by_ratio.is_some());
    let mut out: Vec<(String, Vec<Option<f64>>)> = which
        .iter()
        .map(|k| (NAMES[*k].to_string(), Vec::with_capacity(s.t.len())))
        .collect();
    let mut baro: Option<(f64, f64)> = None;
    for i in 0..s.t.len() {
        let at = |p: u8| {
            cols.iter()
                .find(|c| c.0 == p)
                .and_then(|c| s.cols[c.1][i])
                .filter(|v| v.is_finite())
        };
        if let Some(b) = at(0x33) {
            baro = Some((s.t[i], b));
        }
        let held = baro.filter(|(t, _)| s.t[i] - t <= BARO_HOLD_S).map(|b| b.1);
        let get = |p: u8| if p == 0x33 { held } else { at(p) };
        let v = values(&get, by_ratio.as_ref().and_then(|g| g[i]));
        for (o, k) in out.iter_mut().zip(&which) {
            o.1.push(v[*k]);
        }
    }
    // the transmission's own gear before the one by ratio: it is the gear in use, the other its cross-check
    if let Some(c) = reported_gear_column(s, d.map(|d| d.ratios.len())) {
        let gears = reported_gears(s, c)
            .into_iter()
            .map(|g| g.map(|g| g as f64))
            .collect();
        let at = out
            .iter()
            .position(|o| o.0 == NAMES[GEAR])
            .unwrap_or(out.len());
        out.insert(at, (REPORTED_GEAR.to_string(), gears));
    }
    out
}

/// A recording with its derived values added as columns of its own (`columns`), for the charts. The gear as the
/// transmission reports it is as unverified as the value it comes from (ICA-277).
pub fn extended(mut s: Series, d: Option<&Drivetrain>) -> Series {
    if reported_gear_column(&s, d.map(|d| d.ratios.len())).is_some_and(|c| !s.mark(c).is_empty()) {
        s.unverified.push(REPORTED_GEAR.to_string());
    }
    for (name, col) in columns(&s, d) {
        s.names.push(name);
        s.cols.push(col);
    }
    s
}

/// How long a recording spent in each gear.
#[derive(Clone, Debug, PartialEq)]
pub struct GearTime {
    /// The column the gear comes from when the transmission reports it (its own name); None: by ratio.
    pub reported: Option<String>,
    /// The recording marks that column unverified, so it may not be the gear at all (ICA-277).
    pub unverified: bool,
    /// Seconds in each gear, first gear first.
    pub seconds: Vec<f64>,
    /// Seconds moving with no gear: the transmission reporting none, or no gear's ratio held.
    pub none: f64,
    /// By ratio: the lowest and highest ratio seen in the moving rows no gear was named in.
    pub ratio_none: Option<(f64, f64)>,
    /// With both: the rows where the ratio named a gear, and it was the transmission's or it was not.
    pub agree: usize,
    pub disagree: usize,
}

/// How long a recording spent in each gear: as the transmission reports it when the recording holds that value (the
/// gear by ratio then a cross-check, when a drivetrain is given), else by ratio. Each row counts for the time to the
/// next one, `ROW_MAX_S` at most. None when the recording gives neither.
pub fn time_in_gears(s: &Series, d: Option<&Drivetrain>) -> Option<GearTime> {
    let reported = reported_gear_column(s, d.map(|d| d.ratios.len()));
    let by_ratio = d.and_then(|d| ratio_gears(s, d));
    let gears = match reported {
        Some(c) => reported_gears(s, c),
        None => by_ratio.clone()?,
    };
    let top = gears
        .iter()
        .flatten()
        .copied()
        .max()
        .unwrap_or(0)
        .max(d.map_or(0, |d| d.ratios.len()));
    let (rpm, speed) = (column(s, 0x0C), column(s, 0x0D));
    let mut out = GearTime {
        reported: reported.map(|c| s.names[c].clone()),
        unverified: reported.is_some_and(|c| !s.mark(c).is_empty()),
        seconds: vec![0.0; top],
        none: 0.0,
        ratio_none: None,
        agree: 0,
        disagree: 0,
    };
    for (i, gear) in gears.iter().enumerate() {
        let dt =
            s.t.get(i + 1)
                .map_or(0.0, |n| (n - s.t[i]).clamp(0.0, ROW_MAX_S));
        let kmh = speed.and_then(|c| s.cols[c][i]);
        let moving = kmh.is_some_and(|k| d.map_or(k * MPH_PER_KMH, |d| d.mph(k)) >= GEAR_MIN_MPH);
        match *gear {
            Some(g) => out.seconds[g - 1] += dt,
            None if moving => {
                out.none += dt;
                let seen = d
                    .filter(|_| reported.is_none())
                    .zip(rpm.and_then(|c| s.cols[c][i]).zip(kmh))
                    .and_then(|(d, (r, k))| d.ratio_seen(r, k));
                if let Some(x) = seen {
                    out.ratio_none = Some(match out.ratio_none {
                        Some((lo, hi)) => (lo.min(x), hi.max(x)),
                        None => (x, x),
                    });
                }
            }
            None => {}
        }
        if let (Some(_), Some(Some(r)), Some(g)) =
            (reported, by_ratio.as_ref().map(|b| b[i]), *gear)
        {
            if r == g {
                out.agree += 1;
            } else {
                out.disagree += 1;
            }
        }
    }
    Some(out)
}

fn range(col: &[Option<f64>]) -> Option<(f64, f64, f64, usize)> {
    let v: Vec<f64> = col.iter().flatten().copied().collect();
    (!v.is_empty()).then(|| {
        (
            v.iter().copied().fold(f64::MAX, f64::min),
            v.iter().copied().fold(f64::MIN, f64::max),
            v.iter().sum::<f64>() / v.len() as f64,
            v.len(),
        )
    })
}

/// The usual time between two readings of a column (the median gap, seconds); None with fewer than two.
fn interval(s: &Series, col: &[Option<f64>]) -> Option<f64> {
    let t: Vec<f64> = (0..s.t.len())
        .filter(|i| col[*i].is_some())
        .map(|i| s.t[i])
        .collect();
    let mut gaps: Vec<f64> = t.windows(2).map(|w| w[1] - w[0]).collect();
    gaps.sort_by(f64::total_cmp);
    gaps.get(gaps.len() / 2).copied()
}

/// What the gear by ratio is, in words, with what it cannot tell.
fn ratio_rule(d: &Drivetrain) -> String {
    format!(
        "engine speed against road speed (the reading x{:.3}), axle {} and {:.0} tire revolutions a mile; a gear is named \
         only where the ratio seen stays within {:.0} % of its own for {GEAR_HOLD_ROWS} rows or more in a row, as a locked \
         torque converter holds it. A higher gear whose converter slips steadily by the step between two ratios reads the \
         same as the lower gear locked: the ratio alone cannot tell them apart",
        d.speed_factor,
        d.axle,
        d.revs_per_mile,
        d.tolerance() * 100.0
    )
}

/// A recording's derived values in words (Markdown): vacuum in inHg first; the gear as the transmission reports it
/// when the recording holds that, with the gear by ratio as a cross-check, else by ratio; and why not when no gear is
/// worked out (`drivetrain`: None when the recording's vehicle is not known).
pub fn words(name: &str, s: &Series, drivetrain: Option<&Result<Drivetrain, String>>) -> String {
    let d = drivetrain.and_then(|d| d.as_ref().ok());
    let cols = columns(s, d);
    let found = |k: usize| cols.iter().find(|c| c.0 == NAMES[k]);
    let col = |k: usize| found(k).and_then(|c| range(&c.1));
    let mut o = format!("# Derived values in {name}\n\n");
    match col(VACUUM) {
        Some((lo, hi, _, n)) => {
            o.push_str(&format!(
                "Manifold vacuum (barometric less manifold pressure): {lo:.1} to {hi:.1} inHg ({:.0} to {:.0} kPa) over \
                 {n} reading{}",
                lo / INHG_PER_KPA,
                hi / INHG_PER_KPA,
                if n == 1 { "" } else { "s" }
            ));
            match found(VACUUM).and_then(|c| interval(s, &c.1)) {
                Some(every) if every > ROW_MAX_S => o.push_str(&format!(
                    ", about one every {every:.0} s: manifold pressure is read in turn, not in every row, so a short \
                     pull may hold no reading.\n"
                )),
                Some(every) => o.push_str(&format!(", about one every {every:.1} s.\n")),
                None => o.push_str(
                    ": manifold pressure is read in turn, not in every row, so a short pull may hold no reading.\n",
                ),
            }
        }
        None => o.push_str(
            "Manifold vacuum: not worked out (it needs barometric and manifold pressure, standard values 33 and 0B, in \
             the recording).\n",
        ),
    }
    // fuel cut is not a mixture (ICA-86: commanded lambda reads far under 1 with the injectors off, the sensors far
    // over it): those rows, and the rows a moment either side of them, are left out of the AFR ranges, as the
    // full-throttle summary leaves them out (`drivelog::wot`), and counted
    use crate::drivelog::wot::{FUEL_CUT_AROUND_S, FUEL_CUT_COMMANDED, FUEL_CUT_LAMBDA};
    let afr_at = |k: usize, i: usize| found(k).and_then(|c| c.1[i]);
    let cut: Vec<bool> = (0..s.t.len())
        .map(|i| {
            afr_at(1, i).is_some_and(|v| v < afr(FUEL_CUT_COMMANDED))
                || [2, 3]
                    .iter()
                    .any(|k| afr_at(*k, i).is_some_and(|v| v >= afr(FUEL_CUT_LAMBDA)))
        })
        .collect();
    let near_cut =
        |i: usize| (0..s.t.len()).any(|j| cut[j] && (s.t[i] - s.t[j]).abs() <= FUEL_CUT_AROUND_S);
    let fuelled = |k: usize| {
        found(k).and_then(|c| {
            let kept: Vec<Option<f64>> = (0..s.t.len())
                .map(|i| c.1[i].filter(|_| !near_cut(i)))
                .collect();
            range(&kept)
        })
    };
    let afrs: Vec<String> = [
        (1, "commanded"),
        (2, "bank 1 measured"),
        (3, "bank 2 measured"),
    ]
    .iter()
    .filter_map(|(k, what)| {
        fuelled(*k).map(|(lo, hi, mean, _)| format!("{what} {lo:.1} to {hi:.1}, mean {mean:.1}"))
    })
    .collect();
    if afrs.is_empty() {
        o.push_str("AFR (lambda x 14.7): not worked out (no lambda in the recording).\n");
    } else {
        o.push_str(&format!(
            "AFR (lambda x {STOICH_GASOLINE}): {}. {AFR_NOTE}.\n",
            afrs.join("; ")
        ));
    }
    let cuts = cut.iter().filter(|c| **c).count();
    if cuts > 0 {
        o.push_str(&format!(
            "Fuel cut: {cuts} row{} with commanded lambda under {FUEL_CUT_COMMANDED} or a sensor at lambda \
             {FUEL_CUT_LAMBDA} or more (coasting, or a limiter: only air passes), left out of the AFR ranges with the rows \
             {FUEL_CUT_AROUND_S:.0} s either side of them; that is neither a rich nor a lean mixture.\n",
            if cuts == 1 { "" } else { "s" }
        ));
    }
    let trims: Vec<String> = [(4, "bank 1"), (5, "bank 2")]
        .iter()
        .filter_map(|(k, what)| {
            col(*k).map(|(lo, hi, mean, _)| {
                format!("{what} {lo:+.1} to {hi:+.1} %, mean {mean:+.1} %")
            })
        })
        .collect();
    if !trims.is_empty() {
        o.push_str(&format!(
            "Total fuel trim (short + long term, every reading): {}.\n",
            trims.join("; ")
        ));
    }
    o.push('\n');
    let why_not = || {
        match drivetrain {
        Some(Err(e)) => format!("{e}."),
        Some(Ok(_)) => "the recording lacks engine speed or vehicle speed.".to_string(),
        None => "which vehicle this recording is from is not known (no `# vehicle:` line, and not in a vehicle's \
                 Logs folder); give --vin VIN."
            .to_string(),
    }
    };
    let table = |o: &mut String, g: &GearTime, none: &str| {
        o.push_str("| Gear | Ratio | Time |\n|---:|---:|---:|\n");
        for (k, t) in g.seconds.iter().enumerate() {
            let ratio = d
                .and_then(|d| d.ratios.get(k))
                .map_or("-".to_string(), |r| r.to_string());
            o.push_str(&format!("| {} | {ratio} | {t:.0} s |\n", k + 1));
        }
        o.push_str(&format!("| {none} | | {:.0} s |\n", g.none));
    };
    match time_in_gears(s, d) {
        Some(g) if g.reported.is_some() => {
            o.push_str(&format!(
                "Gear in use, as the transmission reports it (the recording's \"{}\"{}):\n\n",
                g.reported.as_deref().unwrap_or_default(),
                if g.unverified {
                    ", UNVERIFIED: not checked on the vehicle, so it may not be the gear"
                } else {
                    ""
                }
            ));
            table(&mut o, &g, "none reported, moving");
            match d {
                Some(d) if g.agree + g.disagree > 0 || column(s, 0x0C).is_some() => {
                    o.push_str(&format!(
                        "\nCross-check by ratio: {}. It named a gear in {} row{}: the transmission's in {}, ANOTHER \
                         in {}{}\n",
                        ratio_rule(d),
                        g.agree + g.disagree,
                        if g.agree + g.disagree == 1 { "" } else { "s" },
                        g.agree,
                        g.disagree,
                        if g.disagree > 0 && g.unverified {
                            " (the unverified value may not be the gear; or the converter was slipping steadily by the \
                             step between two gears, or the ratios, the axle ratio or the tire entered are off)."
                        } else if g.disagree > 0 {
                            " (the converter slipping steadily by the step between two gears, or the ratios, the axle \
                             ratio or the tire entered are off: the transmission's own value is the gear in use)."
                        } else {
                            "."
                        }
                    ));
                }
                _ => o.push_str(&format!("\nNo cross-check by ratio: {}\n", why_not())),
            }
        }
        Some(g) => {
            let d = d.expect("a gear by ratio has a drivetrain");
            o.push_str(&format!(
                "Gear by ratio (this recording holds no gear value from the transmission itself): {}; record the \
                 transmission's own gear value (module data) to settle it.\n\n",
                ratio_rule(d)
            ));
            let none = match g.ratio_none {
                Some((lo, hi)) => {
                    format!("between gears or converter slipping (ratio seen {lo:.2} to {hi:.2})")
                }
                None => "between gears or converter slipping".to_string(),
            };
            table(&mut o, &g, &none);
            if g.seconds.iter().all(|t| *t == 0.0) && g.none > 0.0 {
                o.push_str(
                    "\nNo gear was named at all while moving: either no gear's ratio held for three rows in this \
                     recording (the converter never locked, or each gear was held too briefly), or the ratios, the axle \
                     ratio or the tire's revolutions per mile entered are off (icarus garage gears shows each gear's \
                     engine speed at 60 mph to hold against the tachometer; the tire maker's figure goes in with \
                     --revs-per-mile).\n",
                );
            }
        }
        None => o.push_str(&format!("Gear in use: not worked out: {}\n", why_not())),
    }
    if let Some(c) = d.and_then(Drivetrain::caution) {
        o.push_str(&format!("\nNote: {c}.\n"));
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drivelog::{csv_header, csv_row, series};

    /// A made-up vehicle: five gears, a 4.00 axle and a tire that turns 600 times a mile, so the numbers work by hand:
    /// at 60 mph the wheels turn 600 rpm and the driveshaft 2400.
    fn made_up() -> Drivetrain {
        with_ratios(&[3.5, 2.0, 1.4, 1.0, 0.75])
    }

    fn with_ratios(ratios: &[f64]) -> Drivetrain {
        let g = Gearing {
            transmission: ratios.to_vec(),
            axle: Some(4.0),
            revs_per_mile: Some(600.0),
            ..Default::default()
        };
        Drivetrain::resolve(&g, None).unwrap()
    }

    fn kmh(mph: f64) -> f64 {
        mph / MPH_PER_KMH
    }

    const STANDARD: [&str; 8] = [
        "Engine speed [rpm]",
        "Vehicle speed [km/h]",
        "Short-term fuel trim, bank 1 [%]",
        "Long-term fuel trim, bank 1 [%]",
        "Commanded lambda [λ]",
        "Wide-band lambda (current), bank 1 sensor 1 [λ]",
        "Intake manifold pressure (MAP) [kPa]",
        "Barometric pressure [kPa]",
    ];

    /// A made-up recording at two rows a second (the rate I record at): each row an engine speed and a road speed
    /// (mph), with trims, lambdas and manifold pressure in every row and barometric pressure in the first only (read
    /// in turn); `extra` adds columns (a name, and each row's value).
    fn log(rows: &[(f64, f64)], extra: &[(&str, Vec<Option<f64>>)]) -> String {
        let names: Vec<String> = STANDARD
            .iter()
            .map(|n| n.to_string())
            .chain(extra.iter().map(|e| e.0.to_string()))
            .collect();
        let mut text = format!("# adapter: made up\n{}\n", csv_header(&names));
        for (i, (rpm, mph)) in rows.iter().enumerate() {
            let mut row = vec![
                Some(*rpm),
                Some(kmh(*mph)),
                Some(-1.5),
                Some(4.0),
                Some(0.85),
                Some(1.0),
                Some(35.0),
                (i == 0).then_some(101.0),
            ];
            row.extend(extra.iter().map(|e| e.1[i]));
            text.push_str(&csv_row(i as f64 * 0.5, &row));
            text.push('\n');
        }
        text
    }

    /// ICA-119's done: vacuum and AFR against values worked by hand.
    #[test]
    fn vacuum_and_afr_match_hand_worked_values() {
        // 101 kPa outside, 35 kPa in the manifold: 66 kPa of vacuum, x 0.2953 = 19.49 inHg
        assert!((vacuum_inhg(101.0, 35.0) - 19.4898).abs() < 1e-9);
        assert_eq!(vacuum_kpa(101.0, 35.0), 66.0);
        // wide open the manifold is at the outside air: no vacuum; with boost, under 0
        assert_eq!(vacuum_inhg(84.0, 84.0), 0.0);
        assert!(vacuum_inhg(100.0, 150.0) < 0.0);
        // lambda 1.00 is 14.7:1; 0.85 is 12.495:1; 1.10 is 16.17:1
        assert!((afr(1.0) - 14.7).abs() < 1e-12);
        assert!((afr(0.85) - 12.495).abs() < 1e-12);
        assert!((afr(1.10) - 16.17).abs() < 1e-12);
        assert_eq!(total_trim(Some(-1.5), Some(4.0)), Some(2.5));
        assert_eq!(
            total_trim(None, Some(4.0)),
            None,
            "half a total is no total"
        );
        assert_eq!(text(VACUUM, 19.4898, true), "19.5 inHg (66 kPa)");
        assert_eq!(text(VACUUM, 19.4898, false), "66 kPa (19.5 inHg)");
        assert_eq!(text(AFR_COMMANDED, afr(0.9), true), "13.23:1");
        assert_eq!(text(4, 2.5, true), "+2.5 %");
        assert_eq!(text(GEAR, 4.0, true), "4");
        assert_eq!(label(VACUUM), "Manifold vacuum");
        // an AFR is never shown without what it is: lambda on gasoline's scale, not the fuel's own ratio
        for k in AFR_COMMANDED..AFR_COMMANDED + 3 {
            assert!(
                label(k).starts_with("AFR (lambda x 14.7), "),
                "{}",
                label(k)
            );
        }
        assert!(AFR_NOTE.contains("E10 is chemically correct near 14.1"));
        assert_eq!(
            label(GEAR),
            "Gear by ratio (engine speed against road speed)"
        );
    }

    /// Each gear at an engine speed and a road speed worked by hand is that gear's candidate, and is named once it has
    /// held three readings in a row; a slipping converter, a stop and a single matching reading name none.
    #[test]
    fn the_gear_by_ratio_is_named_where_it_holds() {
        let d = made_up();
        // wheel rpm = mph x 600 / 60 = mph x 10; engine rpm = wheel rpm x 4.00 x the gear's ratio
        for (gear, mph, rpm) in [
            (1, 15.0, 2100.0),
            (2, 30.0, 2400.0),
            (3, 45.0, 2520.0),
            (4, 60.0, 2400.0),
            (5, 60.0, 1800.0),
            (5, 75.0, 2250.0),
        ] {
            assert!((d.rpm_in(gear, mph).unwrap() - rpm).abs() < 1e-6);
            assert_eq!(
                d.candidate(rpm, kmh(mph)),
                Some(gear),
                "{gear} at {mph} mph"
            );
            // a locked converter with the speed reading a whole km/h off, or the tire a little worn: still within 2 %
            assert_eq!(d.candidate(rpm * 1.015, kmh(mph)), Some(gear));
            assert_eq!(d.candidate(rpm * 0.985, kmh(mph)), Some(gear));
            // 4 % off is not that gear's ratio
            assert_eq!(d.candidate(rpm * 1.04, kmh(mph)), None);
            // named once it has held three readings, not before
            let row = (rpm, kmh(mph));
            assert_eq!(d.held(&[row, row]), None);
            assert_eq!(d.held(&[row, row, row]), Some(gear));
            assert_eq!(d.held(&[(rpm * 1.2, row.1), row, row, row]), Some(gear));
            assert_eq!(d.held(&[row, row, (rpm * 1.2, row.1)]), None);
        }
        assert!((d.ratio_seen(2400.0, kmh(60.0)).unwrap() - 1.0).abs() < 1e-9);
        // stopped, crawling, the engine off
        assert_eq!(d.candidate(700.0, 0.0), None);
        assert_eq!(d.candidate(900.0, kmh(3.0)), None);
        assert_eq!(d.candidate(0.0, kmh(40.0)), None);
        assert_eq!(d.rpm_in(0, 60.0), None);
        assert_eq!(d.rpm_in(6, 60.0), None);
        assert!((d.tolerance() - GEAR_TOLERANCE).abs() < 1e-12);
        // two gears 3 % apart: the tolerance shrinks so neither is taken for the other
        let close = with_ratios(&[1.03, 1.0]);
        assert!(close.tolerance() < 0.014);
        assert_eq!(close.candidate(2400.0, kmh(60.0)), Some(2));
        assert_eq!(close.candidate(2400.0 * 1.03, kmh(60.0)), Some(1));
        assert_eq!(close.candidate(2400.0 * 1.015, kmh(60.0)), None);
        // rows in a recording: a run of three or more is named, shorter ones and the rows between are not
        let c = |g: usize| Some(g);
        assert_eq!(
            held_runs(&[
                c(4),
                c(4),
                None,
                c(4),
                c(4),
                c(4),
                c(5),
                c(5),
                c(4),
                c(5),
                c(5),
                c(5),
                c(5)
            ]),
            [
                None,
                None,
                None,
                c(4),
                c(4),
                c(4),
                None,
                None,
                None,
                c(5),
                c(5),
                c(5),
                c(5)
            ]
        );
        assert!(held_runs(&[]).is_empty());
        // readings as they come in (obd live): named from the third in a row on
        let mut hold = GearHold::default();
        let said: Vec<Option<usize>> = [c(4), c(4), c(4), c(4), None, c(5), c(5), c(4), c(4), c(4)]
            .into_iter()
            .map(|x| hold.row(x))
            .collect();
        assert_eq!(
            said,
            [None, None, c(4), c(4), None, None, None, None, None, c(4)]
        );
    }

    /// Fifth 0.72 and sixth 0.59 (made-up, a step of 22 %): sixth with its converter unlocked on a climb, the engine
    /// 14 to 31 % above the locked speed and moving with the load, at two rows a second. A single moment of it sits on
    /// fifth's ratio, which is why one moment names nothing: over the climb no gear is named, never fifth.
    #[test]
    fn a_slipping_converter_in_sixth_is_not_called_fifth() {
        let d = with_ratios(&[3.6, 2.1, 1.5, 1.0, 0.72, 0.59]);
        let locked = d.rpm_in(6, 70.0).unwrap();
        // the slip over the climb, row by row: it passes fifth's ratio (22 %) on the way up and on the way down
        let slip = [
            0.14, 0.17, 0.20, 0.24, 0.28, 0.31, 0.29, 0.26, 0.22, 0.18, 0.15, 0.14,
        ];
        let rows: Vec<(f64, f64)> = slip.iter().map(|s| (locked * (1.0 + s), 70.0)).collect();
        // at one moment, 20 and 22 % of slip in sixth are fifth's ratio within 2 %: the old rule called this fifth
        assert_eq!(d.candidate(locked * 1.20, kmh(70.0)), Some(5));
        assert_eq!(d.candidate(locked * 1.22, kmh(70.0)), Some(5));
        let s = series(&log(&rows, &[])).unwrap();
        let cols = columns(&s, Some(&d));
        let by_ratio = &cols.iter().find(|c| c.0 == NAMES[GEAR]).unwrap().1;
        assert!(
            by_ratio.iter().all(Option::is_none),
            "no gear is named over the climb, and never fifth: {by_ratio:?}"
        );
        let g = time_in_gears(&s, Some(&d)).unwrap();
        assert_eq!(g.reported, None);
        assert!(g.seconds.iter().all(|t| *t == 0.0));
        assert_eq!(g.none, 5.5);
        let (lo, hi) = g.ratio_none.unwrap();
        assert!((lo - 0.59 * 1.14).abs() < 0.005 && (hi - 0.59 * 1.31).abs() < 0.005);
        let w = words("climb.csv", &s, Some(&Ok(d.clone())));
        assert!(
            w.contains("| between gears or converter slipping (ratio seen 0.67 to 0.77) | | 6 s |"),
            "{w}"
        );
        // live, reading by reading: the same
        let mut hold = GearHold::default();
        assert!(rows
            .iter()
            .all(|(rpm, mph)| hold.row(d.candidate(*rpm, kmh(*mph))).is_none()));
        // once it locks, sixth is named from the third row on
        let then: Vec<(f64, f64)> = rows.iter().copied().chain([(locked, 70.0); 4]).collect();
        let s = series(&log(&then, &[])).unwrap();
        let g = time_in_gears(&s, Some(&d)).unwrap();
        assert_eq!(g.seconds[5], 1.5);
        assert_eq!(g.seconds[4], 0.0, "fifth was never the gear");
        // what the ratio alone cannot tell is said wherever a gear by ratio is given: a slip that sits steadily on the
        // step between two ratios is the lower gear's ratio, row after row
        let steady: Vec<(f64, f64)> = vec![(locked * 1.22, 70.0); 6];
        let s = series(&log(&steady, &[])).unwrap();
        let w = words("steady.csv", &s, Some(&Ok(d.clone())));
        assert!(
            w.contains(
                "A higher gear whose converter slips steadily by the step between two ratios reads the same as the \
                 lower gear locked: the ratio alone cannot tell them apart; record the transmission's own gear value \
                 (module data) to settle it."
            ),
            "{w}"
        );
    }

    /// The transmission's own gear value, where the recording holds it, is the gear in use: sixth through a steady
    /// slip that sits on fifth's ratio is shown as sixth, the gear by ratio beside it only as a cross-check, and the
    /// rows where the two differ are counted and said.
    #[test]
    fn the_transmissions_own_gear_is_the_gear_in_use() {
        let d = with_ratios(&[3.6, 2.1, 1.5, 1.0, 0.72, 0.59]);
        let locked = d.rpm_in(6, 70.0).unwrap();
        // 3 s locked in sixth, then 3 s slipping 22 % (fifth's ratio exactly), at two rows a second
        let rows: Vec<(f64, f64)> = [(locked, 70.0); 6]
            .into_iter()
            .chain([(locked * 1.22, 70.0); 6])
            .collect();
        // the recorder's module columns: the gear read every sweep but one, lock-up as text (no number), and values a
        // gear must not be taken from
        let gear: Vec<Option<f64>> = (0..12).map(|i| (i != 7).then_some(6.0)).collect();
        let text = log(
            &rows,
            &[
                ("gear ratio (701 22 1F11)", vec![Some(0.59); 12]),
                ("shift lever position (701 22 1F11)", vec![Some(4.0); 12]),
                ("gear (701 22 1F11)", gear),
                ("Gearbox oil (701 22 1F11) [°C]", vec![Some(5.0); 12]),
            ],
        );
        let s = series(&text).unwrap();
        let c = reported_gear_column(&s, Some(6)).unwrap();
        assert_eq!(s.names[c], "gear (701 22 1F11)");
        let cols = columns(&s, Some(&d));
        let names: Vec<&str> = cols.iter().map(|c| c.0.as_str()).collect();
        assert_eq!(&names[names.len() - 2..], [REPORTED_GEAR, NAMES[GEAR]]);
        let col = |n: &str| &cols.iter().find(|c| c.0 == n).unwrap().1;
        // sixth in every row: the one row without a reading takes the one half a second before
        assert!(col(REPORTED_GEAR).iter().all(|g| *g == Some(6.0)));
        // by ratio: sixth while locked, fifth while it slips steadily by the step
        assert_eq!(
            col(NAMES[GEAR])
                .iter()
                .map(|g| g.map(|g| g as usize))
                .collect::<Vec<_>>(),
            [[Some(6); 6], [Some(5); 6]].concat()
        );
        let g = time_in_gears(&s, Some(&d)).unwrap();
        assert_eq!(g.reported.as_deref(), Some("gear (701 22 1F11)"));
        assert_eq!((g.seconds[5], g.seconds[4]), (5.5, 0.0));
        assert_eq!((g.agree, g.disagree), (6, 6));
        let w = words("slip.csv", &s, Some(&Ok(d.clone())));
        assert!(
            w.contains("Gear in use, as the transmission reports it (the recording's \"gear (701 22 1F11)\"):")
                && w.contains("| 6 | 0.59 | 6 s |")
                && w.contains("| 5 | 0.72 | 0 s |"),
            "{w}"
        );
        assert!(
            w.contains("It named a gear in 12 rows: the transmission's in 6, ANOTHER in 6 (the converter slipping steadily by the step between two gears"),
            "{w}"
        );
        // ICA-277: a recording that marks the value unverified: said with it, in the cross-check and beside its line
        let marked = format!("# unverified: \"gear (701 22 1F11)\"\n{text}");
        let u = series(&marked).unwrap();
        let w = words("slip.csv", &u, Some(&Ok(d.clone())));
        assert!(
            w.contains(
                "(the recording's \"gear (701 22 1F11)\", UNVERIFIED: not checked on the vehicle"
            ) && w.contains("ANOTHER in 6 (the unverified value may not be the gear;")
                && !w.contains("the transmission's own value is the gear in use"),
            "{w}"
        );
        let shown = |s: Series| {
            let s = extended(s, Some(&d));
            let c = s.names.iter().position(|n| n == REPORTED_GEAR).unwrap();
            s.mark(c)
        };
        assert_eq!(shown(u), crate::drivelog::UNVERIFIED);
        assert_eq!(shown(s.clone()), "");
        // and a value known to be right is the gear before a guess, whatever the guess is named
        let two = log(
            &rows,
            &[
                ("Gear (700 22 1F30)", vec![Some(2.0); 12]),
                ("Current gear (701 22 1F11)", vec![Some(6.0); 12]),
            ],
        );
        let of = |t: &str| {
            let s = series(t).unwrap();
            s.names[reported_gear_column(&s, Some(6)).unwrap()].clone()
        };
        assert_eq!(of(&two), "Gear (700 22 1F30)");
        assert_eq!(
            of(&format!("# unverified: \"Gear (700 22 1F30)\"\n{two}")),
            "Current gear (701 22 1F11)"
        );
        // without ratios entered the transmission's value still gives the gear; the cross-check says why it is not made
        let none = Drivetrain::resolve(&Gearing::default(), None);
        let w = words("slip.csv", &s, Some(&none));
        assert!(
            w.contains("| 6 | - | 6 s |")
                && w.contains("No cross-check by ratio: no transmission ratios entered"),
            "{w}"
        );
        assert_eq!(time_in_gears(&s, None).unwrap().seconds[5], 5.5);
        // a value that is not whole numbers, or runs past the gears entered, is not taken for the gear
        assert_eq!(reported_gear_column(&s, Some(5)), None);
        let odd = log(
            &rows,
            &[("current gear (701 22 1F11)", vec![Some(2.5); 12])],
        );
        assert_eq!(reported_gear_column(&series(&odd).unwrap(), None), None);
        // 0 is neutral or park: no gear, not first
        let park = log(
            &rows,
            &[(
                "current gear (701 22 1F11)",
                [vec![Some(0.0); 6], vec![Some(3.0); 6]].concat(),
            )],
        );
        let s = series(&park).unwrap();
        let g = time_in_gears(&s, None).unwrap();
        assert_eq!((g.none, g.seconds[2]), (3.0, 2.5));
        assert_eq!(module_value("gear (701 22 1F11)"), Some("gear"));
        assert_eq!(
            module_value("knock correction (700 22 1F01) [°]"),
            Some("knock correction")
        );
        assert_eq!(module_value("Engine speed [rpm]"), None);
        assert_eq!(module_value(REPORTED_GEAR), None);
        assert_eq!(module_value("700 22 1F01 answer [hex]"), None);
    }

    /// The speed the gear is worked out from is the corrected one: a vehicle regeared from 3.50 to 4.00 on taller tires
    /// that measures speed at the transmission reads low, and the gear comes out right only with the correction. With
    /// no tires saved the reading is used as it is, and that is said.
    #[test]
    fn the_gear_uses_the_corrected_speed_and_the_saved_tires() {
        let tires = TireSetting {
            stock: "265/70R17".into(),
            installed: "285/70R17".into(),
            at_transmission: true,
            stock_ratio: Some(3.5),
            installed_ratio: Some(4.0),
            measured: None,
        };
        let g = Gearing {
            transmission: vec![3.5, 2.0, 1.4, 1.0, 0.75],
            ..Default::default()
        };
        let d = Drivetrain::resolve(&g, Some(&tires)).unwrap();
        // the axle and the tire come from the tire setting: the installed ratio, the installed tire
        assert_eq!(d.axle, 4.0);
        let installed = icarus_core::tires::Tire::parse("285/70R17").unwrap();
        assert_eq!(d.revs_per_mile, installed.revs_per_mile());
        assert_eq!(d.speed_factor, tires.factor().unwrap());
        assert!(
            (d.speed_factor - 0.9055).abs() < 0.001,
            "{}",
            d.speed_factor
        );
        assert!(!d.speed_as_read && d.caution().is_none());
        // really 60 mph in fourth; the vehicle reads 60 / 0.9055 = 66.3 mph
        let rpm = d.rpm_in(4, 60.0).unwrap();
        let read = kmh(60.0) / d.speed_factor;
        assert!((d.mph(read) - 60.0).abs() < 1e-9);
        assert_eq!(d.held(&[(rpm, read); 3]), Some(4));
        let uncorrected = Drivetrain {
            speed_factor: 1.0,
            ..d.clone()
        };
        assert_eq!(uncorrected.candidate(rpm, read), None, "9.5 % off: no gear");
        // the gearing file's own axle, tire and maker's figure take the place of the tire setting's
        let own = Gearing {
            axle: Some(4.3),
            tire: Some("265/70R17".into()),
            ..g.clone()
        };
        let d = Drivetrain::resolve(&own, Some(&tires)).unwrap();
        assert_eq!(d.axle, 4.3);
        assert_eq!(
            d.revs_per_mile,
            icarus_core::tires::Tire::parse("265/70R17")
                .unwrap()
                .revs_per_mile()
        );
        // a tire in the gearing file with no tires saved: the gear is worked out, on the speed as read, and that is said
        let d = Drivetrain::resolve(&own, None).unwrap();
        assert_eq!(d.speed_factor, 1.0);
        assert!(d.speed_as_read);
        assert!(d
            .caution()
            .unwrap()
            .contains("no tires are saved for this vehicle (icarus garage tires), so its speed reading is used as it is"));
        let s = series(&log(&[(2000.0, 40.0); 4], &[])).unwrap();
        assert!(
            words("x.csv", &s, Some(&Ok(d)))
                .contains("\nNote: no tires are saved for this vehicle"),
            "said in the recording's summary"
        );
        // what is missing is said, never filled in
        let e = Drivetrain::resolve(&Gearing::default(), Some(&tires)).unwrap_err();
        assert!(e.contains("no transmission ratios entered"), "{e}");
        let e = Drivetrain::resolve(&g, None).unwrap_err();
        assert!(e.contains("no axle ratio entered"), "{e}");
        let with_axle = Gearing {
            axle: Some(4.0),
            ..g.clone()
        };
        let e = Drivetrain::resolve(&with_axle, None).unwrap_err();
        assert!(e.contains("no tire size entered"), "{e}");
    }

    /// ICA-119's done, at two rows a second: a test log held at a known engine speed and road speed in each gear gives
    /// the right gear in those rows, with vacuum, AFR and total trims beside it, and the time spent in each gear.
    #[test]
    fn a_log_in_each_gear_gives_the_right_gear() {
        let d = made_up();
        // (rpm, mph, the gear expected), each held for four rows (2 s); the stop and the slipping row hold no gear
        let held: [(f64, f64, Option<usize>); 7] = [
            (700.0, 0.0, None),
            (2100.0, 15.0, Some(1)),
            (2400.0, 30.0, Some(2)),
            (2520.0, 45.0, Some(3)),
            (2400.0, 60.0, Some(4)),
            (2760.0, 60.0, None),
            (1800.0, 60.0, Some(5)),
        ];
        let rows: Vec<(f64, f64)> = held.iter().flat_map(|h| [(h.0, h.1); 4]).collect();
        let s = series(&log(&rows, &[])).unwrap();
        let cols = columns(&s, Some(&d));
        let col = |k: usize| &cols.iter().find(|c| c.0 == NAMES[k]).unwrap().1;
        assert_eq!(
            cols.iter().map(|c| c.0.as_str()).collect::<Vec<_>>(),
            [NAMES[0], NAMES[1], NAMES[2], NAMES[4], NAMES[6]],
            "bank 2 is not in this log, nor the transmission's own gear: no column for them"
        );
        let gears: Vec<Option<usize>> = col(GEAR).iter().map(|g| g.map(|g| g as usize)).collect();
        assert_eq!(
            gears,
            held.iter().flat_map(|h| [h.2; 4]).collect::<Vec<_>>(),
            "each row's gear"
        );
        // by hand: (101 - 35) x 0.2953 = 19.49 inHg in every row, the barometric reading carried from the first
        assert!(col(VACUUM)
            .iter()
            .all(|v| (v.unwrap() - 19.4898).abs() < 1e-9));
        assert!(col(1).iter().all(|v| (v.unwrap() - 12.495).abs() < 1e-9));
        assert!(col(2).iter().all(|v| (v.unwrap() - 14.7).abs() < 1e-9));
        assert!(col(4).iter().all(|v| *v == Some(2.5)));
        // without a drivetrain: the same columns but the gear's
        let bare = columns(&s, None);
        assert_eq!(bare.len(), 4);
        assert!(bare.iter().all(|c| c.0 != NAMES[GEAR]));
        // 2 s in each of gears 1 to 4, 1.5 s in fifth (the last row has no next row), 2 s moving with none named
        let g = time_in_gears(&s, Some(&d)).unwrap();
        assert_eq!(g.seconds, [2.0, 2.0, 2.0, 2.0, 1.5]);
        assert_eq!((g.none, g.reported.as_deref()), (2.0, None));
        let (lo, hi) = g.ratio_none.unwrap();
        assert!((lo - 1.15).abs() < 0.005 && (hi - 1.15).abs() < 0.005);
        let ext = extended(s.clone(), Some(&d));
        assert_eq!(ext.names.len(), s.names.len() + 5);
        assert_eq!(ext.find(&["gear by ratio"]), Some(s.names.len() + 4));
        let w = words("gears.csv", &s, Some(&Ok(d.clone())));
        assert!(
            w.contains("Manifold vacuum (barometric less manifold pressure): 19.5 to 19.5 inHg (66 to 66 kPa) over 28 readings, about one every 0.5 s."),
            "{w}"
        );
        assert!(
            w.contains("AFR (lambda x 14.7): commanded 12.5 to 12.5, mean 12.5; bank 1 measured 14.7 to 14.7, mean 14.7. AFR here is lambda x 14.7, gasoline's scale"),
            "{w}"
        );
        assert!(
            w.contains("Total fuel trim (short + long term, every reading): bank 1 +2.5 to +2.5 %, mean +2.5 %."),
            "{w}"
        );
        assert!(
            w.contains("Gear by ratio (this recording holds no gear value from the transmission itself): engine speed against road speed (the reading x1.000), axle 4 and 600 tire revolutions a mile; a gear is named only where the ratio seen stays within 2 % of its own for 3 rows or more in a row"),
            "{w}"
        );
        assert!(
            w.contains("| 4 | 1 | 2 s |")
                && w.contains("| 5 | 0.75 | 2 s |")
                && w.contains(
                    "| between gears or converter slipping (ratio seen 1.15 to 1.15) | | 2 s |"
                ),
            "{w}"
        );
        // a gear held for two rows only (a second) is not named: one row a gear is no log "in" that gear
        let brief: Vec<(f64, f64)> = held.iter().flat_map(|h| [(h.0, h.1); 2]).collect();
        let s2 = series(&log(&brief, &[])).unwrap();
        let g = time_in_gears(&s2, Some(&d)).unwrap();
        assert!(g.seconds.iter().all(|t| *t == 0.0));
        assert!(words("brief.csv", &s2, Some(&Ok(d.clone()))).contains(
            "No gear was named at all while moving: either no gear's ratio held for three rows"
        ));
        // no ratios entered, or the vehicle not known: said, no gear guessed
        let w = words(
            "gears.csv",
            &s,
            Some(&Drivetrain::resolve(&Gearing::default(), None)),
        );
        assert!(
            w.contains("Gear in use: not worked out: no transmission ratios entered"),
            "{w}"
        );
        assert!(words("gears.csv", &s, None)
            .contains("which vehicle this recording is from is not known"));
        // a barometric reading too old is not used
        let mut old = s.clone();
        for t in old.t.iter_mut().skip(1) {
            *t += BARO_HOLD_S + 1.0;
        }
        let v = &columns(&old, None)[0].1;
        assert!(v[0].is_some() && v[1..].iter().all(Option::is_none));
    }

    /// Fuel cut is not a mixture: a row where the engine computer reports lambda 0.48 with the injectors off, and the
    /// sensor's climb to 1.99 and back, stay out of the AFR ranges, counted, and never read as rich or lean.
    #[test]
    fn fuel_cut_is_left_out_of_the_afr_ranges() {
        let mut s = series(&log(&[(1800.0, 60.0); 20], &[])).unwrap();
        let (commanded, sensor) = (column(&s, 0x44).unwrap(), column(&s, 0x34).unwrap());
        // coasting from 4.0 to 5.0 s (rows 8 to 10): commanded 0.48, the sensor through 1.30 to 1.99 and back by 6.0 s
        for (i, c, m) in [
            (7, 0.85, 1.30),
            (8, 0.48, 1.99),
            (9, 0.48, 1.99),
            (10, 0.48, 1.99),
            (11, 0.85, 1.40),
            (12, 0.85, 1.10),
        ] {
            s.cols[commanded][i] = Some(c);
            s.cols[sensor][i] = Some(m);
        }
        let w = words("coast.csv", &s, None);
        assert!(
            w.contains("AFR (lambda x 14.7): commanded 12.5 to 12.5, mean 12.5; bank 1 measured 14.7 to 14.7, mean 14.7."),
            "{w}"
        );
        assert!(
            w.contains(
                "Fuel cut: 3 rows with commanded lambda under 0.6 or a sensor at lambda 1.5 or more (coasting, or a \
                 limiter: only air passes), left out of the AFR ranges with the rows 1 s either side of them; that is \
                 neither a rich nor a lean mixture."
            ),
            "{w}"
        );
        // without a cut nothing is said about one
        let s = series(&log(&[(1800.0, 60.0); 20], &[])).unwrap();
        assert!(!words("cruise.csv", &s, None).contains("Fuel cut"));
    }

    /// Manifold pressure is read in turn, every few rows: the vacuum summary says how often it came, and that a short
    /// pull may hold none.
    #[test]
    fn the_vacuum_summary_says_how_often_it_was_read() {
        // 60 rows at two a second, manifold pressure in every eighth (one reading every 4 s)
        let mut s = series(&log(&[(1800.0, 60.0); 60], &[])).unwrap();
        let map = column(&s, 0x0B).unwrap();
        for (i, v) in s.cols[map].iter_mut().enumerate() {
            if i % 8 != 0 {
                *v = None;
            }
        }
        let w = words("sparse.csv", &s, None);
        assert!(
            w.contains(
                "over 8 readings, about one every 4 s: manifold pressure is read in turn, not in every row, so a short \
                 pull may hold no reading."
            ),
            "{w}"
        );
        // one reading alone
        for v in s.cols[map].iter_mut().skip(1) {
            *v = None;
        }
        assert!(words("one.csv", &s, None).contains(
            "over 1 reading: manifold pressure is read in turn, not in every row, so a short pull may hold no reading."
        ));
    }

    /// Live: each derived value from the standard values read, only those whose values are there.
    #[test]
    fn live_values_from_what_is_read() {
        let d = made_up();
        let read: &[(u8, f64)] = &[
            (0x33, 101.0),
            (0x0B, 35.0),
            (0x44, 0.85),
            (0x34, 0.9),
            (0x28, 1.0),
            (0x06, -1.5),
            (0x07, 4.0),
            (0x08, 3.0),
            (0x0C, 2400.0),
            (0x0D, kmh(60.0)),
        ];
        let get = |p: u8| read.iter().find(|r| r.0 == p).map(|r| r.1);
        // the gear is the caller's, from the last three readings of engine speed and road speed
        let gear = d.held(&[(2400.0, kmh(60.0)); 3]);
        let v = values(&get, gear);
        assert!((v[0].unwrap() - 19.4898).abs() < 1e-9);
        assert!((v[1].unwrap() - 12.495).abs() < 1e-9);
        assert!(
            (v[2].unwrap() - 13.23).abs() < 1e-9,
            "the current-type sensor"
        );
        assert!(
            (v[3].unwrap() - 14.7).abs() < 1e-9,
            "the voltage-type sensor"
        );
        assert_eq!(v[4], Some(2.5));
        assert_eq!(v[5], None, "bank 2's long-term trim was not read");
        assert_eq!(v[6], Some(4.0));
        assert_eq!(values(&get, None)[6], None, "no gear held, no gear");
        let pids: Vec<u8> = read.iter().map(|r| r.0).collect();
        assert_eq!(available(&pids, true), [0, 1, 2, 3, 4, 6]);
        assert_eq!(available(&pids, false), [0, 1, 2, 3, 4]);
        assert_eq!(available(&[0x0C, 0x0D], true), [6]);
        assert!(available(&[0x0C, 0x0B], true).is_empty());
    }

    /// The gearing file: saved and read back, keys of my own kept, a typo said and nothing replaced.
    #[test]
    fn the_gearing_file_is_kept_whole() {
        let dir = crate::test_home().join("derived-gearing");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(load(&dir), Ok(Gearing::default()));
        assert!(Gearing::default().is_empty());
        let (g, path) = update(&dir, |g| {
            g.transmission = parse_ratios("3.5, 2.0 1.4 1.0 0.75")?;
            g.axle = Some(4.1);
            Ok(())
        })
        .unwrap();
        assert_eq!(g.words(), "5 gears (3.5, 2, 1.4, 1, 0.75), axle 4.1");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.starts_with("# Icarus: this vehicle's gearing")
                && text.contains("transmission = [3.5, 2.0, 1.4, 1.0, 0.75]")
                && text.contains("axle = 4.1"),
            "{text}"
        );
        // a key of my own, by hand: kept through a save
        std::fs::write(
            &path,
            format!("source = \"service manual, made up\"\n{text}"),
        )
        .unwrap();
        let (g, _) = update(&dir, |g| {
            g.tire = Some("265/70R17".into());
            Ok(())
        })
        .unwrap();
        assert_eq!(g.transmission.len(), 5);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("source = \"service manual, made up\"")
                && text.contains("tire = \"265/70R17\""),
            "{text}"
        );
        // ratios out of order (a typo), and numbers no vehicle has: refused, the file as it was
        for bad in ["3.5 2.0 2.4 1.0", "3.5 0", "35 2.0"] {
            let e = update(&dir, |g| {
                g.transmission = parse_ratios(bad)?;
                Ok(())
            })
            .unwrap_err();
            assert!(e.contains("transmission"), "{bad}: {e}");
        }
        assert!(parse_ratios("3.5 x").is_err());
        assert!(update(&dir, |g| {
            g.axle = Some(48.8);
            Ok(())
        })
        .is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        // a file that does not read is reported, not taken as empty and not replaced
        std::fs::write(&path, "transmission = [3.5, 2.0\n").unwrap();
        assert!(load(&dir).unwrap_err().contains(FILE));
        assert!(update(&dir, |g| {
            g.axle = Some(4.1);
            Ok(())
        })
        .is_err());
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "transmission = [3.5, 2.0\n"
        );
    }

    /// A recording's drivetrain is its own vehicle's: found by its `# vehicle:` line (or the Logs folder it is in), the
    /// tires by the VIN in that folder's `vehicle.toml`.
    #[test]
    fn a_recordings_drivetrain_is_its_vehicles() {
        let lib = crate::test_home().join("derived-lib");
        let _ = std::fs::remove_dir_all(&lib);
        let vin = "1ABCDEFGH12345678";
        let dir = crate::garage::ensure_in(&lib, vin, Some("Made-up Truck")).unwrap();
        update(&dir, |g| {
            g.transmission = vec![3.5, 2.0, 1.4, 1.0, 0.75];
            Ok(())
        })
        .unwrap();
        let tires = lib.join("tires.toml");
        crate::garage::set_tires_in(
            &tires,
            vin,
            Some(TireSetting {
                stock: "265/70R17".into(),
                installed: "285/70R17".into(),
                at_transmission: false,
                stock_ratio: Some(3.5),
                installed_ratio: Some(4.0),
                measured: None,
            }),
        )
        .unwrap();
        let text = "# adapter: x\n# vehicle: Made-up Truck\ntime_s\n";
        assert_eq!(vehicle_dir(&lib, None, text), Some(dir.clone()));
        let in_logs = dir.join("Logs/drive.csv");
        assert_eq!(
            vehicle_dir(&lib, Some(&in_logs), "time_s\n"),
            Some(dir.clone())
        );
        assert_eq!(
            vehicle_dir(&lib, Some(&lib.join("drive.csv")), "time_s\n"),
            None
        );
        assert_eq!(vehicle_dir(&lib, None, "# vehicle: ../x\ntime_s\n"), None);
        let d = drivetrain_in(&dir, Some(&tires)).unwrap();
        assert_eq!((d.ratios.len(), d.axle), (5, 4.0));
        assert!((d.speed_factor - 1.0349).abs() < 0.001);
        // without the tires file: the axle is not known, and that is said
        assert!(drivetrain_in(&dir, None)
            .unwrap_err()
            .contains("no axle ratio entered"));
    }
}
