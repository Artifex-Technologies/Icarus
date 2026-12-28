//! The vehicles Icarus has met, by VIN, with the name the person gave them ("2017 Toyota Tacoma 3.5L V6"): a VIN gives the
//! model year and the maker, not the model, and searches and parts links need the model. Kept in
//! `~/.config/icarus/garage.toml` on this computer only (a flat VIN = "year make model engine" map, as older installs have it).
//!
//! What the person adds beyond that (a name of their own, the sub-model, drivetrain, transmission, the miles) is a vehicle's
//! `Details`, kept beside it in `~/.config/icarus/details.toml`: the Garage page lists a vehicle as
//! "2017 Toyota Tacoma V6 - Old Blue" (`label`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// A vehicle's name split into year, make, model and the rest (engine, trim).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Described {
    pub year: Option<u16>,
    pub make: String,
    pub model: String,
    pub rest: String,
}

impl Described {
    /// "2017 Toyota Tacoma 3.5L V6" (a year first is optional).
    pub fn parse(s: &str) -> Described {
        let mut w = s.split_whitespace().peekable();
        let year = w
            .peek()
            .and_then(|y| y.parse::<u16>().ok())
            .filter(|y| (1950..=2100).contains(y));
        if year.is_some() {
            w.next();
        }
        let make = w.next().unwrap_or("").to_string();
        let model = w.next().unwrap_or("").to_string();
        Described {
            year,
            make,
            model,
            rest: w.collect::<Vec<_>>().join(" "),
        }
    }

    /// The engine's size from the rest ("3.5L" of "3.5L V6"), if it gives one.
    pub fn engine_size(&self) -> String {
        self.rest
            .split_whitespace()
            .find(|w| is_size(w))
            .unwrap_or("")
            .to_string()
    }

    /// The engine without its size ("V6" of "3.5L V6").
    pub fn engine(&self) -> String {
        self.rest
            .split_whitespace()
            .filter(|w| !is_size(w))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// From its parts as the Garage page edits them: the size before the engine, as a description reads ("3.5L V6").
    pub fn from_parts(
        year: Option<u16>,
        make: &str,
        model: &str,
        engine_size: &str,
        engine: &str,
    ) -> Described {
        let rest = [engine_size.trim(), engine.trim()]
            .into_iter()
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        Described {
            year,
            make: make.trim().to_string(),
            model: model.trim().to_string(),
            rest,
        }
    }

    pub fn name(&self) -> String {
        [
            self.year.map(|y| y.to_string()).unwrap_or_default(),
            self.make.clone(),
            self.model.clone(),
            self.rest.clone(),
        ]
        .into_iter()
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
    }
}

/// An engine size as written: "3.5L", "2.7l", "5.0L".
fn is_size(w: &str) -> bool {
    let Some(n) = w.strip_suffix('L').or_else(|| w.strip_suffix('l')) else {
        return false;
    };
    !n.is_empty() && n.parse::<f64>().is_ok_and(|v| v > 0.0 && v < 20.0)
}

/// What the person tells about a vehicle beyond its description: a name of their own and what a VIN does not give.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Details {
    /// a name of their own ("Old Blue")
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub nickname: String,
    /// the trim ("TRD Off-Road")
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sub_model: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub drivetrain: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub transmission: String,
    /// the odometer as last written down
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub miles: Option<u32>,
}

/// How the Garage page lists a vehicle: "2017 Toyota Tacoma V6 - Old Blue" (year, make, model and engine, then its own name);
/// the parts it has, else its own name, else the VIN.
pub fn label(vin: &str, described: Option<&Described>, details: &Details) -> String {
    let car = described
        .map(|d| {
            let engine = if d.engine().is_empty() {
                d.engine_size()
            } else {
                d.engine()
            };
            [
                d.year.map(|y| y.to_string()).unwrap_or_default(),
                d.make.clone(),
                d.model.clone(),
                engine,
            ]
            .into_iter()
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
        })
        .unwrap_or_default();
    let own = details.nickname.trim();
    match (car.is_empty(), own.is_empty()) {
        (false, false) => format!("{car} - {own}"),
        (false, true) => car,
        (true, false) => own.to_string(),
        (true, true) => vin.to_string(),
    }
}

pub fn details_path() -> Option<PathBuf> {
    crate::vehicles::user_dir().and_then(|d| d.parent().map(|p| p.join("details.toml")))
}

fn details_all(file: &Path) -> BTreeMap<String, Details> {
    std::fs::read_to_string(file)
        .ok()
        .and_then(|t| toml::from_str(&t).ok())
        .unwrap_or_default()
}

/// A vehicle's details in `file` (none saved: empty).
pub fn details_in(file: &Path, vin: &str) -> Details {
    details_all(file)
        .remove(&vin.trim().to_uppercase())
        .unwrap_or_default()
}

/// A vehicle's details (none saved: empty).
pub fn details(vin: &str) -> Details {
    details_path()
        .map(|p| details_in(&p, vin))
        .unwrap_or_default()
}

