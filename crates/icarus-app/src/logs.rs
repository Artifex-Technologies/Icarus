//! The Logs page: drives recorded as CSV (by the window's Record button on the Live data page or `icarus record`, both through
//! icarus-obd's `drive` recorder, or by `icarus obd live --csv`), listed, summarized (icarus-obd's drivelog, the same summary assistants read through `icarus mcp`'s drive_logs)
//! and drawn: stacked charts on one time line (fuel trims of both banks, engine speed and road speed, throttle, the rear
//! oxygen sensors, timing, air flow, coolant), with a line under the pointer that reads every chart at that moment. The
//! Compare view puts two drives or more side by side at matching conditions (icarus-obd's drivelog::compare, the same
//! comparison as `icarus logs compare`). The recordings are listed under the calibration each ran (ICA-113: its
//! `# calibration:` line), a recording's full-throttle stretches are listed with commanded and measured lambda (ICA-114,
//! drivelog::wot), and its derived values (ICA-119, icarus-obd's `derived`: manifold vacuum, AFR as lambda x 14.7, total
//! fuel trims, the gear as the transmission reports it and by ratio from the ratios entered for its vehicle) are charted
//! beside its own. Under the summary, the trip figures (ICA-181, drivelog::trip): distance, fuel, mpg, idling, stops, the
//! speeds and the hardest acceleration and braking, each marked as the estimate it is; and the acceleration and braking
//! times (ICA-121, drivelog::runs): 0-60, 30-60, 40-70, 50-70, 60-0 with the stopping distance, the 1/8 and 1/4 mile.
//! The Observed maps view (ICA-264, drivelog::observed, the same tables as `icarus logs observed`): what the engine
//! computer did over a vehicle's recordings, worked out beside the window, as maps of medians with their counts, one side
//! or a side a blend; observed behavior, never the calibration itself, thin cells blank.

use eframe::egui::{self, vec2, Color32, CornerRadius, RichText, Sense, Stroke};
use icarus_obd::calibration;
use icarus_obd::drivelog::compare::{self, Comparison, Table};
use icarus_obd::drivelog::{self, observed, wot, Series, Summary};
use std::collections::HashMap;
use std::path::PathBuf;
use yggdrasil_ui::theme;

/// Whether miles per hour, °F and psi are the custom here (the locale's measurement: en_US and the few like it).
pub fn us_units() -> bool {
    static US: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *US.get_or_init(|| {
        let loc = ["LC_ALL", "LC_MEASUREMENT", "LANG"]
            .iter()
            .filter_map(|k| std::env::var(k).ok())
            .find(|v| !v.is_empty())
            .unwrap_or_default();
        ["en_US", "es_US", "en_LR", "my_MM"]
            .iter()
            .any(|p| loc.starts_with(p))
    })
}

/// The units chosen in the window's settings (ICA-79), for every value it shows: set by the window each frame.
static UNITS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

pub fn set_units(u: crate::levels::Units) {
    use crate::levels::Units;
    let n = match u {
        Units::Auto => 0,
        Units::Imperial => 1,
        Units::Metric => 2,
        Units::Both => 3,
    };
    UNITS.store(n, std::sync::atomic::Ordering::Relaxed);
}

fn units() -> crate::levels::Units {
    use crate::levels::Units;
    match UNITS.load(std::sync::atomic::Ordering::Relaxed) {
        1 => Units::Imperial,
        2 => Units::Metric,
        3 => Units::Both,
        _ => Units::Auto,
    }
}

/// Whether the units chosen in the window's settings put the customary one first (mph, °F, inHg).
pub fn us_first() -> bool {
    customary_first(units())
}

/// Whether the first unit shown is the customary one (mph, °F): chosen, or the system's custom for Auto and Both.
fn customary_first(u: crate::levels::Units) -> bool {
    use crate::levels::Units;
    match u {
        Units::Imperial => true,
        Units::Metric => false,
        Units::Auto | Units::Both => us_units(),
    }
}

/// A vehicle's metric value in the customary unit, for the units that have one.
fn customary(unit: &str, v: f64) -> Option<(f64, &'static str)> {
    icarus_obd::units::customary(unit, v)
}

/// A value as shown first: in the chosen units (the window's settings), the vehicle's own where there is no other.
pub fn shown(unit: &str, v: f64) -> (f64, &str) {
    shown_in(units(), unit, v)
}

pub fn shown_in(u: crate::levels::Units, unit: &str, v: f64) -> (f64, &str) {
    shown_by(customary_first(u), unit, v)
}

/// A value as text in the chosen units, the other unit after it in parentheses when both are chosen: "44.7 mph",
/// "44.7 mph (72.0 km/h)".
pub fn value_text(unit: &str, v: f64, dec: usize) -> String {
    value_text_in(units(), unit, v, dec)
}

pub fn value_text_in(u: crate::levels::Units, unit: &str, v: f64, dec: usize) -> String {
    text_in(u, false, unit, v, dec)
}

/// `value_text` for standard value `pid` (ICA-224): an absolute pressure (manifold, barometric: `units::ABSOLUTE_PIDS`)
/// says "psi absolute", as the report does, since plain psi reads as above the outside air and so as boost.
pub fn pid_value_text(pid: u8, unit: &str, v: f64, dec: usize) -> String {
    pid_value_text_in(units(), pid, unit, v, dec)
}

pub fn pid_value_text_in(
    u: crate::levels::Units,
    pid: u8,
    unit: &str,
    v: f64,
    dec: usize,
) -> String {
    text_in(u, icarus_obd::units::absolute(pid), unit, v, dec)
}

fn text_in(u: crate::levels::Units, absolute: bool, unit: &str, v: f64, dec: usize) -> String {
    text_by(
        customary_first(u),
        u == crate::levels::Units::Both,
        absolute,
        unit,
        v,
        dec,
    )
}

/// `text_in` with the order given: the customary unit first or the metric one, and the other after it or not.
fn text_by(us_first: bool, both: bool, absolute: bool, unit: &str, v: f64, dec: usize) -> String {
    let label = |x: &str| icarus_obd::units::unit_label(x, absolute);
    let (x, xu) = shown_by(us_first, unit, v);
    let first = format!("{x:.dec$} {}", label(xu)).trim_end().to_string();
    match both.then(|| also_by(us_first, unit, v)).flatten() {
        Some((y, yu)) => format!("{first} ({y:.dec$} {})", label(yu)),
        None => first,
    }
}

/// Standard value `pid`'s unit as shown first: "psi absolute" for an absolute pressure in psi, else as `shown` gives it.
pub fn pid_unit(pid: u8, unit: &str) -> String {
    pid_unit_in(units(), pid, unit)
}

pub fn pid_unit_in(u: crate::levels::Units, pid: u8, unit: &str) -> String {
    icarus_obd::units::unit_label(shown_in(u, unit, 0.0).1, icarus_obd::units::absolute(pid))
}

/// `also` for standard value `pid`, its unit as `pid_unit` names it.
pub fn pid_also(pid: u8, unit: &str, v: f64) -> Option<(f64, String)> {
    pid_also_in(units(), pid, unit, v)
}

pub fn pid_also_in(u: crate::levels::Units, pid: u8, unit: &str, v: f64) -> Option<(f64, String)> {
    if u != crate::levels::Units::Both {
        return None;
    }
    pid_also_by(customary_first(u), pid, unit, v)
}

/// `pid_also_in` with both units chosen and the order given (`us_first`: the customary unit first, so the metric one is
/// the other).
fn pid_also_by(us_first: bool, pid: u8, unit: &str, v: f64) -> Option<(f64, String)> {
    let (y, yu) = also_by(us_first, unit, v)?;
    Some((
        y,
        icarus_obd::units::unit_label(yu, icarus_obd::units::absolute(pid)),
    ))
}

/// With both units chosen: the value in the other unit, shown beside the first (None otherwise, or for a unit with no other).
/// The window uses `pid_also_in` and `text_in`, which come to the same; the tests check this one.
#[cfg(test)]
fn also_in(u: crate::levels::Units, unit: &str, v: f64) -> Option<(f64, &str)> {
    if u != crate::levels::Units::Both {
        return None;
    }
    also_by(customary_first(u), unit, v)
}

/// The other unit's value, the first being the customary one (`us_first`) or the metric one.
fn also_by(us_first: bool, unit: &str, v: f64) -> Option<(f64, &str)> {
    let c = customary(unit, v)?;
    Some(if us_first { (v, unit) } else { c })
}

/// The first unit's value, the customary one (`us_first`) where the unit has one, else the vehicle's own.
fn shown_by(us_first: bool, unit: &str, v: f64) -> (f64, &str) {
    match customary(unit, v) {
        Some(c) if us_first => c,
        _ => (v, unit),
    }
}

/// The unit in a recording's column name (`"Vehicle speed [km/h]"`).
fn unit_of(name: &str) -> &str {
    name.rsplit_once(" [")
        .map(|(_, u)| u.trim_end_matches(']'))
        .unwrap_or("")
}

/// Now, for a file's name: 2026-11-24_221500.
pub fn stamp() -> String {
    icarus_obd::drive::stamp()
}

