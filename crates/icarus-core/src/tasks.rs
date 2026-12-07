//! Tasks (ICA-144): the easy path for common jobs, a Tasks home at the Tuning level. Nothing here sends a write or
//! flashes anything; a task that needs one stays grayed, each missing condition in words.
//!
//! - **Definition-free tasks** work today and need no definition: Check my speedometer, Fuel trims by airflow, Before and
//!   after an outside tool's flash (ICA-117), Read my ECU's identity.
//! - **Definition-driven wizards** (Change my rev limiter, Change my speed limiter, Speedometer for tires and gears, Fix
//!   fuel trims from a drive, Compare two tunes, Go back to stock) are *task kinds held in code*. A per-family recipe
//!   (`Recipe`, TOML) only sets their parameters, and is offered only when the definition's and the recipe's own SHA-256,
//!   both of which I verified (`guard::verify`), match, and the ECU's calibration ID is one the recipe names (`Recipe::check`).
//!   With no such recipe no definition task is offered at all.
//! - **Grayed**: Back up my ECU and Write my tune, with what is missing said.
//! - **The emissions rule** (README's, whichever way ICA-135 goes; the owner chose (b)): no task kind, recipe or preset
//!   deletes or disables emissions equipment or monitoring. A task or recipe that touches bytes `emissions` classifies
//!   as emissions equipment, a diagnostic switch or a monitor enable is refused by code (`refuse`), never by Norn: the
//!   whole recipe at load, and each task at run. This module owns that refusal and its test.
//! - **Caps**: the rev limit at most the factory redline (above it Expert only, `cap_rev_limit`); the speed limiter
//!   below the tires' speed rating less a margin (`cap_speed_limit`); the speedometer factor within `SPEEDO_BAND` of
//!   tires.rs's correction (`cap_speedometer`), the stored odometer never touched; the fuel-trim fill (`fill_trims`):
//!   closed-loop cells with enough hits only, at most `TRIM_STEP` percent a pass, never leaning a cell with open-loop,
//!   knock-correction or high-load data, and wide-open throttle only with commanded and actual lambda (ICA-114).
//! - The write method is picked from the ECU's identity (the recipe), never from an OK/Cancel question.
//!
//! A recipe file (`<definition file name>.taskrecipe.toml`, kept beside the definition like ICA-139's files):
//!
//! ```toml
//! format_version = 1
//! kind = "task-recipe"
//! definition_sha256 = "..."        # the definition it is for, 64 lowercase hex digits
//! ecu_ids = ["CALIBRATION-ID"]     # the calibration IDs (09 04) of the ECUs it is for
//! [[task]]
//! kind = "rev-limiter"             # rev-limiter, speed-limiter, speedometer, fuel-trims, compare-tunes, go-back-to-stock
//! table = "Rev limit"              # the definition's element it sets, by title
//! min = 1000.0                     # the band the wizard stays within (the element's units)
//! max = 6500.0
//! redline = 6000.0                 # rev-limiter only: the factory redline
//! ```

use crate::def::{Definition, Element, Kind as ElKind};
use crate::emissions;
use crate::rom::Rom;
use std::ops::Range;

/// The speedometer factor may differ from tires.rs's correction by this much (a fraction: about 2%, a suggested
/// figure).
pub const SPEEDO_BAND: f64 = 0.02;
/// The speed limiter stays this far below the tires' speed rating (mph): my figure, a suggestion.
pub const SPEED_MARGIN_MPH: f64 = 5.0;
/// A fuel-trim pass changes a cell by at most this many percent.
pub const TRIM_STEP: f64 = 5.0;
/// A fuel-trim cell needs at least this many closed-loop hits.
pub const TRIM_MIN_HITS: u32 = 30;

/// Every task kind Icarus holds in code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskKind {
    CheckSpeedometer,
    FuelTrimsByAirflow,
    BeforeAfterFlash,
    ReadIdentity,
    ChangeRevLimiter,
    ChangeSpeedLimiter,
    SpeedometerForTires,
    FixFuelTrims,
    CompareTunes,
    GoBackToStock,
    BackUpEcu,
    WriteTune,
}

impl TaskKind {
    pub const ALL: [TaskKind; 12] = [
        TaskKind::CheckSpeedometer,
        TaskKind::FuelTrimsByAirflow,
        TaskKind::BeforeAfterFlash,
        TaskKind::ReadIdentity,
        TaskKind::ChangeRevLimiter,
        TaskKind::ChangeSpeedLimiter,
        TaskKind::SpeedometerForTires,
        TaskKind::FixFuelTrims,
        TaskKind::CompareTunes,
        TaskKind::GoBackToStock,
        TaskKind::BackUpEcu,
        TaskKind::WriteTune,
    ];