/// Saves a vehicle's details in `file` (all empty: forgotten), the text fields trimmed.
pub fn set_details_in(file: &Path, vin: &str, d: &Details) -> Result<(), String> {
    crate::guest::writes("a vehicle's details")?;
    // forgetting an entry is always allowed; saving one needs a VIN that names a vehicle
    if *d != Details::default() {
        unsavable(vin)?;
    }
    let tidy = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let d = Details {
        nickname: tidy(&d.nickname),
        sub_model: tidy(&d.sub_model),
        drivetrain: tidy(&d.drivetrain),
        transmission: tidy(&d.transmission),
        miles: d.miles,
    };
    let mut all = details_all(file);
    if d == Details::default() {
        all.remove(&vin.trim().to_uppercase());
    } else {
        all.insert(vin.trim().to_uppercase(), d);
    }
    let body = toml::to_string(&all).map_err(|e| e.to_string())?;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let tmp = file.with_extension("tmp");
    std::fs::write(
        &tmp,
        format!("# Icarus: what you told it about each vehicle (its own name, sub-model, drivetrain, transmission, miles), by VIN. On this computer only.\n{body}"),
    )
    .and_then(|_| std::fs::rename(&tmp, file))
    .map_err(|e| format!("{}: {e}", file.display()))
}

pub fn set_details(vin: &str, d: &Details) -> Result<(), String> {
    set_details_in(&details_path().ok_or("no config folder")?, vin, d)
}

/// The vehicle library: `~/Documents/Icarus/Vehicles`, a folder per vehicle.
pub fn library() -> PathBuf {
    crate::env("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("Documents/Icarus/Vehicles")
}

/// The folders inside a vehicle's folder.
pub const FOLDERS: [&str; 5] = [
    "OEM tunes",
    "Custom tunes",
    "Definitions",
    "Reports",
    "Logs",
];
const ABOUT: &str = "vehicle.toml";

/// A name as a folder name: no slashes or control characters, at most 80 characters.
fn folder_name(s: &str) -> String {
    let t: String = s
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect();
    let t = t.trim().trim_matches('.').to_string();
    t.chars().take(80).collect()
}

fn vin_in(dir: &Path) -> Option<String> {
    let t = std::fs::read_to_string(dir.join(ABOUT)).ok()?;
    let v: toml::Table = toml::from_str(&t).ok()?;
    v.get("vin").and_then(|x| x.as_str()).map(str::to_string)
}

/// Where a vehicle's folder is (or would be) in `lib`: its name, else its VIN; a name another vehicle's folder already
/// has gets the end of the VIN added. The VIN goes into the path only as letters and digits (`vin_text`), so whatever
/// is handed in for one, the folder is inside `lib`.
pub fn folder_in(lib: &Path, vin: &str, name: Option<&str>) -> PathBuf {
    let safe = vin_text(vin);
    let base = name
        .map(folder_name)
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| safe.clone());
    let p = lib.join(&base);
    match vin_in(&p) {
        Some(v) if v != vin => lib.join(format!(
            "{base} ({})",
            &safe[safe.len().saturating_sub(6)..]
        )),
        _ => p,
    }
}

/// A VIN as it may stand in a path: its letters and digits, anything else an underscore, at most 17 characters, and
/// never empty (so it is never `.` or `..`, and never leads out of the folder it is joined to).
fn vin_text(vin: &str) -> String {
    let t: String = vin
        .trim()
        .chars()
        .take(17)
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    if t.is_empty() {
        "_".into()
    } else {
        t
    }
}

/// Makes a vehicle's folder with its subfolders and its `vehicle.toml` (VIN and name). Not for a VIN that cannot
/// name a vehicle (`storable`): the VIN is the folder's name where the vehicle has no other.
pub fn ensure_in(lib: &Path, vin: &str, name: Option<&str>) -> std::io::Result<PathBuf> {
    // a guest's vehicle gets no folder (ICA-172); nor is another's made or renamed meanwhile
    crate::guest::writes_io("a vehicle's folder")?;
    if !storable(vin) {
        return Err(std::io::Error::other(
            "a blank VIN, or one that is not 17 letters and digits, names no vehicle folder",
        ));
    }
    let dir = folder_in(lib, vin, name);
    for f in FOLDERS {
        std::fs::create_dir_all(dir.join(f))?;
    }
    let mut about = toml::Table::new();
    about.insert("vin".into(), vin.into());
    if let Some(n) = name {
        about.insert("name".into(), n.into());
    }
    std::fs::write(
        dir.join(ABOUT),
        format!(
            "# Icarus: this vehicle's folder.\n{}",
            toml::to_string(&about).unwrap_or_default()
        ),
    )?;
    Ok(dir)
}

/// Whether `vin` can name a vehicle in the garage: seventeen characters, each a letter or a digit, and not one
/// character repeated (`benchmake::blank`: a bench ECU's zeros or F's, a replay's asterisks). Anything else names no
/// vehicle: a filler VIN would give every blank ECU one folder, and a VIN is used as a folder's name and a key in my
/// files, so what a module sends in its place (`../`, a dot, a slash) must never get that far. Nor the simulated bench
/// ECM's donor VIN (`simecu::DONOR_VIN`, ICA-151): well-formed, but a stand-in's, and nothing it answers is a
/// vehicle's fact. Nor any VIN in a bench session (ICA-194, `bench::on`): a bench ECM gives its donor's VIN, and
/// nothing it answers may land in the garage under it.
pub fn storable(vin: &str) -> bool {
    let v = vin.trim();
    v.len() == 17
        && v.bytes().all(|b| b.is_ascii_alphanumeric())
        && !crate::benchmake::blank(v)
        && !v.eq_ignore_ascii_case(crate::simecu::DONOR_VIN)
        && !crate::bench::on()
}