/// What the page holds: the recordings, the one chosen, and it read.
#[derive(Default)]
pub struct Logs {
    pub list: Vec<PathBuf>,
    pub chosen: Option<PathBuf>,
    loaded: Option<(Result<Summary, String>, Result<Series, String>)>,
    /// What the summary says under the fuel trims (`drivelog::notes`: what limited the vehicle, the speedometer's error
    /// over a drive with GPS), worked out once when the recording is read.
    notes: Vec<String>,
    /// Each change of the recording's state-like values (ICA-179: `drivelog::events`), in words: worked out beside the
    /// window once each time the file is read (a recording being written is read again every couple of seconds), and
    /// taken from `events_from` when it is done. One is worked out at a time: a file read again meanwhile waits in
    /// `events_next` (the latest only) until the one in flight is done.
    events: Vec<String>,
    events_from: Option<std::sync::mpsc::Receiver<Vec<String>>>,
    events_next: Option<String>,
    /// The time under the pointer, across the charts.
    hover: Option<f64>,
    /// When the chosen file was last changed (as read), and when that was last looked at: a recording still being written
    /// (the background `icarus obd live --csv`, or Record here) is read again every couple of seconds.
    stamp: Option<std::time::SystemTime>,
    checked: Option<std::time::Instant>,
    /// The column shown over engine speed and load (None: the first fuel trim, else timing).
    grid_value: Option<usize>,
    /// The Compare view, when it is the one shown.
    compare: CompareView,
    /// The Observed maps view (ICA-264), when it is the one shown.
    observed: ObservedView,
    /// The calibration each recording names (ICA-113), read once from its first lines: what the lists are grouped by.
    calibrations: HashMap<PathBuf, Option<calibration::Tag>>,
    /// The list under those calibrations (`by_calibration`), worked out again whenever the list is read.
    groups: Vec<calibration::Group<PathBuf>>,
    /// The chosen recording's full-throttle stretches (ICA-114), and why its gear is not worked out when it is not
    /// (ICA-119).
    tuning: Option<(wot::Summary, Option<String>)>,
    /// The files the chosen recording's trip figures are corrected by (ICA-181: its vehicle's fuel log and fuel
    /// correction, the saved tires) and when each was last changed as read: a fill-up added or a tire change saved
    /// meanwhile shows without choosing the recording again.
    corrected_by: Vec<(PathBuf, Option<std::time::SystemTime>)>,
}

/// The recordings under the calibration each ran (ICA-113), in the list's order (newest first): a heading per
/// calibration, the recordings naming none under one of their own; no groups when none names one. A recording's
/// calibration is read once, from its first lines only (`cache`).
fn by_calibration(
    list: &[PathBuf],
    cache: &mut HashMap<PathBuf, Option<calibration::Tag>>,
) -> Vec<calibration::Group<PathBuf>> {
    cache.retain(|p, _| list.contains(p));
    let drives = list
        .iter()
        .map(|p| {
            let tag = cache
                .entry(p.clone())
                .or_insert_with(|| calibration::of_file(p))
                .clone();
            (p.clone(), tag)
        })
        .collect();
    calibration::groups(drives)
}

/// The list as groups to draw: the calibration groups, or the whole list under no heading when no recording names one.
fn sections(
    list: &[PathBuf],
    groups: &[calibration::Group<PathBuf>],
) -> Vec<(Option<String>, Vec<PathBuf>)> {
    if groups.is_empty() {
        return vec![(None, list.to_vec())];
    }
    groups
        .iter()
        .map(|g| (Some(g.heading()), g.drives.clone()))
        .collect()
}

/// Recordings side by side (ICA-210): the ones picked, in the order picked (the first is the one the others are measured
/// against), the minimum row count, and the comparison as last read for them.
#[derive(Default)]
struct CompareView {
    on: bool,
    picked: Vec<PathBuf>,
    /// None: compare::MIN_ROWS.
    min_rows: Option<usize>,
    read: Option<(Vec<PathBuf>, Result<Comparison, String>)>,
}

/// Picks or unpicks a recording, keeping the order they were picked in.
fn pick(picked: &mut Vec<PathBuf>, p: &std::path::Path, on: bool) {
    picked.retain(|x| x != p);
    if on {
        picked.push(p.to_path_buf());
    }
}

fn file_name_of(p: &std::path::Path) -> String {
    p.file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default()
}

impl CompareView {
    fn page(
        &mut self,
        ui: &mut egui::Ui,
        pal: &theme::Palette,
        list: &[PathBuf],
        groups: &[calibration::Group<PathBuf>],
    ) {
        let mut min = self.min_rows.unwrap_or(compare::MIN_ROWS);
        ui.horizontal(|ui| {
            ui.label("Thin under");
            ui.add(egui::DragValue::new(&mut min).range(1..=10_000));
            ui.label("rows");
            if ui.button("Read again").clicked() {
                self.read = None;
            }
            if ui.button("Clear").clicked() {
                self.picked.clear();
            }
        });
        self.min_rows = Some(min);
        ui.label(
            RichText::new(
                "Pick two recordings or more: the first picked is the one the others are measured against.",
            )
            .small()
            .color(pal.dim),
        );
        // a recording no longer there is unpicked
        self.picked.retain(|p| list.contains(p));
        egui::ScrollArea::vertical()
            .id_salt("compare-pick")
            .max_height(150.0)
            .show(ui, |ui| {
                // under the calibration each ran (ICA-113), when the recordings name one
                for (heading, drives) in sections(list, groups) {
                    if let Some(h) = heading {
                        ui.label(RichText::new(h).small().color(pal.dim));
                    }
                    for p in &drives {
                        let at = self.picked.iter().position(|x| x == p);
                        let mut on = at.is_some();
                        let label = match at {
                            Some(i) => format!("{}. {}", i + 1, file_name_of(p)),
                            None => file_name_of(p),
                        };
                        if ui.checkbox(&mut on, label).changed() {
                            pick(&mut self.picked, p, on);
                        }
                    }
                }
            });
        ui.add_space(8.0);
        if self.picked.len() < 2 {
            ui.label(RichText::new("Pick at least two to compare.").color(pal.dim));
            return;
        }
        if self.read.as_ref().is_none_or(|r| r.0 != self.picked) {
            let refs: Vec<&std::path::Path> = self.picked.iter().map(|p| p.as_path()).collect();
            self.read = Some((self.picked.clone(), compare::compare_files(&refs, min)));
        }
        let Some((_, result)) = &mut self.read else {
            return;
        };
        let c = match result {
            Ok(c) => c,
            Err(e) => {
                ui.label(RichText::new(format!("Cannot compare: {e}")).color(pal.red));
                return;
            }
        };
        c.min_rows = min;
        egui::ScrollArea::both().id_salt("compare").show(ui, |ui| {
            ui.label(
                RichText::new(c.conditions(&value_text("°C", compare::WARM_C, 0)))
                    .small()
                    .color(pal.dim),
            );
            for f in 0..c.recordings.len() {
                ui.label(RichText::new(c.recording_line(f)).small());
            }
            for t in [Table::Trims, Table::Timing] {
                ui.add_space(10.0);
                ui.label(RichText::new(t.title()).strong());
                if c.groups(t).is_empty() {
                    ui.label(RichText::new("No rows at those conditions.").color(pal.dim));
                    continue;
                }
                compare_table(ui, pal, c, t);
            }
        });
    }
}

/// One of the comparison's tables: the group, each recording's cell (thin ones dimmed), each difference from the first.
pub(crate) fn compare_table(ui: &mut egui::Ui, pal: &theme::Palette, c: &Comparison, t: Table) {
    let n = c.recordings.len();
    egui::Grid::new(("compare", t.by()))
        .striped(true)
        .spacing([18.0, 4.0])
        .show(ui, |ui| {
            for (i, line) in c.heading(t).iter().enumerate() {
                for h in line {
                    let r = RichText::new(h);
                    ui.label(if i == 0 {
                        r.strong()
                    } else {
                        r.small().color(pal.dim)
                    });
                }
                ui.end_row();
            }
            for g in c.groups(t) {
                ui.label(&g.label);
                for f in 0..n {
                    let r = RichText::new(c.cell_text(t, g, f));
                    ui.label(if c.thin(g, f) { r.color(pal.dim) } else { r });
                }
                for f in 1..n {
                    ui.label(c.difference_text(t, g, f));
                }
                ui.end_row();
            }
        });
}

/// What the Observed maps view shows: the tables, and what was left out (recordings that do not read, those whose
/// blend is not known, what the scan says); or why there is nothing.
type ObservedRead = Result<(observed::Observed, Vec<String>), String>;

/// A vehicle's recordings each read once and reduced (beside the window), the names of those that do not read, and what
/// the scan says; or why there are none.
type FilesRead = Result<(Vec<observed::Reduced>, Vec<String>, Option<String>), String>;

/// Which recordings the Observed maps view reads: a vehicle's folder; None: every recording a vehicle made.
type ObservedKey = Option<PathBuf>;