    pub fn title(self) -> &'static str {
        match self {
            TaskKind::CheckSpeedometer => "Check my speedometer",
            TaskKind::FuelTrimsByAirflow => "Fuel trims by airflow",
            TaskKind::BeforeAfterFlash => "Before and after an outside tool's flash",
            TaskKind::ReadIdentity => "Read my ECU's identity",
            TaskKind::ChangeRevLimiter => "Change my rev limiter",
            TaskKind::ChangeSpeedLimiter => "Change my speed limiter",
            TaskKind::SpeedometerForTires => "Speedometer for tires and gears",
            TaskKind::FixFuelTrims => "Fix fuel trims from a drive",
            TaskKind::CompareTunes => "Compare two tunes",
            TaskKind::GoBackToStock => "Go back to stock",
            TaskKind::BackUpEcu => "Back up my ECU",
            TaskKind::WriteTune => "Write my tune",
        }
    }

    /// What it does, in a line.
    pub fn about(self) -> &'static str {
        match self {
            TaskKind::CheckSpeedometer => "Your speedometer against true speed, from your tires and gears.",
            TaskKind::FuelTrimsByAirflow => "Your fuel trims laid out by airflow, from your recorded drives.",
            TaskKind::BeforeAfterFlash => {
                "Reads the battery and the calibration before a flash made with another tool, and compares after. It permits nothing."
            }
            TaskKind::ReadIdentity => "The ECU's calibration ID and CVN, and the VIN.",
            TaskKind::ChangeRevLimiter => "Raise or lower the rev limit, up to the factory redline.",
            TaskKind::ChangeSpeedLimiter => "Move the speed limiter, below your tires' speed rating.",
            TaskKind::SpeedometerForTires => "Set the speedometer for your tires and gears.",
            TaskKind::FixFuelTrims => "Nudge the fuel table toward what a drive's trims show, a little at a time.",
            TaskKind::CompareTunes => "Two saved tunes side by side.",
            TaskKind::GoBackToStock => "Your tune put back to the stock image.",
            TaskKind::BackUpEcu => "A verified whole read of the ECU, kept before anything else.",
            TaskKind::WriteTune => "Put a saved tune into the ECU.",
        }
    }

    /// The word a recipe's `kind` uses for a definition task; None for the others.
    pub fn recipe_word(self) -> Option<&'static str> {
        Some(match self {
            TaskKind::ChangeRevLimiter => "rev-limiter",
            TaskKind::ChangeSpeedLimiter => "speed-limiter",
            TaskKind::SpeedometerForTires => "speedometer",
            TaskKind::FixFuelTrims => "fuel-trims",
            TaskKind::CompareTunes => "compare-tunes",
            TaskKind::GoBackToStock => "go-back-to-stock",
            _ => return None,
        })
    }

    fn from_recipe_word(w: &str) -> Option<TaskKind> {
        TaskKind::ALL
            .into_iter()
            .find(|k| k.recipe_word() == Some(w))
    }

    /// Whether the task needs a definition and a recipe.
    pub fn needs_definition(self) -> bool {
        self.recipe_word().is_some()
    }

    /// Whether the task is for the setting a table of the definition (so it names one in its recipe entry).
    fn sets_table(self) -> bool {
        !matches!(self, TaskKind::CompareTunes | TaskKind::GoBackToStock)
    }
}

/// Whether a task can be run now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Ready,
    /// Grayed: each condition still missing, in words.
    Grayed(Vec<String>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub kind: TaskKind,
    pub state: State,
}