/// Whether what is read of the vehicle with this VIN is kept by it: the simulated vehicle's (in Icarus's state
/// folder) and a VIN that names a vehicle (`storable`); never in a bench session (ICA-194).
pub fn keeps(vin: &str) -> bool {
    !crate::bench::on() && (vin == crate::sim::VIN || storable(vin))
}

/// Whether `vin` is no vehicle's: the simulated vehicle's, or one that cannot name a vehicle (`storable`: a replayed
/// capture's masked VIN, a blank one, one that is not a VIN at all). None has a garage folder, and nothing is kept
/// for any as a fact about a vehicle.
pub fn no_vehicle(vin: &str) -> bool {
    vin == crate::sim::VIN || !storable(vin)
}

/// Why nothing is saved under `vin` in my settings (a name, details, tires, the Read-Only switch), when it cannot
/// name a vehicle.
pub fn unsavable(vin: &str) -> Result<(), String> {
    if storable(vin) {
        Ok(())
    } else if crate::bench::on() {
        Err("a bench session (--bench): nothing is saved under a VIN".into())
    } else if crate::replay::vin_is_masked(vin) {
        Err("this is a replayed capture (its VIN is masked), not a vehicle: nothing is saved for it".into())
    } else if vin.trim().eq_ignore_ascii_case(crate::simecu::DONOR_VIN) {
        Err(
            "this is the simulated bench ECM (sim:bench), not a vehicle: nothing is saved for it"
                .into(),
        )
    } else {
        Err(
            "this VIN is blank or not a VIN (17 letters and digits), so nothing is saved under it"
                .into(),
        )
    }
}

/// Where a vehicle's own records go (setting changes, learning sessions): its folder's `Logs`, made if needed. The
/// simulated vehicle, or one whose VIN could not be read or names no vehicle (blank, not a VIN: `storable`), uses
/// `~/.local/state/icarus/sim` instead, and a replayed capture `~/.local/state/icarus/replay`, apart from both.
pub fn logs_dir(vin: Option<&str>) -> Result<PathBuf, String> {
    // not the simulated vehicle's in the state folder either (ICA-172)
    crate::guest::writes("a vehicle's Logs folder")?;
    let state = |name: &str| {
        crate::audit::path()
            .and_then(|p| p.parent().map(|d| d.join(name)))
            .ok_or("no state folder")
    };
    // a bench session's logs go under its label (ICA-194), whatever the VIN
    if let Some(dir) = crate::bench::session_folder() {
        let dir = dir?.join("Logs");
        std::fs::create_dir_all(&dir).map_err(|x| format!("{}: {x}", dir.display()))?;
        return Ok(dir);
    }
    let dir = match vin {
        Some(v) if crate::replay::vin_is_masked(v) => state("replay")?,
        Some(v) if !no_vehicle(v) => ensure(v)
            .map_err(|x| format!("the vehicle's folder could not be made: {x}"))?
            .join("Logs"),
        _ => state("sim")?,
    };
    std::fs::create_dir_all(&dir).map_err(|x| format!("{}: {x}", dir.display()))?;
    Ok(dir)
}

/// Whose shared Logs folder `path` is in, if it is in one (`logs_dir`): "the simulated vehicle's" (also every vehicle
/// whose VIN could not be read or names none) or "replayed captures'". None for a vehicle's own folder or a bench label's.
pub fn shared_logs(path: &Path) -> Option<&'static str> {
    let state = crate::audit::path()?.parent()?.to_path_buf();
    if path.starts_with(state.join("sim")) {
        Some("the simulated vehicle's")
    } else if path.starts_with(state.join("replay")) {
        Some("replayed captures'")
    } else {
        None
    }
}

/// The name of this vehicle's folder in `lib` when the vehicle has a name of its own (`name`), for a recording's
/// `# vehicle:` line: "2017 Toyota Tacoma 3.5L V6". None for an unnamed vehicle, whose folder is its VIN (a recording does
/// not carry the VIN), and for the simulated vehicle or a replayed capture.
pub fn folder_label_in(lib: &Path, vin: &str, name: Option<&str>) -> Option<String> {
    if no_vehicle(vin) {
        return None;
    }
    name.map(folder_name).filter(|n| !n.is_empty())?;
    folder_in(lib, vin, name)
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
}

/// `folder_label_in` for the garage on this computer.
pub fn folder_label(vin: &str) -> Option<String> {
    if no_vehicle(vin) {
        return None;
    }
    folder_label_in(&library(), vin, load().get(vin).map(String::as_str))
}