/// Observed maps (ICA-264): the tables `icarus logs observed` prints, over a vehicle's recordings (as `--by-fuel`
/// scans them). The recordings are read and reduced beside the window, each file once, and kept: grouping them by blend
/// or not is worked out again from those, never by reading the files again, and the minimum count changes only what is
/// shown. A new scan (another vehicle, Read again) stops the one before between files.
#[derive(Default)]
struct ObservedView {
    on: bool,
    by_fuel: bool,
    /// None: observed::MIN_COUNT.
    min_count: Option<usize>,
    /// The vehicles with a folder (VIN, name, folder), read when the view is first shown and on Read again.
    vehicles: Option<Vec<(String, Option<String>, PathBuf)>>,
    vehicle: Option<PathBuf>,
    /// The recordings as read, and for which vehicle.
    files: Option<(ObservedKey, FilesRead)>,
    /// The tables worked out from them, and whether by blend.
    shown: Option<(bool, ObservedRead)>,
    /// The scan in flight: for which vehicle, and its result to come.
    working: Option<(ObservedKey, std::sync::mpsc::Receiver<FilesRead>)>,
    /// Counted up for each new scan: an older scan still reading sees it and stops between files.
    generation: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

/// Starts reading `vehicle`'s recordings on a thread of its own (`observed::gather`), the result to come on the
/// receiver. Any older scan stops before its next file; a stopped scan sends nothing.
fn scan_beside(
    vehicle: ObservedKey,
    generation: &std::sync::Arc<std::sync::atomic::AtomicU64>,
) -> std::sync::mpsc::Receiver<FilesRead> {
    use std::sync::atomic::Ordering;
    let mine = generation.fetch_add(1, Ordering::SeqCst) + 1;
    let now = generation.clone();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let stop = || now.load(Ordering::SeqCst) != mine;
        let r = match observed::gather(vehicle.as_deref(), &stop) {
            None => return,
            Some((files, _, _)) if files.is_empty() => Err("no recordings to read".to_string()),
            Some(read) => Ok(read),
        };
        let _ = tx.send(r);
    });
    rx
}

/// A scan's result once it is done, taken only when it is for `key` (the vehicle shown now; one for another is let go);
/// a scan whose thread ended without a result (it failed) says so instead of leaving the view waiting. The scan is let go
/// once done either way.
fn take_finished<K: PartialEq, T>(
    working: &mut Option<(K, std::sync::mpsc::Receiver<Result<T, String>>)>,
    key: &K,
) -> Option<Result<T, String>> {
    use std::sync::mpsc::TryRecvError;
    let (k, rx) = working.as_ref()?;
    let r = match rx.try_recv() {
        Err(TryRecvError::Empty) => return None,
        Ok(r) => r,
        Err(TryRecvError::Disconnected) => {
            Err("reading the recordings failed: the reader stopped before it was done".into())
        }
    };
    let mine = k == key;
    *working = None;
    mine.then_some(r)
}

/// What the Observed maps view says was left out: the recordings whose blend is not known, those that do not read, and
/// what the scan says.
fn observed_left_out(unknown: &[String], unread: &[String], note: Option<&str>) -> Vec<String> {
    let mut left = vec![];
    if !unknown.is_empty() {
        left.push(format!(
            "Left out, their blend not known: {}.",
            unknown.join(", ")
        ));
    }
    if !unread.is_empty() {
        left.push(format!(
            "Skipped, not readable or with no rows: {}.",
            unread.join(", ")
        ));
    }
    if let Some(n) = note {
        left.push(format!("Note: {n}."));
    }
    left
}

/// The tables from recordings already read, by blend or not, with what was left out.
fn tables_of(
    files: &[observed::Reduced],
    unread: &[String],
    note: Option<&str>,
    by_fuel: bool,
) -> ObservedRead {
    if by_fuel {
        observed::observe_by_fuel(files, observed::MIN_COUNT)
            .map(|(o, unknown)| (o, observed_left_out(&unknown, unread, note)))
    } else {
        observed::observe(files, observed::MIN_COUNT)
            .map(|o| (o, observed_left_out(&[], unread, note)))
    }
}

impl ObservedView {
    fn page(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        let vehicles = self
            .vehicles
            .get_or_insert_with(icarus_obd::garage::vehicles)
            .clone();
        // the vehicle chosen, else the first; none when there are no vehicle folders
        if self
            .vehicle
            .as_ref()
            .is_none_or(|v| !vehicles.iter().any(|x| &x.2 == v))
        {
            self.vehicle = vehicles.first().map(|v| v.2.clone());
        }
        let mut min = self.min_count.unwrap_or(observed::MIN_COUNT);
        let mut again = false;
        ui.horizontal(|ui| {
            if !vehicles.is_empty() {
                ui.label("Vehicle");
                let named =
                    |v: &(String, Option<String>, PathBuf)| v.1.clone().unwrap_or(v.0.clone());
                let shown = vehicles
                    .iter()
                    .find(|v| Some(&v.2) == self.vehicle.as_ref())
                    .map(named)
                    .unwrap_or_default();
                egui::ComboBox::from_id_salt("observed-vehicle")
                    .selected_text(shown)
                    .show_ui(ui, |ui| {
                        for v in &vehicles {
                            ui.selectable_value(&mut self.vehicle, Some(v.2.clone()), named(v));
                        }
                    });
            }
            ui.checkbox(&mut self.by_fuel, "By fuel blend");
            ui.label("Thin under");
            ui.add(egui::DragValue::new(&mut min).range(1..=10_000));
            ui.label("readings");
            if ui.button("Read again").clicked() {
                again = true;
            }
        });
        self.min_count = Some(min);
        if again {
            self.files = None;
            self.shown = None;
            self.working = None;
            self.vehicles = None;
        }
        ui.label(
            RichText::new(
                "What the engine computer did in this vehicle's recordings, worked out from the values it reported: \
                 observed behavior, not the calibration itself. A blank cell has too few readings to trust.",
            )
            .small()
            .color(pal.dim),
        );
        let key: ObservedKey = self.vehicle.clone();
        if let Some(r) = take_finished(&mut self.working, &key) {
            self.files = Some((key.clone(), r));
            self.shown = None;
        }
        let have = self.files.as_ref().is_some_and(|f| f.0 == key);
        if !have && self.working.as_ref().is_none_or(|w| w.0 != key) {
            self.working = Some((key.clone(), scan_beside(key, &self.generation)));
        }
        if self.working.is_some() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(200));
        }
        let Some((_, files)) = self.files.as_ref().filter(|_| have) else {
            ui.label(RichText::new("Reading the recordings...").color(pal.dim));
            return;
        };
        let (files, unread, note) = match files {
            Ok(f) => f,
            Err(e) => {
                ui.label(RichText::new(format!("Nothing to show: {e}")).color(pal.dim));
                return;
            }
        };
        // grouped by blend or not from the recordings as read: no file is read again
        if self.shown.as_ref().is_none_or(|s| s.0 != self.by_fuel) {
            let t = tables_of(files, unread, note.as_deref(), self.by_fuel);
            self.shown = Some((self.by_fuel, t));
        }
        let Some((_, result)) = &mut self.shown else {
            return;
        };
        let (o, left) = match result {
            Ok(x) => x,
            Err(e) => {
                ui.label(RichText::new(format!("Nothing to show: {e}")).color(pal.dim));
                return;
            }
        };
        o.min_count = min;
        egui::ScrollArea::both().id_salt("observed").show(ui, |ui| {
            for l in o.intro(&value_text("°C", compare::WARM_C, 0)) {
                ui.label(RichText::new(l).small().color(pal.dim));
            }
            ui.add_space(4.0);
            for l in o.side_lines() {
                ui.label(RichText::new(l).small());
            }
            for (k, sec) in o.sections().iter().enumerate() {
                ui.add_space(10.0);
                ui.label(RichText::new(&sec.title).strong());
                for n in &sec.notes {
                    ui.label(RichText::new(n).small().color(pal.dim));
                }
                if let Some(e) = &sec.empty {
                    ui.label(RichText::new(e).color(pal.dim));
                }
                for (j, t) in sec.tables.iter().enumerate() {
                    ui.label(RichText::new(&t.caption).small().color(pal.dim));
                    observed_table(ui, pal, ("observed", k, j), t);
                    ui.add_space(4.0);
                }
            }
            ui.add_space(10.0);
            for l in o.skipped_lines() {
                ui.label(RichText::new(l).small().color(pal.dim));
            }
            ui.add_space(6.0);
            for l in o.limit_lines() {
                ui.label(RichText::new(l).small());
            }
            for l in left.iter() {
                ui.label(RichText::new(l).small().color(pal.dim));
            }
        });
    }
}

/// The numbers of a map's medians grid (its cells after the heading line and the row labels), for its colors.
fn grid_numbers(t: &observed::Table) -> Vec<f64> {
    if !t.heat {
        return vec![];
    }
    t.lines
        .iter()
        .skip(1)
        .flat_map(|l| l.iter().skip(1))
        .filter_map(|c| c.parse::<f64>().ok().filter(|v| v.is_finite()))
        .collect()
}