/// What the Tasks home lists: the definition-free tasks, the definition tasks the verified recipe offers (none without
/// one), and the grayed tasks with what is missing.
pub fn offered(recipe: Option<&Recipe>) -> Vec<Entry> {
    let mut out = Vec::new();
    for kind in TaskKind::ALL {
        let state = match kind {
            TaskKind::BackUpEcu => State::Grayed(vec![
                "a whole-ECU read twice with equal SHA-256 is not built yet (ICA-156)".into(),
                "the flash gates (ICA-155) are not all met: Icarus does not read or write whole ECUs from here".into(),
            ]),
            TaskKind::WriteTune => State::Grayed(vec![
                "no verified backup of this ECU is kept (Back up my ECU comes first)".into(),
                "the write conditions are not met (DESIGN: Writing a module, the flash gates), and no write is built here"
                    .into(),
            ]),
            k if k.needs_definition() => match recipe {
                Some(r) if r.offers(k) => State::Ready,
                _ => continue,
            },
            _ => State::Ready,
        };
        out.push(Entry { kind, state });
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------------
// The recipe.

/// One task's parameters in a recipe.
#[derive(Clone, Debug, PartialEq)]
pub struct Params {
    pub kind: TaskKind,
    /// The definition's element it sets, by title (empty for the kinds that set none).
    pub table: String,
    pub min: Option<f64>,
    pub max: Option<f64>,
    /// The factory redline (rev-limiter).
    pub redline: Option<f64>,
}

/// A recipe that was read, matches its definition and this ECU, was verified by SHA-256 and passed the refusal.
#[derive(Clone, Debug, PartialEq)]
pub struct Recipe {
    pub definition_sha256: String,
    pub recipe_sha256: String,
    pub ecu_ids: Vec<String>,
    pub tasks: Vec<Params>,
}

const KEYS: [&str; 5] = [
    "format_version",
    "kind",
    "definition_sha256",
    "ecu_ids",
    "task",
];

impl Recipe {
    /// The recipe in `text` for the definition in `def_bytes` (parsed as `def`), on the ECU with calibration IDs
    /// `ecu_ids`. Refused, with the reason, when: it does not read; its definition's SHA-256 is not the definition's;
    /// either SHA-256 (the definition's, the recipe's own) is not one I verified (`verified`); none of its `ecu_ids` is
    /// the ECU's; a task is of no kind held in code, or sets an element that is missing, or one the emissions rule
    /// refuses (the whole recipe is refused then).
    pub fn check(
        text: &[u8],
        def_bytes: &[u8],
        def: &Definition,
        ecu_ids: &[String],
        verified: &dyn Fn(&str) -> bool,
        held: &[Range<usize>],
    ) -> Result<Recipe, String> {
        let def_sha = crate::moddata::sha256_hex(def_bytes);
        let recipe_sha = crate::moddata::sha256_hex(text);
        let t: toml::Table = std::str::from_utf8(text)
            .map_err(|_| "the recipe is not text".to_string())?
            .parse()
            .map_err(|e| format!("the recipe is not TOML: {e}"))?;
        if let Some(k) = t.keys().find(|k| !KEYS.contains(&k.as_str())) {
            return Err(format!("the recipe has a key Icarus does not know: {k:?}"));
        }
        if t.get("format_version").and_then(|v| v.as_integer()) != Some(1) {
            return Err("the recipe's format_version is not 1".into());
        }
        if t.get("kind").and_then(|v| v.as_str()) != Some("task-recipe") {
            return Err("the file is not a task-recipe".into());
        }
        let for_sha = t
            .get("definition_sha256")
            .and_then(|v| v.as_str())
            .ok_or("the recipe names no definition_sha256")?;
        if for_sha != def_sha {
            return Err("the recipe is for another definition (its SHA-256 differs)".into());
        }
        if !verified(&def_sha) {
            return Err("the definition's SHA-256 is not one I verified".into());
        }
        if !verified(&recipe_sha) {
            return Err("the recipe's own SHA-256 is not one I verified".into());
        }
        let ids: Vec<String> = t
            .get("ecu_ids")
            .and_then(|v| v.as_array())
            .ok_or("the recipe names no ecu_ids")?
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
        if !ids.iter().any(|i| ecu_ids.contains(i)) {
            return Err(
                "the recipe is not for this ECU: none of its calibration IDs is the ECU's".into(),
            );
        }
        let mut tasks = Vec::new();
        for item in t
            .get("task")
            .and_then(|v| v.as_array())
            .ok_or("the recipe has no [[task]]")?
        {
            let item = item.as_table().ok_or("a task is not a table")?;
            for k in item.keys() {
                if !["kind", "table", "min", "max", "redline"].contains(&k.as_str()) {
                    return Err(format!("a task has a key Icarus does not know: {k:?}"));
                }
            }
            let word = item
                .get("kind")
                .and_then(|v| v.as_str())
                .ok_or("a task has no kind")?;
            let kind = TaskKind::from_recipe_word(word).ok_or(format!(
                "{word:?} is no task kind held in code: a recipe only sets parameters"
            ))?;
            let table = item
                .get("table")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let num = |k: &str| {
                item.get(k)
                    .and_then(|v| v.as_float().or(v.as_integer().map(|i| i as f64)))
            };
            let p = Params {
                kind,
                table,
                min: num("min"),
                max: num("max"),
                redline: num("redline"),
            };
            if kind.sets_table() {
                if p.table.is_empty() {
                    return Err(format!("the {word} task names no table"));
                }
                let e = def
                    .element(&p.table)
                    .map_err(|e| format!("the {word} task: {e}"))?;
                refuse(def, e, held).map_err(|why| format!("the recipe is refused: {why}"))?;
            } else if !p.table.is_empty() {
                return Err(format!("the {word} task sets no table"));
            }
            if kind == TaskKind::ChangeRevLimiter && p.redline.is_none() {
                return Err("the rev-limiter task names no factory redline".into());
            }
            for (name, v) in [("min", p.min), ("max", p.max), ("redline", p.redline)] {
                if matches!(v, Some(x) if !x.is_finite() || x <= 0.0) {
                    return Err(format!("the {word} task's {name} is not a number above 0"));
                }
            }
            if matches!((p.min, p.max), (Some(a), Some(b)) if a > b) {
                return Err(format!("the {word} task's band is upside down"));
            }
            tasks.push(p);
        }
        Ok(Recipe {
            definition_sha256: def_sha,
            recipe_sha256: recipe_sha,
            ecu_ids: ids,
            tasks,
        })
    }

    pub fn params(&self, kind: TaskKind) -> Option<&Params> {
        self.tasks.iter().find(|p| p.kind == kind)
    }

    pub fn offers(&self, kind: TaskKind) -> bool {
        self.params(kind).is_some()
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// The emissions refusal.

/// Words (lowercase prefixes) that mark a table as a diagnostic switch, a monitor enable or the stored odometer, on top
/// of `emissions::WORDS`: a Task or recipe never touches these.
const DENIED: [&str; 8] = [
    "diag",
    "obd",
    "inhibit",
    "monitor",
    "readiness",
    "odometer",
    "mileage",
    "emission",
];

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(|w| w.to_lowercase())
        .collect()
}

fn denied_text(text: &str) -> Option<&'static str> {
    if emissions::text_is_emissions(text) {
        return Some("emissions equipment or monitoring");
    }
    let w = words(text);
    for d in DENIED {
        if w.iter().any(|x| x.starts_with(d)) {
            return Some(if d == "odometer" || d == "mileage" {
                "the stored odometer"
            } else {
                "a diagnostic switch or a monitor enable"
            });
        }
    }
    None
}

/// Refuses an element a task or recipe may never touch: one whose title, description or categories name emissions
/// equipment, a diagnostic switch, a monitor enable or the odometer, or whose bytes lie in what `emissions` classifies
/// for this definition or holds for this image (`held`).
pub fn refuse(def: &Definition, e: &Element, held: &[Range<usize>]) -> Result<(), String> {
    let texts = std::iter::once(e.title.as_str())
        .chain(std::iter::once(e.description.as_str()))
        .chain(e.categories.iter().map(String::as_str));
    for t in texts {
        if let Some(what) = denied_text(t) {
            return Err(format!(
                "\"{}\" is {what}: no task, recipe or preset touches it",
                e.title
            ));
        }
    }
    let spans = def.element_spans(e);
    let mut classified = emissions::classify(def);
    classified.extend(held.iter().cloned());
    let classified = emissions::merge(classified);
    if !emissions::touched_in(&classified, &spans).is_empty() {
        return Err(format!(
            "\"{}\" reads bytes classified as emissions equipment or monitoring (shared with another table, or classified by its image): no task, recipe or preset touches it",
            e.title
        ));
    }
    if matches!(e.kind, ElKind::Flag(_))
        && words(&e.title)
            .iter()
            .any(|w| w == "enable" || w == "disable")
    {
        return Err(format!(
            "\"{}\" is a switch that enables or disables something: tasks do not flip switches",
            e.title
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------------
// The caps.

/// The rev limit asked for: at most the factory redline; above it only at Expert.
pub fn cap_rev_limit(requested_rpm: f64, redline_rpm: f64, expert: bool) -> Result<f64, String> {
    if !requested_rpm.is_finite() || requested_rpm <= 0.0 {
        return Err("the rev limit is not a number above 0".into());
    }
    if !redline_rpm.is_finite() || redline_rpm <= 0.0 {
        return Err("the factory redline is not a number above 0".into());
    }
    if requested_rpm > redline_rpm && !expert {
        return Err(format!(
            "{requested_rpm:.0} rpm is above the factory redline ({redline_rpm:.0} rpm): that is Expert only"
        ));
    }
    Ok(requested_rpm)
}

/// The speed limiter asked for (mph): below the tires' speed rating less `SPEED_MARGIN_MPH`.
pub fn cap_speed_limit(requested_mph: f64, tire_rating_mph: f64) -> Result<f64, String> {
    if !requested_mph.is_finite() || requested_mph <= 0.0 {
        return Err("the speed limit is not a number above 0".into());
    }
    if !tire_rating_mph.is_finite() || tire_rating_mph <= 0.0 {
        return Err("the tires' speed rating is not a number above 0".into());
    }
    let top = tire_rating_mph - SPEED_MARGIN_MPH;
    if requested_mph >= top {
        return Err(format!(
            "{requested_mph:.0} mph is not below the tires' {tire_rating_mph:.0} mph rating with a {SPEED_MARGIN_MPH:.0} mph margin"
        ));
    }
    Ok(requested_mph)
}

/// The speedometer factor asked for: within `SPEEDO_BAND` of tires.rs's correction.
pub fn cap_speedometer(requested: f64, correction: f64) -> Result<f64, String> {
    if !requested.is_finite() || !correction.is_finite() || correction <= 0.0 {
        return Err("the speedometer factor is not a number".into());
    }
    if (requested / correction - 1.0).abs() > SPEEDO_BAND {
        return Err(format!(
            "a factor of {requested:.3} is more than {:.0}% from the {correction:.3} your tires and gears call for",
            SPEEDO_BAND * 100.0
        ));
    }
    Ok(requested)
}

/// One cell of a fuel table as a drive's data shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct TrimCell {
    pub row: usize,
    pub col: usize,
    /// The trim's average over the cell, percent (positive: the ECU is adding fuel, the cell is too lean).
    pub trim_percent: f64,
    pub closed_loop_hits: u32,
    pub open_loop_hits: u32,
    pub knock_correction_hits: u32,
    pub high_load_hits: u32,
    /// A wide-open-throttle cell.
    pub wide_open: bool,
    /// Commanded and actual lambda there (ICA-114).
    pub lambda: Option<(f64, f64)>,
}

/// A cell's fix: the percent to change the fuel by (positive: more fuel), or why it was left.
#[derive(Clone, Debug, PartialEq)]
pub struct TrimFix {
    pub row: usize,
    pub col: usize,
    pub percent: f64,
    pub skipped: Option<String>,
}

/// The fill for one pass: only closed-loop cells with `TRIM_MIN_HITS`; at most `TRIM_STEP` percent; a cell with open-loop,
/// knock-correction or high-load data is never leaned (never made less fuel); a wide-open-throttle cell needs commanded
/// and actual lambda, and is judged by them.
pub fn fill_trims(cells: &[TrimCell]) -> Vec<TrimFix> {
    cells
        .iter()
        .map(|c| {
            let left = |why: &str| TrimFix {
                row: c.row,
                col: c.col,
                percent: 0.0,
                skipped: Some(why.to_string()),
            };
            if !c.trim_percent.is_finite() {
                return left("the trim is not a number");
            }
            if c.closed_loop_hits < TRIM_MIN_HITS {
                return left("too few closed-loop hits");
            }
            let mut want = c.trim_percent;
            if c.wide_open {
                match c.lambda {
                    Some((commanded, actual)) if commanded > 0.0 && actual > 0.0 => {
                        // actual lambda above the commanded one is lean: add fuel by the ratio
                        want = (actual / commanded - 1.0) * 100.0;
                    }
                    _ => return left("wide-open throttle needs commanded and actual lambda"),
                }
            }
            let mut step = want.clamp(-TRIM_STEP, TRIM_STEP);
            if step < 0.0
                && (c.open_loop_hits > 0 || c.knock_correction_hits > 0 || c.high_load_hits > 0)
            {
                return left("open-loop, knock-correction or high-load data: never leaned");
            }
            if step.abs() < 0.05 {
                step = 0.0;
            }
            TrimFix {
                row: c.row,
                col: c.col,
                percent: step,
                skipped: None,
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------------------------------
// The wizards' edits.

/// What a wizard changed.
#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    pub title: String,
    pub was: f64,
    pub now: f64,
    pub ranges: Vec<Range<usize>>,
}

fn element_for<'a>(
    def: &'a Definition,
    recipe: &Recipe,
    kind: TaskKind,
    held: &[Range<usize>],
) -> Result<(&'a Element, Params), String> {
    let p = recipe
        .params(kind)
        .ok_or(format!("{} is not in the recipe", kind.title()))?
        .clone();
    let e = def.element(&p.table).map_err(|e| e.to_string())?;
    refuse(def, e, held)?;
    Ok((e, p))
}

fn set_one(
    def: &Definition,
    rom: &mut Rom,
    e: &Element,
    p: &Params,
    value: f64,
) -> Result<Edit, String> {
    if p.min.is_some_and(|m| value < m) || p.max.is_some_and(|m| value > m) {
        return Err(format!(
            "{value} is outside the recipe's band for \"{}\" ({} to {})",
            e.title,
            p.min.map_or("-".into(), |m| m.to_string()),
            p.max.map_or("-".into(), |m| m.to_string())
        ));
    }
    let ElKind::Constant(d) = &e.kind else {
        return Err(format!("\"{}\" is not a single value", e.title));
    };
    let was = def.values(rom, d).map_err(|e| e.to_string())?[0][0];
    let before = rom.bytes().to_vec();
    let now = def.set(rom, d, 0, 0, value).map_err(|e| e.to_string())?;
    let ranges = crate::rom::diff(&before, rom.bytes());
    Ok(Edit {
        title: e.title.clone(),
        was,
        now,
        ranges,
    })
}

/// Change my rev limiter: `rpm` within the recipe's band and the cap.
pub fn change_rev_limiter(
    def: &Definition,
    rom: &mut Rom,
    recipe: &Recipe,
    rpm: f64,
    expert: bool,
    held: &[Range<usize>],
) -> Result<Edit, String> {
    let (e, p) = element_for(def, recipe, TaskKind::ChangeRevLimiter, held)?;
    let redline = p
        .redline
        .ok_or("the rev-limiter task names no factory redline")?;
    cap_rev_limit(rpm, redline, expert)?;
    set_one(def, rom, e, &p, rpm)
}

/// Change my speed limiter: `mph` (the element's units are mph) below the tires' rating less the margin.
pub fn change_speed_limiter(
    def: &Definition,
    rom: &mut Rom,
    recipe: &Recipe,
    mph: f64,
    tire_rating_mph: f64,
    held: &[Range<usize>],
) -> Result<Edit, String> {
    let (e, p) = element_for(def, recipe, TaskKind::ChangeSpeedLimiter, held)?;
    cap_speed_limit(mph, tire_rating_mph)?;
    set_one(def, rom, e, &p, mph)
}

/// Speedometer for tires and gears: `factor` within the band of `correction` (tires.rs's).
pub fn set_speedometer(
    def: &Definition,
    rom: &mut Rom,
    recipe: &Recipe,
    factor: f64,
    correction: f64,
    held: &[Range<usize>],
) -> Result<Edit, String> {
    let (e, p) = element_for(def, recipe, TaskKind::SpeedometerForTires, held)?;
    cap_speedometer(factor, correction)?;
    set_one(def, rom, e, &p, factor)
}

/// Fix fuel trims from a drive: the cells of the recipe's fuel table changed by `fill_trims`' fixes, each within the
/// recipe's band. Returns what changed and which cells were left, with why.
pub fn apply_trims(
    def: &Definition,
    rom: &mut Rom,
    recipe: &Recipe,
    cells: &[TrimCell],
    held: &[Range<usize>],
) -> Result<(Vec<Edit>, Vec<TrimFix>), String> {
    let (e, p) = element_for(def, recipe, TaskKind::FixFuelTrims, held)?;
    let ElKind::Table(t) = &e.kind else {
        return Err(format!("\"{}\" is not a table", e.title));
    };
    let fixes = fill_trims(cells);
    let values = def.values(rom, &t.z).map_err(|e| e.to_string())?;
    let mut edits = Vec::new();
    let mut left = Vec::new();
    for f in fixes {
        if f.skipped.is_some() || f.percent == 0.0 {
            left.push(f);
            continue;
        }
        let was = *values
            .get(f.row)
            .and_then(|r| r.get(f.col))
            .ok_or(format!("cell ({}, {}) is outside the table", f.row, f.col))?;
        let to = was * (1.0 + f.percent / 100.0);
        if p.min.is_some_and(|m| to < m) || p.max.is_some_and(|m| to > m) {
            left.push(TrimFix {
                skipped: Some("it would leave the recipe's band".into()),
                percent: 0.0,
                ..f
            });
            continue;
        }
        let before = rom.bytes().to_vec();
        let now = def
            .set(rom, &t.z, f.row, f.col, to)
            .map_err(|e| e.to_string())?;
        edits.push(Edit {
            title: format!("{} row {} column {}", e.title, f.row + 1, f.col + 1),
            was,
            now,
            ranges: crate::rom::diff(&before, rom.bytes()),
        });
    }
    Ok((edits, left))
}

/// Saves the wizard's edits as a new version of `image` (never over a file), with the emissions-touching ranges kept in
/// it as the Maps page keeps them (none, for a task: it refused those).
pub fn save_version(
    rom: &Rom,
    def: &Definition,
    image: &std::path::Path,
    name: &str,
    note: &str,
) -> Result<std::path::PathBuf, String> {
    let (path, _) = crate::version::save_edits_with(rom, Some(def), image, name, note, &[], &[])?;
    Ok(path)
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;

    const DEF: &str = r#"<XDFFORMAT version="1.70">
  <XDFHEADER><deftitle>Fictional ECU</deftitle>
    <CATEGORY index="0x0" name="Other" /><CATEGORY index="0x1" name="EGR" />
    <DEFAULTS datasizeinbits="8" sigdigits="2" outputtype="1" signed="0" lsbfirst="0" float="0" /></XDFHEADER>
  <XDFCONSTANT uniqueid="0x1"><title>Rev limit</title>
    <EMBEDDEDDATA mmedaddress="0x00" mmedelementsizebits="16" /><units>rpm</units>
    <MATH equation="X"><VAR id="X" /></MATH></XDFCONSTANT>
  <XDFCONSTANT uniqueid="0x2"><title>Speed limiter</title>
    <EMBEDDEDDATA mmedaddress="0x04" mmedelementsizebits="8" /><units>mph</units>
    <MATH equation="X"><VAR id="X" /></MATH></XDFCONSTANT>
  <XDFCONSTANT uniqueid="0x3"><title>Speedometer factor</title>
    <EMBEDDEDDATA mmedaddress="0x06" mmedelementsizebits="16" />
    <MATH equation="X/1000"><VAR id="X" /></MATH></XDFCONSTANT>
  <XDFTABLE uniqueid="0x4"><title>Fuel</title>
    <XDFAXIS id="x" uniqueid="0x0"><indexcount>2</indexcount></XDFAXIS>
    <XDFAXIS id="y" uniqueid="0x0"><indexcount>2</indexcount></XDFAXIS>
    <XDFAXIS id="z"><EMBEDDEDDATA mmedaddress="0x10" mmedelementsizebits="8" mmedrowcount="2" mmedcolcount="2" />
      <MATH equation="X"><VAR id="X" /></MATH></XDFAXIS></XDFTABLE>
  <XDFTABLE uniqueid="0x5"><title>EGR duty</title>
    <XDFAXIS id="x" uniqueid="0x0"><indexcount>2</indexcount></XDFAXIS>
    <XDFAXIS id="y" uniqueid="0x0"><indexcount>1</indexcount></XDFAXIS>
    <XDFAXIS id="z"><EMBEDDEDDATA mmedaddress="0x20" mmedelementsizebits="8" mmedrowcount="1" mmedcolcount="2" />
      <MATH equation="X"><VAR id="X" /></MATH></XDFAXIS></XDFTABLE>
  <XDFCONSTANT uniqueid="0x6"><title>Total odometer</title>
    <EMBEDDEDDATA mmedaddress="0x30" mmedelementsizebits="16" /><MATH equation="X"><VAR id="X" /></MATH></XDFCONSTANT>
  <XDFFLAG uniqueid="0x7"><title>Misfire detection enable</title>
    <EMBEDDEDDATA mmedaddress="0x34" mmedelementsizebits="8" /><mask>0x01</mask></XDFFLAG>
  <XDFTABLE uniqueid="0x8"><title>Boost</title>
    <XDFAXIS id="x" uniqueid="0x0"><EMBEDDEDDATA mmedaddress="0x20" mmedelementsizebits="8" mmedcolcount="2" /><indexcount>2</indexcount></XDFAXIS>
    <XDFAXIS id="y" uniqueid="0x0"><indexcount>1</indexcount></XDFAXIS>
    <XDFAXIS id="z"><EMBEDDEDDATA mmedaddress="0x40" mmedelementsizebits="8" mmedrowcount="1" mmedcolcount="2" />
      <MATH equation="X"><VAR id="X" /></MATH></XDFAXIS></XDFTABLE>
</XDFFORMAT>"#;

    const ID: &str = "FICTIONAL-CAL-1";

    fn def() -> Definition {
        crate::def::parse_any(DEF.as_bytes()).unwrap().definition
    }

    fn recipe_text(extra: &str) -> String {
        format!(
            "format_version = 1\nkind = \"task-recipe\"\ndefinition_sha256 = \"{}\"\necu_ids = [\"{ID}\"]\n\
             [[task]]\nkind = \"rev-limiter\"\ntable = \"Rev limit\"\nmin = 1000\nmax = 7000\nredline = 6000\n\
             [[task]]\nkind = \"speed-limiter\"\ntable = \"Speed limiter\"\nmin = 40\nmax = 120\n\
             [[task]]\nkind = \"speedometer\"\ntable = \"Speedometer factor\"\n\
             [[task]]\nkind = \"fuel-trims\"\ntable = \"Fuel\"\nmin = 10\nmax = 250\n\
             [[task]]\nkind = \"compare-tunes\"\n{extra}",
            crate::moddata::sha256_hex(DEF.as_bytes())
        )
    }

    fn good() -> Recipe {
        let text = recipe_text("");
        Recipe::check(
            text.as_bytes(),
            DEF.as_bytes(),
            &def(),
            &[ID.to_string()],
            &|_| true,
            &[],
        )
        .unwrap()
    }

    fn rom() -> Rom {
        let mut b = vec![0u8; 0x100];
        b[0..2].copy_from_slice(&5500u16.to_be_bytes());
        b[4] = 100;
        b[6..8].copy_from_slice(&1000u16.to_be_bytes());
        b[0x10..0x14].copy_from_slice(&[100, 100, 100, 100]);
        Rom::new(b)
    }

    #[test]
    fn without_a_matching_verified_recipe_no_definition_task_is_offered() {
        let titles = |r: Option<&Recipe>| -> Vec<&'static str> {
            offered(r).iter().map(|e| e.kind.title()).collect()
        };
        let none = titles(None);
        assert_eq!(none.len(), 6, "{none:?}");
        for k in TaskKind::ALL {
            let there = none.contains(&k.title());
            assert_eq!(
                there,
                !k.needs_definition(),
                "{}: definition tasks only with a recipe",
                k.title()
            );
        }
        let text = recipe_text("");
        let check = |ids: &[&str], verified: bool, def_bytes: &[u8]| {
            Recipe::check(
                text.as_bytes(),
                def_bytes,
                &def(),
                &ids.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
                &|_| verified,
                &[],
            )
        };
        assert!(check(&[ID], true, DEF.as_bytes()).is_ok());
        assert!(check(&[ID], false, DEF.as_bytes())
            .unwrap_err()
            .contains("verified"));
        assert!(check(&["OTHER-CAL"], true, DEF.as_bytes())
            .unwrap_err()
            .contains("not for this ECU"));
        let edited = DEF.replace("Fictional ECU", "Fictional ECU edited");
        assert!(check(&[ID], true, edited.as_bytes())
            .unwrap_err()
            .contains("another definition"));
        // verified by the definition's SHA-256 alone, not the recipe's own
        let def_sha = crate::moddata::sha256_hex(DEF.as_bytes());
        let r = Recipe::check(
            text.as_bytes(),
            DEF.as_bytes(),
            &def(),
            &[ID.to_string()],
            &|s| s == def_sha,
            &[],
        );
        assert!(r.unwrap_err().contains("recipe's own"));
        // with it, the wizards appear, and the two write tasks are grayed with words
        let with = offered(Some(&good()));
        assert!(with
            .iter()
            .any(|e| e.kind == TaskKind::ChangeRevLimiter && e.state == State::Ready));
        for k in [TaskKind::BackUpEcu, TaskKind::WriteTune] {
            let e = with.iter().find(|e| e.kind == k).unwrap();
            assert!(
                matches!(&e.state, State::Grayed(why) if !why.is_empty()),
                "{k:?}"
            );
        }
        // a recipe offers only the kinds it lists
        assert!(!with.iter().any(|e| e.kind == TaskKind::GoBackToStock));
        // a task kind that is not held in code is no kind
        let odd = recipe_text("[[task]]\nkind = \"run-anything\"\n");
        assert!(Recipe::check(
            odd.as_bytes(),
            DEF.as_bytes(),
            &def(),
            &[ID.to_string()],
            &|_| true,
            &[]
        )
        .is_err());
    }

    #[test]
    fn the_definition_free_tasks_are_ready_with_no_recipe() {
        let all = offered(None);
        for k in [
            TaskKind::CheckSpeedometer,
            TaskKind::FuelTrimsByAirflow,
            TaskKind::BeforeAfterFlash,
            TaskKind::ReadIdentity,
        ] {
            assert!(
                all.iter().any(|e| e.kind == k && e.state == State::Ready),
                "{k:?}"
            );
        }
    }

    #[test]
    fn a_wizard_edits_within_its_band_and_saves_a_version() {
        let d = crate::TestDir::new("tasks-version");
        let image = d.join("stock.bin");
        let mut r = rom();
        std::fs::write(&image, r.bytes()).unwrap();
        let recipe = good();
        let e = change_rev_limiter(&def(), &mut r, &recipe, 5800.0, false, &[]).unwrap();
        assert_eq!((e.was, e.now), (5500.0, 5800.0));
        assert_eq!(e.ranges, vec![0..2]);
        let e = change_speed_limiter(&def(), &mut r, &recipe, 85.0, 112.0, &[]).unwrap();
        assert_eq!((e.was, e.now), (100.0, 85.0));
        let e = set_speedometer(&def(), &mut r, &recipe, 1.04, 1.05, &[]).unwrap();
        assert!((e.now - 1.04).abs() < 1e-9, "{e:?}");
        let path = save_version(&r, &def(), &image, "tasks edit", "from the wizards").unwrap();
        let v = crate::version::load(&path).unwrap();
        assert_eq!(v.name, "tasks edit");
        let out = v.apply(&std::fs::read(&image).unwrap()).unwrap();
        assert_eq!(&out[0..2], &5800u16.to_be_bytes());
        // the odometer, at 0x30, is never touched
        assert_eq!(out[0x30..0x32], [0, 0]);
        // outside the recipe's band, refused
        let mut r2 = rom();
        let err = change_rev_limiter(&def(), &mut r2, &recipe, 500.0, true, &[]).unwrap_err();
        assert!(err.contains("outside the recipe's band"), "{err}");
        assert_eq!(r2.bytes(), rom().bytes());
    }

    #[test]
    fn the_caps_refuse_a_limit_that_is_not_a_number_above_zero() {
        for bad in [f64::NAN, f64::INFINITY, 0.0, -6000.0] {
            assert!(cap_rev_limit(9000.0, bad, false).is_err(), "redline {bad}");
            assert!(cap_rev_limit(9000.0, bad, true).is_err(), "redline {bad}");
            assert!(cap_speed_limit(80.0, bad).is_err(), "rating {bad}");
        }
        for bad in [f64::NAN, f64::INFINITY, 0.0, -1.0] {
            assert!(cap_speedometer(1.0, bad).is_err(), "correction {bad}");
        }
        assert!(cap_speedometer(f64::NAN, 1.0).is_err());
    }

    #[test]
    fn a_recipe_with_a_nan_or_non_positive_band_or_redline_is_refused() {
        for (key, bad) in [
            ("redline", "nan"),
            ("redline", "inf"),
            ("redline", "-1"),
            ("min", "nan"),
            ("max", "nan"),
            ("max", "-5"),
        ] {
            let text = recipe_text("");
            let text = if key == "redline" {
                text.replace("redline = 6000", &format!("redline = {bad}"))
            } else {
                text.replacen(
                    &format!("{key} = {}", if key == "min" { "40" } else { "120" }),
                    &format!("{key} = {bad}"),
                    1,
                )
            };
            let r = Recipe::check(
                text.as_bytes(),
                DEF.as_bytes(),
                &def(),
                &[ID.to_string()],
                &|_| true,
                &[],
            );
            assert!(r.is_err(), "{key} = {bad} was accepted");
        }
    }

    #[test]
    fn each_cap_refuses_past_its_limit() {
        assert!(cap_rev_limit(6000.0, 6000.0, false).is_ok());
        assert!(cap_rev_limit(6001.0, 6000.0, false)
            .unwrap_err()
            .contains("Expert only"));
        assert!(cap_rev_limit(6500.0, 6000.0, true).is_ok());
        assert!(cap_rev_limit(f64::NAN, 6000.0, true).is_err());
        assert!(cap_speed_limit(100.0, 112.0).is_ok());
        assert!(cap_speed_limit(107.0, 112.0).is_err(), "inside the margin");
        assert!(cap_speed_limit(120.0, 112.0).is_err());
        assert!(cap_speedometer(1.06, 1.05).is_ok());
        assert!(cap_speedometer(1.08, 1.05).is_err());
        assert!(cap_speedometer(1.00, 1.05).is_err());
        // the same through the wizards: the rom is left alone
        let recipe = good();
        let mut r = rom();
        assert!(change_rev_limiter(&def(), &mut r, &recipe, 6500.0, false, &[]).is_err());
        assert!(change_speed_limiter(&def(), &mut r, &recipe, 110.0, 112.0, &[]).is_err());
        assert!(set_speedometer(&def(), &mut r, &recipe, 1.3, 1.05, &[]).is_err());
        assert_eq!(r.bytes(), rom().bytes());
    }

    fn cell(trim: f64) -> TrimCell {
        TrimCell {
            row: 0,
            col: 0,
            trim_percent: trim,
            closed_loop_hits: 40,
            open_loop_hits: 0,
            knock_correction_hits: 0,
            high_load_hits: 0,
            wide_open: false,
            lambda: None,
        }
    }

    #[test]
    fn the_trim_fill_keeps_to_its_rules() {
        let one = |c: TrimCell| fill_trims(&[c]).remove(0);
        assert_eq!(one(cell(3.0)).percent, 3.0);
        assert_eq!(one(cell(12.0)).percent, TRIM_STEP, "at most 5% a pass");
        assert_eq!(one(cell(-12.0)).percent, -TRIM_STEP);
        let few = one(TrimCell {
            closed_loop_hits: 10,
            ..cell(3.0)
        });
        assert!(few.skipped.is_some() && few.percent == 0.0);
        // never leaned with open-loop, knock or high-load data; enriching is allowed
        for c in [
            TrimCell {
                open_loop_hits: 1,
                ..cell(-3.0)
            },
            TrimCell {
                knock_correction_hits: 2,
                ..cell(-3.0)
            },
            TrimCell {
                high_load_hits: 3,
                ..cell(-3.0)
            },
        ] {
            assert!(one(c).skipped.unwrap().contains("never leaned"));
        }
        assert_eq!(
            one(TrimCell {
                open_loop_hits: 1,
                ..cell(3.0)
            })
            .percent,
            3.0
        );
        // wide-open throttle needs both lambdas
        let wot = TrimCell {
            wide_open: true,
            ..cell(3.0)
        };
        assert!(one(wot.clone()).skipped.unwrap().contains("lambda"));
        let with = one(TrimCell {
            lambda: Some((0.85, 0.87)),
            ..wot
        });
        assert!(
            with.skipped.is_none() && with.percent > 2.0 && with.percent <= TRIM_STEP,
            "{with:?}"
        );
    }

    #[test]
    fn trims_are_applied_through_the_recipe_and_left_cells_are_said() {
        let recipe = good();
        let mut r = rom();
        let cells = [
            cell(4.0),
            TrimCell {
                col: 1,
                closed_loop_hits: 3,
                ..cell(4.0)
            },
        ];
        let (edits, left) = apply_trims(&def(), &mut r, &recipe, &cells, &[]).unwrap();
        assert_eq!(edits.len(), 1);
        assert_eq!(r.bytes()[0x10], 104);
        assert_eq!(r.bytes()[0x11], 100, "the cell with too few hits is left");
        assert_eq!(left.len(), 1);
    }

    #[test]
    fn a_task_or_recipe_touching_emissions_a_diagnostic_switch_or_a_monitor_enable_is_refused() {
        let d = def();
        for title in ["EGR duty", "Misfire detection enable", "Total odometer"] {
            let e = d.element(title).unwrap();
            assert!(refuse(&d, e, &[]).is_err(), "{title}");
        }
        assert!(refuse(&d, d.element("Rev limit").unwrap(), &[]).is_ok());
        // Boost shares its axis bytes with the EGR table: classified by the bytes, not the name
        let boost = d.element("Boost").unwrap();
        assert!(refuse(&d, boost, &[])
            .unwrap_err()
            .contains("classified as emissions"));
        // a table the image's held ranges classify, whatever it is called
        let rev = d.element("Rev limit").unwrap();
        assert!(refuse(&d, rev, &[0..2]).is_err());
        // a recipe naming one is refused whole, with every other task in it
        for table in [
            "EGR duty",
            "Misfire detection enable",
            "Total odometer",
            "Boost",
        ] {
            let text = recipe_text(&format!(
                "[[task]]\nkind = \"fuel-trims\"\ntable = \"{table}\"\n"
            ));
            let r = Recipe::check(
                text.as_bytes(),
                DEF.as_bytes(),
                &d,
                &[ID.to_string()],
                &|_| true,
                &[],
            );
            assert!(r.unwrap_err().contains("refused"), "{table}");
        }
        // a recipe cannot reach it by a held range either
        let text = recipe_text("");
        let r = Recipe::check(
            text.as_bytes(),
            DEF.as_bytes(),
            &d,
            &[ID.to_string()],
            &|_| true,
            &[0x10..0x12],
        );
        assert!(r.unwrap_err().contains("refused"));
        // and a wizard run with a recipe made before the range was classified refuses at run
        let recipe = good();
        let mut r = rom();
        assert!(change_rev_limiter(&d, &mut r, &recipe, 5800.0, false, &[0..2]).is_err());
        assert_eq!(r.bytes(), rom().bytes());
    }
}