/// This vehicle's folder, made if needed (the simulated vehicle has none, and neither has a replayed capture: its
/// VIN is masked, and what it answers is not a vehicle of mine; nor a blank VIN or one that is not a VIN, `storable`).
pub fn ensure(vin: &str) -> std::io::Result<PathBuf> {
    if vin == crate::sim::VIN {
        return Err(std::io::Error::other("the simulated vehicle has no folder"));
    }
    if crate::replay::vin_is_masked(vin) {
        return Err(std::io::Error::other(
            "a replayed capture has no folder (its VIN is masked)",
        ));
    }
    let names = load();
    ensure_in(&library(), vin, names.get(vin).map(String::as_str))
}

/// The vehicles in `lib`: (VIN, name, folder).
pub fn vehicles_in(lib: &Path) -> Vec<(String, Option<String>, PathBuf)> {
    let mut out: Vec<(String, Option<String>, PathBuf)> = std::fs::read_dir(lib)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter_map(|d| {
            let t = std::fs::read_to_string(d.join(ABOUT)).ok()?;
            let v: toml::Table = toml::from_str(&t).ok()?;
            Some((
                v.get("vin")?.as_str()?.to_string(),
                v.get("name").and_then(|n| n.as_str()).map(str::to_string),
                d,
            ))
        })
        .collect();
    out.sort_by(|a, b| {
        a.1.clone()
            .unwrap_or(a.0.clone())
            .cmp(&b.1.clone().unwrap_or(b.0.clone()))
    });
    out
}

pub fn vehicles() -> Vec<(String, Option<String>, PathBuf)> {
    vehicles_in(&library())
}

/// The files in one of a vehicle's folders: (name, bytes), sorted by name.
pub fn files(dir: &Path, sub: &str) -> Vec<(String, u64)> {
    let mut v: Vec<(String, u64)> = std::fs::read_dir(dir.join(sub))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| {
            (
                e.file_name().to_string_lossy().to_string(),
                e.metadata().map(|m| m.len()).unwrap_or(0),
            )
        })
        .collect();
    v.sort();
    v
}

/// Copies a tune into the vehicle's folder: into "OEM tunes" read-only (a stock image must never be changed or replaced by
/// accident: it is the way back), or into "Custom tunes". Never over an existing file: a second copy gets " (2)".
pub fn import(dir: &Path, src: &Path, oem: bool) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    crate::guest::writes_io("a tune in a vehicle's folder")?;
    let sub = dir.join(if oem { "OEM tunes" } else { "Custom tunes" });
    std::fs::create_dir_all(&sub)?;
    let name = src
        .file_name()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "no file name"))?
        .to_string_lossy()
        .to_string();
    let (stem, ext) = match name.rsplit_once('.') {
        Some((a, b)) => (a.to_string(), format!(".{b}")),
        None => (name.clone(), String::new()),
    };
    let target = std::iter::once(sub.join(&name))
        .chain((2..).map(|n| sub.join(format!("{stem} ({n}){ext}"))))
        .find(|p| !p.exists())
        .unwrap();
    std::fs::copy(src, &target)?;
    let mode = if oem { 0o444 } else { 0o644 };
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(mode))?;
    Ok(target)
}

pub fn path() -> Option<PathBuf> {
    crate::vehicles::user_dir().and_then(|d| d.parent().map(|p| p.join("garage.toml")))
}

/// VIN -> name.
pub fn load() -> BTreeMap<String, String> {
    path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| toml::from_str(&t).ok())
        .unwrap_or_default()
}

/// The model year of the vehicle with this VIN: the VIN's, its 30-year cycle settled by the year I named it by in the
/// garage (`vin::model_year`: a digit in position 7 otherwise reads a 2017 as a 1987).
pub fn model_year(vin: Option<&str>) -> Option<u16> {
    crate::vin::model_year(vin, vin.and_then(get).and_then(|d| d.year))
}

/// The vehicle's model: from the name I gave it, else the one its VIN names (`vinmodel`, offline). None when neither says.
pub fn model(vin: Option<&str>) -> Option<String> {
    let vin = vin?;
    get(vin)
        .map(|d| d.model)
        .filter(|m| !m.is_empty())
        .or_else(|| crate::vinmodel::model(vin, model_year(Some(vin))?).map(str::to_string))
}

pub fn get(vin: &str) -> Option<Described> {
    load()
        .get(&vin.trim().to_uppercase())
        .map(|n| Described::parse(n))
}