/// One of the observed tables as a grid: the heading strong; a map's medians colored from blue (low) to red (high), as
/// the table over engine speed and load is; a thin cell dimmed.
fn observed_table(
    ui: &mut egui::Ui,
    pal: &theme::Palette,
    id: impl std::hash::Hash + std::fmt::Debug,
    t: &observed::Table,
) {
    let values = grid_numbers(t);
    let lo = values.iter().copied().fold(f64::MAX, f64::min);
    let hi = values.iter().copied().fold(f64::MIN, f64::max);
    let span = (hi - lo).max(1e-9);
    egui::Grid::new(id)
        .striped(!t.heat)
        .spacing([10.0, 3.0])
        .show(ui, |ui| {
            for (i, line) in t.lines.iter().enumerate() {
                for (j, cell) in line.iter().enumerate() {
                    let r = RichText::new(cell);
                    let v = cell
                        .parse::<f64>()
                        .ok()
                        .filter(|_| t.heat && i > 0 && j > 0);
                    if i == 0 {
                        ui.label(r.strong());
                    } else if let Some(v) = v {
                        ui.label(
                            r.color(Color32::BLACK)
                                .background_color(heat((v - lo) / span)),
                        );
                    } else if cell.starts_with("thin") {
                        ui.label(r.color(pal.dim));
                    } else {
                        ui.label(r);
                    }
                }
                ui.end_row();
            }
        });
}

fn changed(p: &std::path::Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

impl Logs {
    pub fn refresh(&mut self) {
        self.list = drivelog::list(&drivelog::folders());
        self.calibrations.clear();
        self.groups = by_calibration(&self.list, &mut self.calibrations);
        if self.chosen.is_none() {
            self.chosen = self.list.first().cloned();
            self.loaded = None;
        }
    }

    fn load(&mut self) {
        if self.loaded.is_some() {
            return;
        }
        if let Some(p) = &self.chosen {
            self.stamp = changed(p);
            let text = std::fs::read_to_string(p).map_err(|e| e.to_string());
            self.tuning = None;
            // the events beside the window, one working-out at a time: a read while one is in flight waits for it
            match text.as_ref() {
                Ok(t) if self.events_from.is_some() => self.events_next = Some(t.clone()),
                Ok(t) => self.events_from = Some(events_beside(t.clone())),
                Err(_) => {
                    self.events.clear();
                    self.events_next = None;
                }
            }
            self.loaded = Some(match text {
                Ok(t) => {
                    // the gear from the ratios entered for the recording's own vehicle (ICA-119), never guessed
                    let drivetrain = icarus_obd::derived::drivetrain_of_recording(Some(p), &t);
                    let series = drivelog::series(&t).map(|s| {
                        icarus_obd::derived::extended(
                            s,
                            drivetrain.as_ref().and_then(|d| d.as_ref().ok()),
                        )
                    });
                    self.tuning = series.as_ref().ok().map(|s| {
                        (
                            // floored as the recording's own vehicle reads it (ICA-270)
                            wot::of_series(
                                s,
                                wot::Options::of_recording(Some(p), &t).unwrap_or_default(),
                            ),
                            drivetrain.and_then(Result::err),
                        )
                    });
                    // the trip figures corrected by the vehicle's own tires and fill-ups (ICA-181)
                    let basis = drivelog::trip::basis_for(Some(p), &t);
                    self.corrected_by = drivelog::trip::vehicle_dir_of(Some(p), &t)
                        .map(|d| {
                            vec![
                                d.join(icarus_obd::fuel::FILE),
                                d.join(icarus_obd::fuel_correction::FILE),
                            ]
                        })
                        .unwrap_or_default()
                        .into_iter()
                        .chain(icarus_obd::garage::tires_path())
                        .map(|f| {
                            let at = changed(&f);
                            (f, at)
                        })
                        .collect();
                    (drivelog::summarize_with(&t, &basis), series)
                }
                Err(e) => (Err(e.clone()), Err(e)),
            });
            self.notes = match &self.loaded {
                Some((_, Ok(s))) => drivelog::notes(s),
                _ => Vec::new(),
            };
            // my own values (ICA-293) come last, for the charts alone: a column I named is never taken for the vehicle's
            if let Some((_, Ok(s))) = &mut self.loaded {
                match icarus_obd::channels::mine() {
                    Ok(own) => {
                        let (with, said) = icarus_obd::channels::extended(std::mem::take(s), &own);
                        *s = with;
                        self.notes.extend(said);
                    }
                    Err(e) => self.notes.push(format!("My own values: {e}")),
                }
            }
        }
    }

    /// The recording shown is read again when the page is next drawn (my own values changed).
    pub(crate) fn read_again(&mut self) {
        self.loaded = None;
    }

    pub fn page(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        if self.list.is_empty() {
            self.refresh();
        }
        // a recording still being written: read again every couple of seconds
        let tick = std::time::Duration::from_secs(2);
        if self.checked.is_none_or(|c| c.elapsed() >= tick) {
            self.checked = Some(std::time::Instant::now());
            let newest_before = self.list.first().cloned();
            self.list = drivelog::list(&drivelog::folders());
            self.groups = by_calibration(&self.list, &mut self.calibrations);
            // following the newest recording when it was the one shown and a newer one started
            if self.chosen.is_none()
                || (self.chosen == newest_before && self.list.first() != newest_before.as_ref())
            {
                self.chosen = self.list.first().cloned();
                self.loaded = None;
            }
            if let Some(p) = &self.chosen {
                if changed(p) != self.stamp
                    || self.corrected_by.iter().any(|(f, at)| changed(f) != *at)
                {
                    self.loaded = None;
                }
            }
        }
        let live = self
            .chosen
            .as_ref()
            .and_then(|p| changed(p))
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|a| a.as_secs() < 5);
        if live {
            ui.ctx().request_repaint_after(tick);
        }
        ui.horizontal(|ui| {
            let one = !self.compare.on && !self.observed.on;
            if ui.selectable_label(one, "One recording").clicked() {
                (self.compare.on, self.observed.on) = (false, false);
            }
            if ui.selectable_label(self.compare.on, "Compare").clicked() {
                (self.compare.on, self.observed.on) = (true, false);
            }
            if ui
                .selectable_label(self.observed.on, "Observed maps")
                .clicked()
            {
                (self.compare.on, self.observed.on) = (false, true);
            }
        });
        if self.observed.on {
            self.observed.page(ui, pal);
            return;
        }
        if self.compare.on && !self.list.is_empty() {
            self.compare.page(ui, pal, &self.list, &self.groups);
            return;
        }
        ui.horizontal(|ui| {
            ui.label("Recording");
            let name = |p: &PathBuf| {
                p.file_name()
                    .map(|f| f.to_string_lossy().into_owned())
                    .unwrap_or_default()
            };
            let mut pick = None;
            egui::ComboBox::from_id_salt("log-pick")
                .width(320.0)
                .selected_text(
                    self.chosen
                        .as_ref()
                        .map(name)
                        .unwrap_or_else(|| "none yet".into()),
                )
                .show_ui(ui, |ui| {
                    // under the calibration each ran (ICA-113), when the recordings name one
                    for (heading, drives) in sections(&self.list, &self.groups) {
                        if let Some(h) = heading {
                            ui.label(RichText::new(h).small().color(pal.dim));
                        }
                        for p in &drives {
                            if ui
                                .selectable_label(Some(p) == self.chosen.as_ref(), name(p))
                                .clicked()
                            {
                                pick = Some(p.clone());
                            }
                        }
                    }
                });
            if let Some(p) = pick {
                self.chosen = Some(p);
                self.loaded = None;
                self.hover = None;
            }
            if ui.button("Refresh").clicked() {
                self.refresh();
                self.loaded = None;
            }
            if live {
                ui.label(RichText::new("● recording now, updating every 2 s").color(pal.red));
            }
        });
        if self.list.is_empty() {
            ui.label(
                RichText::new(
                    "No recordings yet: Live data > Record, or icarus obd live ... --csv FILE.",
                )
                .color(pal.dim),
            );
            return;
        }
        self.load();
        if let Some(lines) = self.events_from.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.events = lines;
            self.events_from = self.events_next.take().map(events_beside);
        } else if self.events_from.is_some() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(200));
        }
        let Some((summary, series)) = &self.loaded else {
            return;
        };
        let tuning = self.tuning.as_ref();
        egui::ScrollArea::vertical().id_salt("logs").show(ui, |ui| {
            egui::Frame::new()
                .inner_margin(egui::Margin {
                    left: 0,
                    right: 18,
                    top: 4,
                    bottom: 8,
                })
                .show(ui, |ui| {
                    match summary {
                        Ok(s) => summary_ui(ui, pal, s),
                        Err(e) => {
                            ui.label(RichText::new(format!("No summary: {e}")).color(pal.dim));
                        }
                    }
                    if let Some((w, gear)) = tuning {
                        tuning_ui(ui, pal, w, gear.as_deref());
                    }
                    for line in &self.notes {
                        ui.label(RichText::new(line).small().color(pal.dim));
                    }
                    events_ui(ui, pal, &self.events);
                    ui.add_space(10.0);
                    match series {
                        Ok(s) => {
                            charts(ui, pal, s, &mut self.hover);
                            ui.add_space(10.0);
                            grid_ui(ui, pal, s, &mut self.grid_value);
                            track_ui(ui, pal, s);
                        }
                        Err(e) => {
                            ui.label(RichText::new(format!("Nothing to draw: {e}")).color(pal.red));
                        }
                    }
                });
        });
    }
}

/// The events of a recording's text worked out on a thread of their own (ICA-179); the lines come back on the receiver.
fn events_beside(text: String) -> std::sync::mpsc::Receiver<Vec<String>> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(drivelog::events::lines(
            &drivelog::events::find(&text),
            drivelog::events::MOST_LISTED,
        ));
    });
    rx
}

/// The recording's events (ICA-179): the heading line and the rule, then each change; nothing for a recording without
/// state-like values.
fn events_ui(ui: &mut egui::Ui, pal: &theme::Palette, lines: &[String]) {
    let Some((head, rest)) = lines.split_first() else {
        return;
    };
    ui.add_space(10.0);
    ui.label(RichText::new("Events").strong());
    ui.label(RichText::new(head).small().color(pal.dim));
    for l in rest {
        ui.label(RichText::new(l).small());
    }
}

/// The recording's full-throttle stretches (ICA-114): commanded lambda against what each bank's front sensor measured,
/// a stretch leaner than commanded in red; and why the gear by ratio is not charted, when it is not (ICA-119).
fn tuning_ui(ui: &mut egui::Ui, pal: &theme::Palette, w: &wot::Summary, gear: Option<&str>) {
    ui.add_space(10.0);
    ui.label(RichText::new("Full throttle: commanded and measured lambda").strong());
    let speed = |a: f64, b: f64| {
        let (x, unit) = shown("km/h", a);
        format!("{x:.0} to {:.0} {unit}", shown("km/h", b).0)
    };
    for (line, lean) in wot::lines(w, &speed) {
        let r = RichText::new(line);
        ui.label(if lean { r.color(pal.red) } else { r.small() });
    }
    if let Some(why) = gear {
        ui.label(
            RichText::new(format!("Gear by ratio: not worked out: {why}."))
                .small()
                .color(pal.dim),
        );
    }
}

/// A colour from blue (low) through green to red (high) for `x` in 0..1.
fn heat(x: f64) -> Color32 {
    let x = x.clamp(0.0, 1.0) as f32;
    let (r, g, b) = if x < 0.5 {
        (0.0, x * 2.0, 1.0 - x * 2.0)
    } else {
        ((x - 0.5) * 2.0, 1.0 - (x - 0.5) * 2.0, 0.0)
    };
    Color32::from_rgb(
        (60.0 + 180.0 * r) as u8,
        (60.0 + 160.0 * g) as u8,
        (60.0 + 180.0 * b) as u8,
    )
}

/// A value over engine speed and load (drivelog::grid): a tuner's table, each cell coloured by its mean.
fn grid_ui(ui: &mut egui::Ui, pal: &theme::Palette, s: &Series, choice: &mut Option<usize>) {
    let Some(_) = s.find(&["engine speed"]).zip(s.find(&["engine load"])) else {
        return;
    };
    let options: Vec<usize> = (0..s.names.len())
        .filter(|i| {
            let n = s.names[*i].to_lowercase();
            !n.contains("engine speed") && !n.contains("engine load") && !n.starts_with("gps")
        })
        .collect();
    let default = s
        .find(&["short-term fuel trim", "bank 1"])
        .or(s.find(&["timing advance"]))
        .or(options.first().copied());
    let Some(mut col) = choice.or(default) else {
        return;
    };
    ui.label(RichText::new("Over engine speed and load").strong());
    egui::ComboBox::from_id_salt("grid-value")
        .selected_text(format!("{}{}", s.names[col], s.mark(col)))
        .show_ui(ui, |ui| {
            for i in &options {
                ui.selectable_value(&mut col, *i, format!("{}{}", s.names[*i], s.mark(*i)));
            }
        });
    *choice = Some(col);
    let Some(g) = drivelog::grid(s, col) else {
        ui.label(RichText::new("No readings of it with engine speed and load.").color(pal.dim));
        return;
    };
    let cw = ((ui.available_width() - 60.0) / g.rpm.len().max(1) as f32).clamp(28.0, 70.0);
    let ch = 20.0;
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(
            60.0 + cw * g.rpm.len() as f32,
            ch * (g.load.len() + 1) as f32,
        ),
        egui::Sense::hover(),
    );
    let p = ui.painter_at(rect);
    let font = egui::FontId::proportional(10.0);
    let span = (g.max - g.min).max(1e-9);
    for (row, cells) in g.cells.iter().enumerate() {
        // high load at the top, as a table is read
        let y = rect.top() + ch * (g.load.len() - 1 - row) as f32;
        p.text(
            egui::pos2(rect.left() + 2.0, y + ch / 2.0),
            egui::Align2::LEFT_CENTER,
            format!(
                "{:.0}-{:.0} %",
                g.load[row],
                g.load[row] + drivelog::LOAD_STEP
            ),
            font.clone(),
            pal.dim,
        );
        for (c, cell) in cells.iter().enumerate() {
            let r = egui::Rect::from_min_size(
                egui::pos2(rect.left() + 60.0 + cw * c as f32, y),
                egui::vec2(cw - 1.0, ch - 1.0),
            );
            if let Some((m, _)) = cell {
                p.rect_filled(r, 2.0, heat((m - g.min) / span));
                p.text(
                    r.center(),
                    egui::Align2::CENTER_CENTER,
                    format!("{m:.1}"),
                    font.clone(),
                    Color32::BLACK,
                );
            }
        }
    }
    for (c, lo) in g.rpm.iter().enumerate() {
        p.text(
            egui::pos2(
                rect.left() + 60.0 + cw * (c as f32 + 0.5),
                rect.bottom() - ch / 2.0,
            ),
            egui::Align2::CENTER_CENTER,
            format!("{:.0}", lo),
            font.clone(),
            pal.dim,
        );
    }
    ui.label(RichText::new(format!("Columns: engine speed from each rpm shown ({:.0} wide); rows: engine load. Each cell is the mean of its readings.", drivelog::RPM_STEP)).small().color(pal.dim));
    ui.add_space(10.0);
}

/// The drive's GPS track (recorded with GPS: drivelog::track), coloured by GPS speed. No map is fetched: the shape only.
fn track_ui(ui: &mut egui::Ui, pal: &theme::Palette, s: &Series) {
    let Some(t) = drivelog::track(s) else { return };
    ui.label(RichText::new("The drive's track (GPS)").strong());
    let (w, h) = (
        t.iter().map(|p| p.0).fold(0.0, f64::max).max(1.0),
        t.iter().map(|p| p.1).fold(0.0, f64::max).max(1.0),
    );
    let size = egui::vec2(ui.available_width().min(520.0), 260.0);
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    let p = ui.painter_at(rect);
    p.rect_stroke(
        rect,
        4.0,
        egui::Stroke::new(1.0, pal.dim),
        egui::StrokeKind::Inside,
    );
    let scale = ((size.x as f64 - 20.0) / w).min((size.y as f64 - 20.0) / h);
    let at = |x: f64, y: f64| {
        egui::pos2(
            rect.left() + 10.0 + (x * scale) as f32,
            rect.bottom() - 10.0 - (y * scale) as f32,
        )
    };
    let top = t.iter().filter_map(|p| p.2).fold(1.0, f64::max);
    for pair in t.windows(2) {
        let col = pair[1].2.map(|v| heat(v / top)).unwrap_or(pal.dim);
        p.line_segment(
            [at(pair[0].0, pair[0].1), at(pair[1].0, pair[1].1)],
            egui::Stroke::new(2.5, col),
        );
    }
    ui.label(RichText::new(format!("{:.1} km across, {:.1} km north to south; blue slow, red fast (top {top:.0} km/h). The positions stay in this file.", w / 1000.0, h / 1000.0)).small().color(pal.dim));
}

fn summary_ui(ui: &mut egui::Ui, pal: &theme::Palette, s: &Summary) {
    let mut line = format!(
        "{} readings over {}",
        s.readings,
        icarus_obd::drivelog::how_long(s.seconds)
    );
    if let Some(k) = s.top_kmh {
        line.push_str(&format!(", top {k:.0} km/h ({:.0} mph)", k * 0.621371));
    }
    if let Some((lo, hi)) = s.coolant_c {
        line.push_str(&format!(
            ", coolant {lo:.0}-{hi:.0} °C ({:.0}-{:.0} °F)",
            lo * 1.8 + 32.0,
            hi * 1.8 + 32.0
        ));
    }
    if let Some((lo, hi)) = s.volts {
        line.push_str(&format!(", {lo:.2}-{hi:.2} V"));
    }
    ui.label(RichText::new(line).color(pal.dim));
    ui.add_space(6.0);
    if !s.trims {
        ui.label(
            RichText::new("No fuel trim columns in this recording: its trims are not summarized.")
                .color(pal.dim),
        );
        trip_ui(ui, s);
        return;
    }
    let pct = |v: Option<f64>| {
        v.map(|x| format!("{x:+.1} %"))
            .unwrap_or_else(|| "-".into())
    };
    let v = |v: Option<f64>| v.map(|x| format!("{x:.2} V")).unwrap_or_else(|| "-".into());
    egui::Grid::new("log-bands")
        .striped(true)
        .spacing([18.0, 6.0])
        .show(ui, |ui| {
            for h in [
                "Fuel trims",
                "Readings",
                "Bank 1",
                "Bank 2",
                "Bank 1 - bank 2",
                "Rear O2 bank 1",
                "Rear O2 bank 2",
            ] {
                ui.label(RichText::new(h).strong());
            }
            ui.end_row();
            for b in &s.bands {
                ui.label(b.name);
                ui.label(b.readings.to_string());
                ui.label(pct(b.bank1));
                ui.label(pct(b.bank2));
                ui.label(pct(b.bank1.zip(b.bank2).map(|(a, c)| a - c)));
                ui.label(v(b.o2_1));
                ui.label(v(b.o2_2));
                ui.end_row();
            }
        });
    if s.warming > 0 {
        ui.label(
            RichText::new(format!(
                "Warming up: {} readings, left out of the trims (the engine runs richer on purpose until it is warm).",
                s.warming
            ))
            .small()
            .color(pal.dim),
        );
    }
    if s.fuel_cut > 0 {
        ui.label(
            RichText::new(format!(
                "Fuel cut while coasting: {} readings, left out of the trims (commanded lambda can read well below 1 there; that is not running rich).",
                s.fuel_cut
            ))
            .small()
            .color(pal.dim),
        );
    }
    ui.label(
        RichText::new(format!(
            "Long-term trims from start to end: bank 1 {} to {}, bank 2 {} to {}. Timing drops under load: {} at the rev limiter or a shift, {} others.",
            pct(s.ltft_start.0),
            pct(s.ltft_end.0),
            pct(s.ltft_start.1),
            pct(s.ltft_end.1),
            s.limiter_or_shift,
            s.other_drops
        ))
        .small()
        .color(pal.dim),
    );
    trip_ui(ui, s);
}