pub fn set(vin: &str, name: &str) -> Result<(), String> {
    crate::guest::writes("a vehicle's name")?;
    if !name.trim().is_empty() {
        unsavable(vin)?;
    }
    let p = path().ok_or("no config folder")?;
    let mut all = load();
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        all.remove(&vin.trim().to_uppercase());
    } else {
        all.insert(vin.trim().to_uppercase(), name);
    }
    let vin_key = vin.trim().to_uppercase();
    let old_name = load().get(&vin_key).cloned();
    let body = toml::to_string(&all).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
    let tmp = p.with_extension("tmp");
    std::fs::write(&tmp, format!("# Icarus's names for the vehicles it has met (VIN = \"year make model engine\"); on this computer only.\n{body}"))
        .and_then(|_| std::fs::rename(&tmp, &p))
        .map_err(|e| format!("{}: {e}", p.display()))?;
    // the vehicle's folder follows its name
    let lib = library();
    let from = folder_in(&lib, &vin_key, old_name.as_deref());
    let new_name = all.get(&vin_key).cloned();
    let to = folder_in(&lib, &vin_key, new_name.as_deref());
    if from != to && from.exists() && !to.exists() {
        std::fs::rename(&from, &to).map_err(|e| format!("{}: {e}", from.display()))?;
    }
    if from.exists() || to.exists() {
        ensure_in(&lib, &vin_key, new_name.as_deref()).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// A vehicle's tires against stock, for correcting its speed reading (`icarus garage tires`, the Tools page), kept by VIN
/// in `~/.config/icarus/tires.toml` on this computer only.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TireSetting {
    pub stock: String,
    pub installed: String,
    /// The vehicle measures speed at the transmission output (a regear counts), not at the wheels.
    #[serde(default)]
    pub at_transmission: bool,
    #[serde(default)]
    pub stock_ratio: Option<f64>,
    #[serde(default)]
    pub installed_ratio: Option<f64>,
    /// The real speed over the vehicle's own reading, as measured on the road (GPS, or a measured mile): used in place of
    /// the figure worked out from the sizes, which are nominal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured: Option<f64>,
}

/// How far a measured speed factor may be from the one the sizes give: more is another tire, or a slip of the hand.
const MEASURED_WITHIN: f64 = 0.05;

impl TireSetting {
    /// What the vehicle's speed reading is multiplied by for the real speed.
    pub fn factor(&self) -> Result<f64, String> {
        let (a, b) = (
            icarus_core::tires::Tire::parse(&self.stock)?,
            icarus_core::tires::Tire::parse(&self.installed)?,
        );
        let sizes = icarus_core::tires::speed_factor(
            a,
            b,
            self.at_transmission,
            self.stock_ratio,
            self.installed_ratio,
        );
        match self.measured {
            None => Ok(sizes),
            Some(m) if (m / sizes - 1.0).abs() <= MEASURED_WITHIN => Ok(m),
            Some(m) => Err(format!(
                "the measured speed factor {m} is more than 5 % from the {sizes:.3} these sizes give"
            )),
        }
    }

    /// The same tires and ratios, measured alike.
    fn same_fit(&self, o: &TireSetting) -> bool {
        let fit = |t: &TireSetting| TireSetting {
            measured: None,
            ..t.clone()
        };
        fit(self) == fit(o)
    }
}

pub fn tires_path() -> Option<PathBuf> {
    crate::vehicles::user_dir().and_then(|d| d.parent().map(|p| p.join("tires.toml")))
}

fn tires_in(file: &Path) -> BTreeMap<String, TireSetting> {
    std::fs::read_to_string(file)
        .ok()
        .and_then(|t| toml::from_str(&t).ok())
        .unwrap_or_default()
}

/// The tire setting of the vehicle with this VIN, if one was saved.
pub fn tires(vin: &str) -> Option<TireSetting> {
    tires_path().and_then(|p| tires_in(&p).remove(&vin.trim().to_uppercase()))
}

/// The tire setting of the vehicle with this VIN in `file`, if one was saved there.
pub fn tires_in_file(file: &Path, vin: &str) -> Option<TireSetting> {
    tires_in(file).remove(&vin.trim().to_uppercase())
}

/// Saves (Some) or forgets (None) a vehicle's tire setting in `file`; the sizes must parse.
pub fn set_tires_in(file: &Path, vin: &str, t: Option<TireSetting>) -> Result<(), String> {
    crate::guest::writes("a vehicle's tires")?;
    if t.is_some() {
        unsavable(vin)?;
    }
    let mut all = tires_in(file);
    match t {
        Some(mut t) => {
            let vin = vin.trim().to_uppercase();
            // saved again for the same fit (the window's form has no field for it), a measured factor stays
            if t.measured.is_none() {
                t.measured = all
                    .get(&vin)
                    .filter(|o| o.same_fit(&t))
                    .and_then(|o| o.measured);
            }
            t.factor()?;
            all.insert(vin, t);
        }
        None => {
            all.remove(&vin.trim().to_uppercase());
        }
    }
    let body = toml::to_string(&all).map_err(|e| e.to_string())?;
    if let Some(d) = file.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let tmp = file.with_extension("tmp");
    std::fs::write(
        &tmp,
        format!("# Icarus: each vehicle's tires against stock, by VIN, for its corrected speed. On this computer only.\n{body}"),
    )
    .and_then(|_| std::fs::rename(&tmp, file))
    .map_err(|e| format!("{}: {e}", file.display()))
}

pub fn set_tires(vin: &str, t: Option<TireSetting>) -> Result<(), String> {
    set_tires_in(&tires_path().ok_or("no config folder")?, vin, t)
}

/// `~/.config/icarus/cards.toml`: the live values shown for each vehicle as standard value numbers, in my order (ICA-279).
fn cards_path() -> Option<PathBuf> {
    crate::vehicles::user_dir().and_then(|d| d.parent().map(|p| p.join("cards.toml")))
}