/// The trip figures (ICA-181), each line saying what is an estimate and what it rests on.
fn trip_ui(ui: &mut egui::Ui, s: &Summary) {
    if let Some(t) = &s.trip {
        ui.add_space(10.0);
        ui.label(RichText::new("Trip (estimates)").strong());
        for l in drivelog::trip::lines(t) {
            ui.label(RichText::new(l).small());
        }
    }
    // acceleration and braking times (ICA-121): the best and the last of each, with the rows a second behind each
    if let Some(r) = &s.runs {
        ui.add_space(10.0);
        ui.label(RichText::new("Acceleration and braking times").strong());
        for l in drivelog::runs::lines(r) {
            ui.label(RichText::new(l).small());
        }
    }
}

/// The colours of the lines in one chart, in order.
fn colors(pal: &theme::Palette) -> [Color32; 4] {
    [
        pal.accent,
        Color32::from_rgb(236, 152, 64),
        pal.green,
        Color32::from_rgb(90, 160, 236),
    ]
}

/// The charts, top to bottom: (title, the columns by the words in their names, a zero line). A chart shows only the
/// columns a recording has; one with none of them is left out.
const CHARTS: &[(&str, &[&[&str]], bool)] = &[
    (
        "Fuel trims",
        &[
            &["short-term", "bank 1"],
            &["long-term", "bank 1"],
            &["short-term", "bank 2"],
            &["long-term", "bank 2"],
        ],
        true,
    ),
    (
        "Air/fuel: aimed for, and measured by each bank's front sensor",
        &[
            &["commanded lambda"],
            &["wide-band", "bank 1"],
            &["wide-band", "bank 2"],
        ],
        false,
    ),
    ("Engine speed", &[&["engine speed"]], false),
    ("Speed", &[&["vehicle speed"]], false),
    (
        "Pedal and throttle",
        &[
            &["accelerator pedal"],
            &["throttle position"],
            &["commanded throttle"],
        ],
        false,
    ),
    // worked out from the recording's own values (ICA-119, icarus-obd's `derived`)
    (
        "AFR (lambda x 14.7; E10 is chemically correct near 14.1): aimed for, and measured",
        &[&["afr", "commanded"], &["afr", "bank 1"], &["afr", "bank 2"]],
        false,
    ),
    (
        "Total fuel trim (short + long term)",
        &[&["total fuel trim, bank 1"], &["total fuel trim, bank 2"]],
        true,
    ),
    (
        "Vacuum in the manifold (outside air less manifold pressure)",
        &[&["manifold vacuum"]],
        true,
    ),
    (
        "Gear: as the transmission reports it, and by ratio (held 3 rows; a steady slip can read as the gear below)",
        &[&["gear in use (as the transmission"], &["gear by ratio"]],
        false,
    ),
    ("Load", &[&["engine load"], &["absolute load"]], false),
    ("Timing", &[&["timing advance"]], false),
    ("Air flow", &[&["mass air flow"]], false),
    (
        "Rear oxygen sensors",
        &[
            &["o2 sensor", "bank 1 sensor 2"],
            &["o2 sensor", "bank 2 sensor 2"],
        ],
        false,
    ),
    (
        "Temperatures",
        &[
            &["coolant"],
            &["intake air"],
            &["ambient"],
            &["oil temperature"],
        ],
        false,
    ),
    (
        "Catalysts",
        &[
            &["catalyst", "bank 1 sensor 1"],
            &["catalyst", "bank 2 sensor 1"],
        ],
        false,
    ),
    (
        "Manifold and outside air pressure",
        &[&["intake manifold pressure"], &["barometric pressure"]],
        false,
    ),
    ("Fuel rail pressure", &[&["fuel rail"]], false),
    (
        "Engine torque",
        &[&["demand torque"], &["actual engine torque"]],
        false,
    ),
    ("Fuel used", &[&["fuel rate"]], false),
    ("Battery and charging", &[&["module voltage"]], false),
    ("Fuel level", &[&["fuel level"]], false),
];

/// A chart's unit in its title, from its first column's: "psi absolute" when every column in it is an absolute pressure
/// (manifold, barometric: ICA-224), so the manifold's 5 psi does not read as boost. Recordings keep kPa in their
/// headers, old ones and new alike; the column is known by its name.
fn chart_unit(u: crate::levels::Units, s: &Series, idx: &[usize]) -> String {
    let unit = idx.first().map_or("", |i| unit_of(&s.names[*i]));
    let absolute = !idx.is_empty()
        && idx
            .iter()
            .all(|i| icarus_obd::units::absolute_column(&s.names[*i]));
    icarus_obd::units::unit_label(shown_in(u, unit, 0.0).1, absolute)
}

/// A column's name beside its line: without its unit, a fuel trim's shortened, and marked when the recording says its
/// value was not known to be right on the vehicle (ICA-277).
fn line_name(s: &Series, i: usize) -> String {
    let name = s.names[i].split(" [").next().unwrap_or("");
    name.replace("fuel trim, ", "") + s.mark(i)
}

fn charts(ui: &mut egui::Ui, pal: &theme::Palette, s: &Series, hover: &mut Option<f64>) {
    let (t0, t1) = (s.t[0], *s.t.last().unwrap_or(&s.t[0]));
    let mut new_hover = None;
    for (title, wanted, zero) in CHARTS {
        let idx: Vec<usize> = wanted.iter().filter_map(|w| s.find(w)).collect();
        if idx.is_empty() {
            continue;
        }
        // the title, and each line's name and its value under the pointer
        let unit = unit_of(&s.names[idx[0]]);
        let conv = |v: f64| shown(unit, v).0;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("{title} ({})", chart_unit(units(), s, &idx))).strong());
            for (k, &i) in idx.iter().enumerate() {
                let short = line_name(s, i);
                let at = hover
                    .and_then(|h| value_at(s, i, h))
                    .map(|v| format!(" {:.2}", conv(v)))
                    .unwrap_or_default();
                ui.label(
                    RichText::new(format!("● {short}{at}"))
                        .color(colors(pal)[k % 4])
                        .small(),
                );
            }
        });
        let (rect, resp) =
            ui.allocate_exact_size(vec2(ui.available_width(), 120.0), Sense::hover());
        let p = ui.painter_at(rect);
        p.rect_filled(rect, CornerRadius::same(4), pal.field);
        let vals = idx
            .iter()
            .flat_map(|&i| s.cols[i].iter().flatten().map(|v| conv(*v)));
        let (mut lo, mut hi) = vals.fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| {
            (a.min(v), b.max(v))
        });
        if *zero {
            lo = lo.min(0.0);
            hi = hi.max(0.0);
        }
        if !lo.is_finite() {
            continue;
        }
        let span = if hi > lo { hi - lo } else { 1.0 };
        let x = |t: f64| rect.left() + ((t - t0) / (t1 - t0).max(1e-9)) as f32 * rect.width();
        let y = |v: f64| rect.bottom() - 6.0 - ((v - lo) / span) as f32 * (rect.height() - 12.0);
        if *zero && lo < 0.0 && hi > 0.0 {
            p.line_segment(
                [
                    egui::pos2(rect.left(), y(0.0)),
                    egui::pos2(rect.right(), y(0.0)),
                ],
                Stroke::new(1.0, pal.border),
            );
        }
        for (k, &i) in idx.iter().enumerate() {
            // one line through the values read (a value read in turn is there every few seconds), broken where none came for
            // a while (the adapter dropped, the engine was off)
            let stroke = Stroke::new(1.4, colors(pal)[k % 4]);
            let mut pts: Vec<egui::Pos2> = vec![];
            let mut last = f64::NEG_INFINITY;
            for (t, v) in s.t.iter().zip(&s.cols[i]) {
                let Some(v) = v else { continue };
                if t - last > 30.0 {
                    if pts.len() > 1 {
                        p.add(egui::Shape::line(std::mem::take(&mut pts), stroke));
                    }
                    pts.clear();
                }
                pts.push(egui::pos2(x(*t), y(conv(*v))));
                last = *t;
            }
            match pts.len() {
                0 => {}
                1 => {
                    p.circle_filled(pts[0], 2.0, stroke.color);
                }
                _ => {
                    p.add(egui::Shape::line(pts, stroke));
                }
            }
        }
        p.text(
            rect.left_top() + vec2(4.0, 2.0),
            egui::Align2::LEFT_TOP,
            format!("{hi:.1}"),
            egui::FontId::proportional(10.0),
            pal.dim,
        );
        p.text(
            rect.left_bottom() + vec2(4.0, -2.0),
            egui::Align2::LEFT_BOTTOM,
            format!("{lo:.1}"),
            egui::FontId::proportional(10.0),
            pal.dim,
        );
        if let Some(pos) = resp.hover_pos() {
            new_hover = Some(t0 + ((pos.x - rect.left()) / rect.width()) as f64 * (t1 - t0));
        }
        if let Some(h) = *hover {
            let hx = x(h);
            p.line_segment(
                [egui::pos2(hx, rect.top()), egui::pos2(hx, rect.bottom())],
                Stroke::new(1.0, pal.dim),
            );
        }
        ui.add_space(8.0);
    }
    let minutes = (t1 - t0) / 60.0;
    ui.label(
        RichText::new(match hover {
            Some(h) => format!("{:.1} of {minutes:.1} minutes", (*h - t0) / 60.0),
            None => {
                format!("{minutes:.1} minutes: point at a chart to read every chart at that moment")
            }
        })
        .small()
        .color(pal.dim),
    );
    *hover = new_hover
        .or(*hover)
        .filter(|_| new_hover.is_some() || ui.ui_contains_pointer());
}

/// The value of column `i` at the reading nearest to time `t`.
fn value_at(s: &Series, i: usize, t: f64) -> Option<f64> {
    let k =
        s.t.partition_point(|x| *x < t)
            .min(s.t.len().saturating_sub(1));
    s.cols[i].get(k).copied().flatten()
}

#[cfg(test)]
mod tests {

    /// Freeze frames use this, so they follow the units setting as live values do.
    #[test]
    fn a_value_in_the_chosen_units() {
        use crate::levels::Units;
        assert_eq!(value_text_in(Units::Imperial, "km/h", 72.0, 1), "44.7 mph");
        assert_eq!(value_text_in(Units::Metric, "km/h", 72.0, 1), "72.0 km/h");
        assert_eq!(value_text_in(Units::Imperial, "°C", 90.0, 0), "194 °F");
        assert_eq!(value_text_in(Units::Imperial, "rpm", 800.0, 0), "800 rpm");
    }

    use super::*;

    /// ICA-224: manifold and barometric pressure say "psi absolute" in the window, as the report does; fuel pressure
    /// (gauge) stays psi, and kPa needs no word.
    #[test]
    fn absolute_pressures_say_so_in_the_window() {
        use crate::levels::Units;
        let t = |u, pid, v| pid_value_text_in(u, pid, "kPa", v, 1);
        assert_eq!(t(Units::Imperial, 0x0B, 48.0), "7.0 psi absolute");
        assert_eq!(t(Units::Imperial, 0x33, 101.0), "14.6 psi absolute");
        assert_eq!(t(Units::Imperial, 0x0A, 300.0), "43.5 psi", "gauge");
        assert_eq!(t(Units::Imperial, 0x23, 300.0), "43.5 psi", "gauge rail");
        assert_eq!(t(Units::Metric, 0x0B, 48.0), "48.0 kPa");
        // both units, in each order (the customary unit first, as in the US, or the metric one): exact either way
        assert_eq!(
            text_by(true, true, true, "kPa", 48.0, 1),
            "7.0 psi absolute (48.0 kPa)"
        );
        assert_eq!(
            text_by(false, true, true, "kPa", 48.0, 1),
            "48.0 kPa (7.0 psi absolute)"
        );
        assert_eq!(
            text_by(false, true, false, "kPa", 300.0, 1),
            "300.0 kPa (43.5 psi)",
            "gauge"
        );
        // Both through the window's own path: one of the two orders above, as this system's custom picks
        let both = t(Units::Both, 0x0B, 48.0);
        assert_eq!(both, text_by(us_units(), true, true, "kPa", 48.0, 1));
        // not a pressure: as before
        assert_eq!(
            pid_value_text_in(Units::Imperial, 0x0D, "km/h", 72.0, 1),
            "44.7 mph"
        );
        // the live card's and gauge's unit, and the other one beside it
        assert_eq!(pid_unit_in(Units::Imperial, 0x0B, "kPa"), "psi absolute");
        assert_eq!(pid_unit_in(Units::Imperial, 0x0A, "kPa"), "psi");
        assert_eq!(pid_unit_in(Units::Metric, 0x33, "kPa"), "kPa");
        let r = |x: Option<(f64, String)>| x.map(|(v, u)| ((v * 10.0).round() / 10.0, u));
        assert_eq!(
            r(pid_also_by(false, 0x33, "kPa", 101.0)),
            Some((14.6, "psi absolute".to_string())),
            "metric first: the other is psi, absolute"
        );
        assert_eq!(
            r(pid_also_by(true, 0x33, "kPa", 101.0)),
            Some((101.0, "kPa".to_string())),
            "customary first: the other is kPa"
        );
        assert_eq!(
            r(pid_also_by(false, 0x0A, "kPa", 300.0)),
            Some((43.5, "psi".to_string())),
            "gauge: plain psi"
        );
        assert_eq!(
            pid_also_in(Units::Both, 0x33, "kPa", 101.0),
            pid_also_by(us_units(), 0x33, "kPa", 101.0)
        );
        assert_eq!(pid_also_in(Units::Imperial, 0x33, "kPa", 101.0), None);
    }

    /// The Logs page's chart titles: by the column's name, so a recording made before ICA-224 (headers in kPa, as now)
    /// reads the same.
    #[test]
    fn a_manifold_chart_says_absolute() {
        use crate::levels::Units;
        let text = "time_s,Intake manifold pressure (MAP) [kPa],Barometric pressure [kPa],\
                    Fuel pressure (gauge) [kPa],Fuel rail pressure (absolute) [kPa],Fuel rail pressure [kPa]\n\
                    0.0,48,101,300,5000,5000\n1.0,50,101,300,5000,5000\n";
        let s = drivelog::series(text).unwrap();
        let find = |w: &[&str]| s.find(w).unwrap();
        let map = find(&["intake manifold pressure"]);
        let baro = find(&["barometric"]);
        let fuel = find(&["fuel pressure (gauge)"]);
        let rail_abs = find(&["fuel rail pressure (absolute)"]);
        let rail = s
            .names
            .iter()
            .position(|n| n == "Fuel rail pressure [kPa]")
            .unwrap();
        assert_eq!(
            chart_unit(Units::Imperial, &s, &[map, baro]),
            "psi absolute"
        );
        assert_eq!(chart_unit(Units::Metric, &s, &[map, baro]), "kPa");
        assert_eq!(chart_unit(Units::Imperial, &s, &[fuel]), "psi");
        assert_eq!(chart_unit(Units::Imperial, &s, &[rail_abs]), "psi absolute");
        // a chart mixing an absolute rail pressure and a gauge one says psi; the line's name says absolute
        assert_eq!(chart_unit(Units::Imperial, &s, &[rail_abs, rail]), "psi");
        assert_eq!(chart_unit(Units::Imperial, &s, &[]), "");
        // the new chart finds both columns by its words
        let (_, wanted, _) = CHARTS.iter().find(|c| c.0.starts_with("Manifold")).unwrap();
        let idx: Vec<usize> = wanted.iter().filter_map(|w| s.find(w)).collect();
        assert_eq!(idx, vec![map, baro]);
    }

    #[test]
    fn the_units_chosen_in_the_settings() {
        use crate::levels::Units;
        let r = |x: (f64, &str)| ((x.0 * 10.0).round() / 10.0, x.1.to_string());
        assert_eq!(
            r(shown_in(Units::Imperial, "km/h", 100.0)),
            (62.1, "mph".into())
        );
        assert_eq!(
            r(shown_in(Units::Imperial, "°C", 90.0)),
            (194.0, "°F".into())
        );
        assert_eq!(
            r(shown_in(Units::Imperial, "kPa", 100.0)),
            (14.5, "psi".into())
        );
        assert_eq!(
            r(shown_in(Units::Metric, "km/h", 100.0)),
            (100.0, "km/h".into()),
            "as the vehicle gives it"
        );
        assert_eq!(
            r(shown_in(Units::Imperial, "rpm", 800.0)),
            (800.0, "rpm".into()),
            "a unit with no other"
        );
        // both: one of each, whichever comes first (the system's custom)
        let first = shown_in(Units::Both, "°C", 90.0).1.to_string();
        let second = also_in(Units::Both, "°C", 90.0).unwrap().1.to_string();
        let mut pair = [first, second];
        pair.sort();
        assert_eq!(pair, ["°C".to_string(), "°F".to_string()]);
        assert_eq!(
            also_in(Units::Imperial, "°C", 90.0),
            None,
            "the other unit only with both"
        );
        assert_eq!(also_in(Units::Both, "rpm", 800.0), None);
    }