fn cards_in(file: &Path) -> Result<BTreeMap<String, Vec<u8>>, String> {
    match std::fs::read_to_string(file) {
        Ok(t) => toml::from_str(&t).map_err(|e| format!("{}: {e}", file.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(format!("{}: {e}", file.display())),
    }
}

/// The live values picked for the vehicle with this VIN, in their order; None when none were ever picked for it.
pub fn cards(vin: &str) -> Option<Vec<u8>> {
    cards_in(&cards_path()?)
        .ok()?
        .remove(&vin.trim().to_uppercase())
}

/// Keeps the live values picked for a vehicle, in their order.
pub fn set_cards(vin: &str, pids: &[u8]) -> Result<(), String> {
    set_cards_in(&cards_path().ok_or("no config folder")?, vin, pids)
}

pub fn set_cards_in(file: &Path, vin: &str, pids: &[u8]) -> Result<(), String> {
    crate::guest::writes("a vehicle's live values")?;
    unsavable(vin)?;
    // a file that does not read is left as it is, not written over
    let mut all = cards_in(file)?;
    all.insert(vin.trim().to_uppercase(), pids.to_vec());
    let body = toml::to_string(&all).map_err(|e| e.to_string())?;
    if let Some(d) = file.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let tmp = file.with_extension("tmp");
    std::fs::write(
        &tmp,
        format!("# Icarus: the live values shown for each vehicle, by VIN, in their order (standard value numbers).\n{body}"),
    )
    .and_then(|_| std::fs::rename(&tmp, file))
    .map_err(|e| format!("{}: {e}", file.display()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_live_values_of_a_vehicle_keep_their_order() {
        use super::*;
        let dir = crate::TestDir::new("cards");
        let f = dir.join("cards.toml");
        let (a, b) = ("1M8GDM9AXKP042788", "1M8GDM9AXKP042789");
        set_cards_in(&f, a, &[0x44, 0x0C, 0x05]).unwrap();
        set_cards_in(&f, b, &[]).unwrap();
        let all = cards_in(&f).unwrap();
        assert_eq!(all[a], [0x44, 0x0C, 0x05]);
        assert!(all[b].is_empty(), "none picked is an answer too");
        assert!(set_cards_in(&f, "", &[1]).is_err());
        std::fs::write(&f, "not a list").unwrap();
        assert!(set_cards_in(&f, a, &[1]).is_err());
        assert_eq!(
            std::fs::read_to_string(&f).unwrap(),
            "not a list",
            "left as it was"
        );
    }

    #[test]
    fn a_vehicle_is_listed_with_its_own_name_and_its_details_are_kept() {
        use super::*;
        let d = Described::parse("2017 Toyota Tacoma 3.5L V6");
        assert_eq!(
            (d.engine_size().as_str(), d.engine().as_str()),
            ("3.5L", "V6")
        );
        assert_eq!(
            Described::from_parts(d.year, &d.make, &d.model, "3.5L", "V6").name(),
            "2017 Toyota Tacoma 3.5L V6"
        );
        assert_eq!(
            Described::parse("2015 Ford F-150 2.7l EcoBoost").engine_size(),
            "2.7l"
        );
        assert_eq!(Described::parse("2010 Honda Civic").engine(), "");
        let mine = Details {
            nickname: "Old Blue".into(),
            ..Details::default()
        };
        assert_eq!(
            label("VIN1", Some(&d), &mine),
            "2017 Toyota Tacoma V6 - Old Blue"
        );
        assert_eq!(
            label("VIN1", Some(&d), &Details::default()),
            "2017 Toyota Tacoma V6"
        );
        assert_eq!(
            label(
                "VIN1",
                Some(&Described::parse("2017 Toyota Tacoma 3.5L")),
                &mine
            ),
            "2017 Toyota Tacoma 3.5L - Old Blue"
        );
        assert_eq!(label("VIN1", None, &mine), "Old Blue");
        assert_eq!(label("VIN1", None, &Details::default()), "VIN1");

        let dir = crate::TestDir::new("details");
        let f = dir.join("details.toml");
        assert_eq!(
            details_in(&f, "1m8gdm9axkp042788"),
            Details::default(),
            "nothing saved yet"
        );
        let all = Details {
            nickname: "  Old Blue ".into(),
            sub_model: "TRD  Off-Road".into(),
            drivetrain: "4WD".into(),
            transmission: "6-speed automatic".into(),
            miles: Some(84_200),
        };
        set_details_in(&f, "1m8gdm9axkp042788", &all).unwrap();
        let back = details_in(&f, "1M8GDM9AXKP042788");
        assert_eq!(
            (back.nickname.as_str(), back.sub_model.as_str(), back.miles),
            ("Old Blue", "TRD Off-Road", Some(84_200))
        );
        // another vehicle beside it, then this one emptied: forgotten, the other kept
        set_details_in(
            &f,
            "1M8GDM9AXKP042789",
            &Details {
                nickname: "Grandma's".into(),
                ..Details::default()
            },
        )
        .unwrap();
        set_details_in(&f, "1M8GDM9AXKP042788", &Details::default()).unwrap();
        assert_eq!(details_in(&f, "1M8GDM9AXKP042788"), Details::default());
        assert_eq!(details_in(&f, "1M8GDM9AXKP042789").nickname, "Grandma's");
        assert!(!std::fs::read_to_string(&f)
            .unwrap()
            .contains("1M8GDM9AXKP042788"));
    }

    #[test]
    fn tire_settings_by_vin() {
        let dir = crate::TestDir::new("tires");
        let f = dir.join("tires.toml");
        let t = TireSetting {
            stock: "P265/65R17".into(),
            installed: "LT285/70R17".into(),
            at_transmission: false,
            stock_ratio: Some(3.91),
            installed_ratio: Some(4.88),
            measured: None,
        };
        set_tires_in(&f, "1abcdefgh12345678", Some(t.clone())).unwrap();
        assert_eq!(tires_in(&f)["1ABCDEFGH12345678"], t);
        assert!(
            (t.factor().unwrap() - 1.0703).abs() < 0.001,
            "{}",
            t.factor().unwrap()
        );
        // measured on the road: used in place of the sizes' figure, kept when the same fit is saved again, gone with it
        let gps = TireSetting {
            measured: Some(1.073),
            ..t.clone()
        };
        let save = |s: &TireSetting| set_tires_in(&f, "1ABCDEFGH12345678", Some(s.clone()));
        save(&gps).unwrap();
        save(&t).unwrap();
        assert_eq!(tires_in(&f)["1ABCDEFGH12345678"].factor(), Ok(1.073));
        assert!(save(&TireSetting {
            measured: Some(1.3),
            ..t.clone()
        })
        .is_err());
        save(&TireSetting {
            installed: "LT275/70R17".into(),
            ..t.clone()
        })
        .unwrap();
        assert_eq!(tires_in(&f)["1ABCDEFGH12345678"].measured, None);
        let bad = TireSetting {
            installed: "huge".into(),
            ..t
        };
        assert!(
            set_tires_in(&f, "1ABCDEFGH12345678", Some(bad)).is_err(),
            "a size that does not parse is refused"
        );
        set_tires_in(&f, "1ABCDEFGH12345678", None).unwrap();
        assert!(tires_in(&f).is_empty());
    }

    use super::*;

    #[test]
    fn names() {
        let d = Described::parse(" 2017  Toyota Tacoma 3.5L V6 ");
        assert_eq!(
            (d.year, d.make.as_str(), d.model.as_str(), d.rest.as_str()),
            (Some(2017), "Toyota", "Tacoma", "3.5L V6")
        );
        assert_eq!(d.name(), "2017 Toyota Tacoma 3.5L V6");
        let n = Described::parse("Subaru WRX STI");
        assert_eq!(
            (n.year, n.model.as_str(), n.rest.as_str()),
            (None, "WRX", "STI")
        );
        assert_eq!(Described::parse("").name(), "");
    }

    #[test]
    fn vehicle_folders() {
        use std::os::unix::fs::PermissionsExt;
        let lib = crate::TestDir::new("garage");
        let a = ensure_in(
            &lib,
            "3TMCZ5AN0HM000000",
            Some("2017 Toyota Tacoma 3.5L V6"),
        )
        .unwrap();
        assert!(
            a.ends_with("2017 Toyota Tacoma 3.5L V6")
                && a.join("OEM tunes").is_dir()
                && a.join("Reports").is_dir()
        );
        // a second vehicle with the same name gets the end of its VIN
        let b = ensure_in(
            &lib,
            "3TMCZ5AN0HM999999",
            Some("2017 Toyota Tacoma 3.5L V6"),
        )
        .unwrap();
        assert!(
            b.ends_with("2017 Toyota Tacoma 3.5L V6 (999999)"),
            "{}",
            b.display()
        );
        assert_eq!(
            ensure_in(
                &lib,
                "3TMCZ5AN0HM000000",
                Some("2017 Toyota Tacoma 3.5L V6")
            )
            .unwrap(),
            a,
            "the same folder again"
        );
        let unnamed = ensure_in(&lib, "JF1VA2E60K9800000", None).unwrap();
        assert!(unnamed.ends_with("JF1VA2E60K9800000"));
        // a recording's vehicle line: the folder's name, never a bare VIN
        let label = |vin: &str, name: Option<&str>| folder_label_in(&lib, vin, name);
        assert_eq!(
            label("3TMCZ5AN0HM999999", Some("2017 Toyota Tacoma 3.5L V6")).as_deref(),
            Some("2017 Toyota Tacoma 3.5L V6 (999999)")
        );
        assert_eq!(label("JF1VA2E60K9800000", None), None);
        assert_eq!(label(crate::sim::VIN, Some("Sim")), None);
        assert_eq!(folder_name("a/b\\c."), "a-b-c");
        let v = vehicles_in(&lib);
        assert_eq!(v.len(), 3);
        // a stock image goes in read-only and is never replaced
        let src = lib.join("stock.bin");
        std::fs::write(&src, [1u8, 2, 3]).unwrap();
        let o1 = import(&a, &src, true).unwrap();
        let o2 = import(&a, &src, true).unwrap();
        assert!(o1.ends_with("OEM tunes/stock.bin") && o2.ends_with("OEM tunes/stock (2).bin"));
        assert_eq!(
            std::fs::metadata(&o1).unwrap().permissions().mode() & 0o777,
            0o444
        );
        let c = import(&a, &src, false).unwrap();
        assert!(c.ends_with("Custom tunes/stock.bin"));
        assert_eq!(files(&a, "OEM tunes").len(), 2);
        for f in [&o1, &o2] {
            let mut p = std::fs::metadata(f).unwrap().permissions();
            p.set_mode(0o644);
            std::fs::set_permissions(f, p).unwrap();
        }
    }

    /// A VIN that names no vehicle gets no folder and no entry (ICA-127 review): a blank one (a bench ECU's zeros
    /// or F's, a replay's asterisks), one too short, and whatever a module might send in a VIN's place, a path
    /// included. The folder such a "VIN" would be given is inside the library whatever it holds; what needs a Logs
    /// folder goes to Icarus's state folder; and an entry there before can still be taken out.
    #[test]
    fn a_vin_that_names_no_vehicle_gets_no_folder_and_no_entry() {
        let home = crate::TestDir::new("garage-novin");
        let lib = home.join("Vehicles");
        std::fs::create_dir_all(&lib).unwrap();
        assert!(storable("1M8GDM9AXKP042788") && storable(" 1m8gdm9axkp042788 "));
        assert!(storable(crate::sim::VIN) && no_vehicle(crate::sim::VIN));
        let hostile = [
            "00000000000000000",
            "FFFFFFFFFFFFFFFFF",
            "*****************",
            "../../../../etc/x",
            "..",
            ".",
            "",
            "/absolute/path/xx",
            "1M8GDM9AXKP04278",
            "1M8GDM9AXKP0427888",
            "1M8GDM9AXKP04278/",
            "1M8GDM9A.KP042788",
            "1M8GDM9AXKP04278\u{e9}",
            "1M8GDM9A KP042788",
        ];
        for vin in hostile {
            assert!(!storable(vin) && no_vehicle(vin), "{vin:?}");
            assert!(ensure_in(&lib, vin, None).is_err(), "{vin:?}");
            assert!(ensure_in(&lib, vin, Some("A name")).is_err(), "{vin:?}");
            assert!(ensure(vin).is_err(), "{vin:?}");
            // where it would be: one folder deep in the library, never above or beside it
            for name in [None, Some("../x"), Some("..")] {
                let at = folder_in(&lib, vin, name);
                assert_eq!(
                    at.parent(),
                    Some(lib.as_path()),
                    "{vin:?} {name:?}: {}",
                    at.display()
                );
                assert!(
                    at.components()
                        .all(|c| !matches!(c, std::path::Component::ParentDir)),
                    "{}",
                    at.display()
                );
            }
            let logs = logs_dir(Some(vin)).unwrap();
            assert!(logs.starts_with(crate::test_home()), "{}", logs.display());
            assert!(
                logs.ends_with("icarus/sim") || logs.ends_with("icarus/replay"),
                "{vin:?}: {}",
                logs.display()
            );
            let details = home.join("details.toml");
            let named = Details {
                nickname: "Old Blue".into(),
                ..Default::default()
            };
            assert!(set_details_in(&details, vin, &named).is_err(), "{vin:?}");
            assert!(set_details_in(&details, vin, &Details::default()).is_ok());
            let tires = home.join("tires.toml");
            let t = TireSetting {
                stock: "265/70R17".into(),
                installed: "285/70R17".into(),
                at_transmission: false,
                stock_ratio: None,
                installed_ratio: None,
                measured: None,
            };
            assert!(set_tires_in(&tires, vin, Some(t)).is_err(), "{vin:?}");
            assert!(set_tires_in(&tires, vin, None).is_ok());
            assert!(set(vin, "2017 Made-up Truck").is_err(), "{vin:?}");
            let list = home.join("read-only.toml");
            assert!(crate::lock::set_in(&list, vin, true).is_err(), "{vin:?}");
            assert!(crate::lock::set_in(&list, vin, false).is_ok());
            // and the stores by VIN keep nothing, without an error to show at every connect
            let outcome = crate::record::Outcome {
                tx: 0x7E0,
                ext: None,
                request: vec![0x22, 0x12, 0x34],
                got: crate::record::Got::Data(5),
                sum: None,
            };
            assert_eq!(crate::record::merge(vin, &[outcome], "x", "CAN"), Ok(()));
            assert!(crate::record::path(vin).is_err());
            assert_eq!(
                crate::history::record(Some(vin), &[("stored".into(), vec![])]),
                Ok(())
            );
            assert_eq!(crate::moddata::state_path(Some(vin)), Ok(None));
            assert_eq!(crate::fuel::line_for(Some(vin)), None);
        }
        assert_eq!(
            std::fs::read_dir(&lib).unwrap().count(),
            0,
            "no folder was made"
        );
        assert!(!library().join("00000000000000000").exists());
        assert!(!library().join("FFFFFFFFFFFFFFFFF").exists());
        // a real one still gets its folder
        let dir = ensure_in(&lib, "1M8GDM9AXKP042788", None).unwrap();
        assert_eq!(dir, lib.join("1M8GDM9AXKP042788"));
    }
}