    #[test]
    fn a_value_under_the_pointer_and_a_unit() {
        let s = Series {
            t: vec![0.0, 1.0, 2.0],
            names: vec!["a".into()],
            cols: vec![vec![Some(1.0), None, Some(3.0)]],
            ..Default::default()
        };
        assert_eq!(value_at(&s, 0, 1.9), Some(3.0));
        assert_eq!(value_at(&s, 0, 0.4), None);
        assert_eq!(unit_of("Vehicle speed [km/h]"), "km/h");
    }

    /// ICA-277: a chart's line says when its value was not known to be right on the vehicle.
    #[test]
    fn a_line_says_when_its_value_is_unverified() {
        let s = Series {
            names: vec![
                "Short-term fuel trim, bank 1 [%]".into(),
                "Engine oil temperature (700 22 1F01) [°C]".into(),
            ],
            unverified: vec!["Engine oil temperature (700 22 1F01) [°C]".into()],
            ..Default::default()
        };
        assert_eq!(line_name(&s, 0), "Short-term bank 1");
        assert_eq!(
            line_name(&s, 1),
            "Engine oil temperature (700 22 1F01) (unverified)"
        );
    }

    /// ICA-113's done: the Logs page lists the drives under the calibration each ran, newest calibration first, the
    /// drives naming none under a heading of their own; a folder of drives that name none is listed as before.
    #[test]
    fn the_page_groups_drives_by_calibration() {
        let dir = icarus_obd::TestDir::new("app-logs-calibration");
        let drive = |name: &str, cvn: Option<&str>| {
            let cal = cvn
                .map(|c| format!("# calibration: 7E8 MADE-UP-CAL (CVN {c})\n"))
                .unwrap_or_default();
            let p = dir.join(name);
            std::fs::write(
                &p,
                format!("# adapter: made up\n{cal}time_s,\"Engine speed [rpm]\"\n0,800\n"),
            )
            .unwrap();
            p
        };
        // newest first, as the page lists them
        let list = vec![
            drive("drive-5.csv", Some("BBBB0000")),
            drive("drive-4.csv", Some("BBBB0000")),
            drive("drive-3.csv", None),
            drive("drive-2.csv", Some("AAAA0000")),
            drive("drive-1.csv", Some("AAAA0000")),
        ];
        let mut cache = HashMap::new();
        let groups = by_calibration(&list, &mut cache);
        let shown: Vec<(Option<String>, Vec<String>)> = sections(&list, &groups)
            .into_iter()
            .map(|(h, d)| (h, d.iter().map(|p| file_name_of(p)).collect()))
            .collect();
        assert_eq!(
            shown,
            [
                (
                    Some("Calibration MADE-UP-CAL (CVN BBBB0000)".to_string()),
                    vec!["drive-5.csv".to_string(), "drive-4.csv".to_string()]
                ),
                (
                    Some("Calibration not recorded".to_string()),
                    vec!["drive-3.csv".to_string()]
                ),
                (
                    Some("Calibration MADE-UP-CAL (CVN AAAA0000)".to_string()),
                    vec!["drive-2.csv".to_string(), "drive-1.csv".to_string()]
                ),
            ]
        );
        // each file's first lines were read once: gone from the disk, the page still knows them
        assert_eq!(cache.len(), 5);
        std::fs::remove_file(&list[0]).unwrap();
        assert_eq!(by_calibration(&list, &mut cache), groups);
        // a recording no longer listed is forgotten
        by_calibration(&list[1..], &mut cache);
        assert_eq!(cache.len(), 4);
        // drives that name no calibration: one list, no headings
        let plain = vec![drive("old-2.csv", None), drive("old-1.csv", None)];
        let groups = by_calibration(&plain, &mut HashMap::new());
        assert!(groups.is_empty());
        assert_eq!(sections(&plain, &groups), [(None, plain.clone())]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ICA-264: the Observed maps view colors a map's medians only (never its heading, row labels or blank thin cells),
    /// and says what it left out.
    #[test]
    fn the_observed_view_colors_medians_and_says_what_it_left_out() {
        let mut text = String::from(
            "time_s,\"Engine speed [rpm]\",\"Engine load [%]\",\"Timing advance [° before TDC]\",\
             \"Coolant temperature [°C]\"\n",
        );
        for i in 0..24 {
            // 12 rows at 2,100 rpm and 35 %, timing 20; 12 at 3,000 rpm and 55 %, timing 30; 3 more, thin
            let (rpm, load, timing) = if i < 12 {
                (2100, 35, 20)
            } else {
                (3000, 55, 30)
            };
            text.push_str(&format!("{:.1},{rpm},{load},{timing},90\n", i as f64 * 0.5));
        }
        for i in 0..3 {
            text.push_str(&format!("{:.1},4200,75,35,90\n", 12.0 + i as f64 * 0.5));
        }
        let files =
            vec![
                observed::reduce(&observed::Input::as_read("made-up.csv", text, "made up"))
                    .unwrap(),
            ];
        let (o, left) = tables_of(&files, &["gone.csv".into()], None, false).unwrap();
        assert_eq!(left, ["Skipped, not readable or with no rows: gone.csv."]);
        // by blend, from the same files: none names one, and that is said
        let by_fuel = tables_of(&files, &[], None, true).unwrap_err();
        assert!(
            by_fuel.contains("needs drives with a known blend"),
            "{by_fuel}"
        );
        let sec = o.map_section(&o.maps[0]);
        assert_eq!(
            grid_numbers(&sec.tables[0]),
            [30.0, 20.0],
            "high load first"
        );
        assert!(
            grid_numbers(&sec.tables[1]).is_empty(),
            "the readings are not colored"
        );
        assert_eq!(
            observed_left_out(
                &["a.csv".into()],
                &["b.csv".into()],
                Some("1 recording of other vehicles left out")
            ),
            [
                "Left out, their blend not known: a.csv.",
                "Skipped, not readable or with no rows: b.csv.",
                "Note: 1 recording of other vehicles left out."
            ]
        );
        assert!(observed_left_out(&[], &[], None).is_empty());
    }

    /// ICA-264 review: a scan's result is taken only for the vehicle shown now, and a scan whose thread ended without one
    /// (it panicked) says it failed instead of leaving "Reading the recordings..." up for good.
    #[test]
    fn a_scan_is_taken_for_the_vehicle_shown_and_a_failed_one_says_so() {
        type Working = Option<(u8, std::sync::mpsc::Receiver<Result<&'static str, String>>)>;
        // still reading: nothing yet, and it is kept
        let (tx, rx) = std::sync::mpsc::channel();
        let mut w: Working = Some((1, rx));
        assert_eq!(take_finished(&mut w, &1), None);
        assert!(w.is_some());
        // done, for the vehicle shown
        tx.send(Ok("tables")).unwrap();
        assert_eq!(take_finished(&mut w, &1), Some(Ok("tables")));
        assert!(w.is_none());
        // done, for another vehicle than the one shown now: let go
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(Ok("another's")).unwrap();
        let mut w: Working = Some((2, rx));
        assert_eq!(take_finished(&mut w, &1), None);
        assert!(w.is_none());
        // the thread ended with nothing sent
        let (tx, rx) = std::sync::mpsc::channel::<Result<&'static str, String>>();
        drop(tx);
        let mut w: Working = Some((1, rx));
        let failed = take_finished(&mut w, &1).unwrap().unwrap_err();
        assert!(failed.contains("reading the recordings failed"), "{failed}");
        assert!(w.is_none());
    }

    /// ICA-264 review: a newer scan stops an older one between files (the generation counted up).
    #[test]
    fn a_newer_scan_stops_the_older_one() {
        use std::sync::atomic::{AtomicU64, Ordering};
        let generation = std::sync::Arc::new(AtomicU64::new(0));
        let mine = generation.fetch_add(1, Ordering::SeqCst) + 1;
        let stop = || generation.load(Ordering::SeqCst) != mine;
        assert!(!stop());
        let _newer = scan_beside(Some(PathBuf::from("/nonexistent-vehicle")), &generation);
        assert!(stop(), "the older scan sees the newer one and stops");
    }

    #[test]
    fn recordings_are_compared_in_the_order_picked() {
        let (a, b, c) = (
            PathBuf::from("a.csv"),
            PathBuf::from("b.csv"),
            PathBuf::from("c.csv"),
        );
        let mut picked = vec![];
        pick(&mut picked, &b, true);
        pick(&mut picked, &a, true);
        pick(&mut picked, &c, true);
        assert_eq!(
            picked,
            [b.clone(), a.clone(), c.clone()],
            "the first picked is the one measured against"
        );
        pick(&mut picked, &a, false);
        pick(&mut picked, &b, true);
        assert_eq!(picked, [c, b], "picked again goes last");
        assert_eq!(
            file_name_of(std::path::Path::new("/x/drive.csv")),
            "drive.csv"
        );
    }
}
