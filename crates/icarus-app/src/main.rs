//! Icarus's window: the vehicle (adapter, identity, check-engine light, monitors, codes), its modules (identity and codes,
//! as dealer tools show them), live values with graphs, actuator tests, module settings, learning from another tool, the
//! bus, and maps from an image and a definition (with what a tune changed). Yggdrasil's look (yggdrasil-ui).

// a released window on Windows opens no console beside it
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod autoconn;
mod cards;
mod channels;
mod codecheck;
mod confirm;
mod conn;
mod connlog;
mod crank;
mod devices;
mod dyno;
mod findings;
mod fuel;
mod gauges;
mod levels;
mod listen;
mod logs;
mod maintenance;
mod maps;
mod scout;
mod sigplot;
mod single;
mod tasks;
mod worker;

use crank::CrankCard;
use eframe::egui::{self, vec2, Color32, CornerRadius, Margin, RichText, Sense, Stroke};
use icarus_core::def::Kind;
use icarus_obd::garage::{self, Described};
use icarus_obd::j1979;
use icarus_obd::uds::Dialect;
use icarus_obd::vehicles::Profile;
use icarus_obd::{dtc, lookup};
use maps::{Maps, View};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::mpsc::{channel, Receiver, Sender};
use worker::{Cmd, Event, Info, ModuleView};
use yggdrasil_ui::{chrome, theme};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Vehicle,
    Modules,
    Live,
    /// Big readouts for the trail (ICA-27).
    Gauges,
    Tests,
    Settings,
    Learn,
    Bus,
    Maps,
    /// Live cards beside the map in use (ICA-279).
    Tuning,
    /// The common jobs, one at a time (ICA-144).
    Tasks,
    Garage,
    Tools,
    Logs,
    /// The window's own settings (its levels), behind the gear.
    App,
}

/// The level a page needs (ICA-74): Basic for diagnosis and analysis, Advanced for controlling modules, Tuning for maps.
fn need(p: Page) -> levels::Need {
    use levels::Need;
    match p {
        Page::Vehicle
        | Page::Modules
        | Page::Live
        | Page::Gauges
        | Page::Logs
        | Page::Garage
        | Page::Tools
        | Page::App => Need::Basic,
        Page::Tests | Page::Settings | Page::Learn | Page::Bus => Need::Advanced,
        Page::Maps | Page::Tuning | Page::Tasks => Need::Tuning,
    }
}

const PAGES: [(Page, &str); 14] = [
    (Page::Vehicle, "Vehicle"),
    (Page::Modules, "Modules"),
    (Page::Live, "Live data"),
    (Page::Gauges, "Trail gauges"),
    (Page::Logs, "Logs"),
    (Page::Tests, "Tests"),
    (Page::Settings, "Module settings"),
    (Page::Learn, "Learning"),
    (Page::Bus, "Bus"),
    (Page::Tasks, "Tasks"),
    (Page::Tuning, "Tuning"),
    (Page::Maps, "Maps"),
    (Page::Garage, "Garage"),
    (Page::Tools, "Tools"),
];

/// Answers from the NHTSA thread.
enum Bg {
    /// Boxed: a decode is far larger than the other answers.
    Vin(Result<Box<icarus_obd::nhtsa::VinDecode>, String>),
    Recalls(Result<Vec<icarus_obd::nhtsa::Recall>, String>),
    /// The repository whose set was kept from OBDb (ICA-298).
    Obdb(Result<String, String>),
    /// Sarina's answer about a learning session.
    Sarina(Result<String, String>),
    /// What a GPS receiver said over some seconds, and for a listening source where it was at the end (ICA-242).
    /// Boxed: a fix is far larger than the other answers.
    Gps(
        Box<Result<icarus_obd::gps::Fix, String>>,
        f64,
        Option<String>,
    ),
    /// Check my setup's report (ICA-216).
    Setup(Box<icarus_obd::doctor::Report>),
}

/// Gets the set for a make and model from OBDb and keeps its file (`obdb_get`): the repository it came from.
fn get_obdb(make: &str, model: Option<&str>) -> Result<String, String> {
    use icarus_obd::obdb_get;
    let dir = obdb_get::dir().ok_or("no home folder")?;
    let found = obdb_get::find(make, model, true, &obdb_get::fetch)?;
    obdb_get::keep(&dir, &found)?;
    Ok(found.repo)
}

/// What a clear removes the codes from: None = every OBD-II module, Some = one module (tx, rx, dialect).
type ClearTarget = Option<(u16, u16, Dialect)>;

#[derive(PartialEq, Eq)]
enum Link {
    Off,
    Busy,
    On,
}

/// The bus's load, frame rate and, where the interface tells them, its state and error counters (ICA-248).
fn bus_health(b: &worker::BusView) -> String {
    let mut parts = vec![match (b.load, b.bitrate) {
        (Some(l), Some(r)) => format!("Bus load up to {l:.1}% at {} kbit/s", r / 1000),
        _ => "Bus load unknown (the bit rate is not known)".to_string(),
    }];
    parts.push(format!("{:.0} frames a second", b.fps));
    if let Some(l) = &b.link {
        let w = l.words();
        if !w.is_empty() {
            parts.push(w);
        }
    }
    parts.join("; ")
}

/// What the profile calls a bus ID: the names are of 11-bit IDs and of 29-bit ones above 0x7FF, so a 29-bit ID of 0x7FF or
/// below (a different message from the 11-bit one of the same number, ICA-251) has none.
fn bus_name(names: &std::collections::BTreeMap<u32, String>, id: u32, ext: bool) -> &str {
    if ext && id <= 0x7FF {
        return "";
    }
    names.get(&id).map(String::as_str).unwrap_or("")
}

/// The Bus page's signals cell for one ID (ICA-88): the message's name and what the DBC names in its last bytes; "" for
/// an ID the DBC does not name.
fn dbc_cell(d: &icarus_core::dbc::Dbc, id: u32, ext: bool, data: &[u8]) -> String {
    d.line(id, ext, data).unwrap_or_default()
}

/// What to do at start (command line): `--connect` (the adapter from ICARUS_ADAPTER, or `--adapter A`), `--page NAME`,
/// `--scan` and `--live` once connected, `--maps DEF.xdf|.a2l IMAGE.bin [SECOND.bin]`, `--learn` (a learning watch once
/// connected; `--mark TEXT` marks at its start and `--learn-seconds N` stops it, for demonstrations and screenshots),
/// `--gps SOURCE` (the Tools page's GPS source, listened to at start).
#[derive(Default)]
struct Start {
    connect: bool,
    adapter: Option<String>,
    page: Option<Page>,
    scan: bool,
    /// `--module-data`: read each module's own values once connected.
    module_data: bool,
    live: bool,
    /// `--gauges`: read the trail gauges once connected.
    gauges: bool,
    /// `--record`: record a drive (every value the vehicle offers) once connected.
    record: bool,
    bus: bool,
    learn: bool,
    mark: Option<String>,
    learn_secs: Option<f64>,
    maps: Option<(String, String, String)>,
    /// `--map NAME`: the map to show first (with `--cell R,C`, that cell chosen for editing).
    map: Option<String>,
    cell: Option<(usize, usize)>,
    /// `--view cells|2d|3d`: how the Maps page shows a table at start.
    view: Option<View>,
    gps: Option<String>,
}

impl Start {
    fn parse(a: &[String]) -> Result<Start, String> {
        let mut s = Start::default();
        let mut i = 0;
        while i < a.len() {
            match a[i].as_str() {
                "--connect" => s.connect = true,
                // the session floor (ICA-192) is taken from the whole line before it is read here (`take_floor`)
                icarus_obd::lock::SESSION_FLAG => {}
                // a guest session (ICA-172) is taken from the whole line too (`take_guest`), and is read-only
                icarus_obd::guest::FLAG => {}
                "--scan" => s.scan = true,
                "--module-data" => s.module_data = true,
                "--live" => s.live = true,
                "--gauges" => s.gauges = true,
                "--record" => s.record = true,
                "--bus" => s.bus = true,
                "--learn" => s.learn = true,
                "--mark" => {
                    i += 1;
                    s.mark = Some(a.get(i).ok_or("--mark needs a text")?.clone());
                }
                "--learn-seconds" => {
                    i += 1;
                    s.learn_secs = Some(
                        a.get(i)
                            .and_then(|v| v.parse().ok())
                            .ok_or("--learn-seconds needs a number")?,
                    );
                }
                "--gps" => {
                    i += 1;
                    s.gps = Some(a.get(i).ok_or("--gps needs a source")?.clone());
                }
                "--adapter" => {
                    i += 1;
                    s.adapter = Some(a.get(i).ok_or("--adapter needs a value")?.clone());
                }
                "--page" => {
                    i += 1;
                    let want = a.get(i).ok_or("--page needs a name")?.to_lowercase();
                    // "settings" is the window's own (the gear); a module's settings are "module settings"
                    s.page = Some(if want == "settings" {
                        Page::App
                    } else {
                        PAGES
                            .iter()
                            .find(|p| p.1.to_lowercase().starts_with(&want))
                            .ok_or(format!("no page {want}"))?
                            .0
                    });
                }
                "--maps" => {
                    let d = a
                        .get(i + 1)
                        .ok_or("--maps needs a definition and an image")?
                        .clone();
                    let b = a.get(i + 2).ok_or("--maps needs an image too")?.clone();
                    let c = a.get(i + 3).filter(|x| !x.starts_with("--")).cloned();
                    i += if c.is_some() { 3 } else { 2 };
                    s.maps = Some((d, b, c.unwrap_or_default()));
                }
                "--view" => {
                    i += 1;
                    s.view = Some(match a.get(i).map(|v| v.to_lowercase()).as_deref() {
                        Some("cells") => View::Cells,
                        Some("2d") => View::Graph,
                        Some("3d") => View::Surface,
                        _ => return Err("--view is cells, 2d or 3d".into()),
                    });
                }
                "--map" => {
                    i += 1;
                    s.map = Some(a.get(i).ok_or("--map needs a name")?.clone());
                }
                "--cell" => {
                    i += 1;
                    let v = a.get(i).ok_or("--cell needs ROW,COLUMN")?;
                    let (r, c) = v.split_once(',').ok_or("--cell is ROW,COLUMN (from 0)")?;
                    s.cell = Some((
                        r.trim().parse().map_err(|_| "--cell is ROW,COLUMN")?,
                        c.trim().parse().map_err(|_| "--cell is ROW,COLUMN")?,
                    ));
                }
                other => return Err(format!("unknown option {other}")),
            }
            i += 1;
        }
        Ok(s)
    }
}

/// Whether a start's line asks for the session floor (ICA-192), held at once through `hold` when it does: `--read-only`
/// anywhere on it (where an option took it as its value too, and beside an option this window does not know), or
/// ICARUS_READ_ONLY in this start's environment (`env_on`). It does not wait for the line to be read, so a line that
/// does not parse cannot lose it. `--guest` (ICA-172) asks for it too: a guest session is read-only.
fn take_floor(args: &[String], env_on: bool, hold: &dyn Fn()) -> bool {
    let asked = env_on
        || args.iter().any(|a| a == icarus_obd::lock::SESSION_FLAG)
        || icarus_obd::guest::asked(args);
    if asked {
        hold();
    }
    asked
}

/// A start's line that asks for a guest session (ICA-172: `--guest` anywhere on it) makes this run one, for good; like
/// the floor, before the line is read.
fn take_guest(args: &[String]) -> bool {
    let asked = icarus_obd::guest::asked(args);
    if asked {
        icarus_obd::guest::hold();
    }
    asked
}

/// A start's line, read: what the window does at start, the line a window already open is handed, and whether the session
/// floor was asked for.
struct Begun {
    start: Start,
    hand: Vec<String>,
    read_only: bool,
}

/// Reads a start's line: the session floor first (`take_floor`, through `hold`), then the options (a line that does not
/// parse is said by this start, never handed to an open window to be dropped there). ICARUS_READ_ONLY is said as
/// `--read-only` on the line handed over, so the window already open takes it with the rest.
fn begin(mut args: Vec<String>, env_on: bool, hold: &dyn Fn()) -> Result<Begun, String> {
    let read_only = take_floor(&args, env_on, hold);
    let start = Start::parse(&args)?;
    if read_only && !args.iter().any(|a| a == icarus_obd::lock::SESSION_FLAG) {
        args.push(icarus_obd::lock::SESSION_FLAG.into());
    }
    Ok(Begun {
        start,
        hand: args,
        read_only,
    })
}

/// Beside the Guest switch (ICA-172): what it does, that it is the whole window's and not one vehicle's, and how to be a
/// guest from the first connection.
const GUEST_LABEL: &str =
    "a friend's vehicle: nothing on it is changed, and while Guest is on nothing is saved for any \
     vehicle, mine included. To be a guest from the first connection: icarus-app --guest";

/// The Guest switch's hover text: the same in full, and what it does not reach.
const GUEST_HOVER: &str = "While Guest is on, nothing is saved for any vehicle, mine included (no folder, history, \
     recording, log or name; a report is shown), and nothing is cleared, tested or changed. It covers this window only: \
     the icarus-record service, an icarus mcp started without --guest and an icarus command in a terminal keep what they \
     always keep. The window connects to the adapter it used last by itself when it starts, before this can be ticked: \
     for a friend's vehicle, start it with icarus-app --guest.";

/// A later start's line handed to this open window that asks for a guest session (ICA-172): the window is one for the
/// rest of its run, and the action log gets its line now, since no connection may follow to write it (the vehicle may be
/// connected already). Once: a window that is a guest already says nothing more.
fn handed_guest(args: &[String]) -> bool {
    let was = icarus_obd::guest::held();
    let asked = take_guest(args);
    if asked && !was {
        icarus_obd::audit::guest_session("the open window was handed --guest");
    }
    asked
}

/// Whether a port may be opened by itself (`devices::may_open_by_itself`, or a test's own), and why not.
type Gate = Box<dyn Fn(&str) -> Result<(), String>>;

/// Why the window does not connect to a real adapter while `icarus record` records (the recording lock is held).
const RECORDING_ELSEWHERE: &str =
    "A drive is being recorded in the background (icarus record): the window connects when it ends";

/// What `connect_to` is told for a try again of the adapter a round starts with: said by its outcome alone.
const AGAIN: &str = "trying again";

/// What the paired Bluetooth adapters are being asked whether they answer for (ICA-233): to take one in the place of
/// the adapter that did not answer (it, and why), or to go back to the remembered one.
enum Probing {
    Others(String, String),
    Back(String),
}

/// The connection log's lines the window shows (Settings; ICA-233).
const CONN_LINES: usize = 10;

/// The paired Bluetooth adapters are asked whether they answer at most this often (ICA-233): not on every try of an
/// adapter that sleeps.
const PROBE_AGAIN: std::time::Duration = std::time::Duration::from_secs(60);

/// Several adapters are there and none is chosen (ICA-233): the person picks one.
fn choose_words(several: &[autoconn::Candidate]) -> String {
    format!(
        "{} adapters are plugged in ({}): choose one in the adapter list (beside Settings).",
        several.len(),
        several
            .iter()
            .map(|c| c.label.as_str())
            .collect::<Vec<_>>()
            .join("; ")
    )
}

/// What the window talks through: the worker's two ends, what later starts hand over (single.rs), the adapter chosen
/// with whether to connect to it by itself (autoconn.rs), and the scout that sees the adapters plugged in and paired
/// (scout.rs).
struct Wires {
    tx: Sender<Cmd>,
    rx: Receiver<Event>,
    handed: Receiver<Vec<String>>,
    chosen: autoconn::Chosen,
    scout: scout::Scout,
    gate: Gate,
}

struct App {
    start: Start,
    /// The name being typed for this vehicle (garage), and whether to save it.
    name_edit: String,
    /// A report with every module's codes too.
    report_all: bool,
    last_report: Option<String>,
    /// The Guest switch as last set (ICA-172; the worker answers with what holds), and a guest session's report, shown.
    guest: bool,
    shown_report: Option<String>,
    /// What turning Guest on has to say (ICA-172): a listening capture it stopped, a vehicle's folder kept before it.
    guest_note: String,
    /// The folder of the vehicle connected last outside a guest session in this run: kept before Guest could be on.
    kept_before: Option<std::path::PathBuf>,
    /// The battery as measured when a confirmation was asked (ICA-111; None: not measured, or not yet).
    battery_now: Option<f64>,
    /// Each module's own values as last read (Modules page), and whether a reading is under way.
    module_data: Option<Result<icarus_obd::vehicledata::VehicleValues, String>>,
    reading_data: bool,
    /// Actuator tests: the percent chosen per test, the one held now, the last thing said, the watched value.
    test_values: HashMap<String, f64>,
    holding: Option<String>,
    /// After a test stopped by itself while the button was still held: the button must be let go before any test starts.
    release_needed: bool,
    test_note: String,
    test_reading: Option<f64>,
    /// The clear, service routine and setting change waiting for the person's yes, each tied to the connection it was asked
    /// on and closed when that one ends (ICA-105).
    confirms: confirm::Confirms,
    /// What Icarus found in a drive, to be named (ICA-73).
    findings: findings::Findings,
    selftests: Option<Vec<icarus_obd::mode06::TestResult>>,
    /// The misfire summary the last scan ended with (ICA-175): Scan my vehicle shows it under the codes.
    misfire: Option<icarus_obd::misfire::Summary>,
    /// The last health check (ICA-214), and whether one is under way.
    health: Option<Result<icarus_obd::health::Health, String>>,
    /// The EGR card on Live data (ICA-96): the last diagnosis, and whether one is being read.
    egr: Option<Result<icarus_obd::egr::Check, String>>,
    reading_egr: bool,
    /// The Tasks home (ICA-144).
    tasks: tasks::TasksPage,
    /// The connected vehicle's calibration IDs, read from its folder once per connection (`ecu_ids`), not every frame.
    ecu_ids_kept: Option<Vec<String>>,
    checking_health: bool,
    /// Check my setup's last report (ICA-216, Settings), and whether one is under way.
    setup: Option<icarus_obd::doctor::Report>,
    checking_setup: bool,
    /// The bench make named for this session (ICA-222; empty: from the VIN alone), and the profiles' names to pick from.
    bench_make: String,
    make_ids: Vec<String>,
    battery_agm: bool,
    /// NHTSA lookups run on their own thread; answers come back here.
    bg_tx: Sender<Bg>,
    bg_rx: Receiver<Bg>,
    nhtsa: Option<icarus_obd::nhtsa::VinDecode>,
    recalls: Option<Vec<icarus_obd::nhtsa::Recall>>,
    asking: bool,
    charging: Option<icarus_obd::charging::Check>,
    /// The cranking test (ICA-182): the battery maker's lowest cranking voltage as typed, one running, and the last
    /// result with where it was kept.
    crank: CrankCard,
    /// The worker has parked the vehicle (ICA-180): no module answered, so only the battery is read until the engine runs.
    parked: bool,
    /// The battery is low with the engine off, in words (ICA-306): shown over every page until it no longer is.
    low_battery: Option<String>,
    /// The battery fitted as last told to the worker (`Cmd::BatteryKind`), so a change of the card's choice is sent.
    battery_told: Option<bool>,
    /// The bus monitor: the source (adapter or a Linux CAN interface), its last view.
    bus_can: bool,
    bus_ifname: String,
    /// A CAN database for the Bus page (ICA-88): its path as typed, what was read, and what opening it said.
    bus_dbc_path: String,
    bus_dbc: Option<icarus_core::dbc::Dbc>,
    bus_dbc_note: String,
    /// Signals graphed over time (ICA-249), and the capture file paths and what opening or saving one said (ICA-247).
    bus_plots: sigplot::SignalPlots,
    bus_file: String,
    bus_file_note: String,
    /// What is added to a capture's times on saving it as candump (which logs the clock): 0 for a file opened, the Unix
    /// time the watch began for a watch. Set when the view arrives or the file opens, so saving twice writes the same.
    bus_base: f64,
    /// A capture file being read off the UI thread: the view of it, or why it could not be opened.
    bus_open: Option<std::sync::mpsc::Receiver<Result<(worker::BusView, String), String>>>,
    /// What the vehicle profile calls the bus's IDs (ICA-17), and for which profile ("" for none): read again when it changes.
    bus_names: (String, std::collections::BTreeMap<u32, String>),
    bus: Option<worker::BusView>,
    /// Settings: each one's value now (from the worker), the value picked per setting, and whether the values were asked for
    /// since connecting (a change waiting for the person's yes is in `confirms`).
    setting_views: Vec<worker::SettingView>,
    setting_pick: HashMap<String, String>,
    settings_asked: bool,
    /// Learning: the mark being typed, what the last watch learned (being named here; true once added to the file),
    /// where its session was saved, earlier sessions, and Sarina's answer.
    learn_mark: String,
    learn_tests: Vec<(icarus_obd::actuator::TestDef, bool)>,
    learn_settings: Vec<LearnSetting>,
    /// Learned service routines (ICA-220), being named; true once added to the vehicle's file.
    learn_services: Vec<(icarus_obd::service::ServiceDef, bool)>,
    learn_notes: Vec<String>,
    learn_saved: Option<Result<String, String>>,
    learn_sessions: Vec<std::path::PathBuf>,
    sarina_busy: bool,
    sarina_answer: Option<(String, Result<String, String>)>,
    /// `--learn-seconds`: when the learning watch started at launch is stopped.
    learn_stop_at: Option<std::time::Instant>,
    /// Vehicle folders: (VIN, name, folder), the one shown, a path to import.
    garage: Vec<(String, Option<String>, std::path::PathBuf)>,
    garage_sel: Option<usize>,
    /// Each vehicle's details (its own name, sub-model ...), by VIN, as saved; and the shown one's fields being edited.
    garage_details: std::collections::BTreeMap<String, garage::Details>,
    garage_edit: Option<GarageEdit>,
    /// The Garage page's Maintenance card (maintenance.rs, ICA-185).
    maintenance: maintenance::Card,
    /// The Garage page's Fuel log card (ICA-211), its own state.
    fuel_card: fuel::FuelCard,
    /// Tools: the rough dyno card (ICA-122).
    dyno_card: dyno::DynoCard,
    /// The VINs whose Read-only switch is on (`icarus_obd::lock`).
    read_only: std::collections::BTreeSet<String>,
    import_path: String,
    /// Tools: tire sizes and gears, and a speedometer check.
    t_stock: String,
    t_new: String,
    t_gear: String,
    t_installed: String,
    t_speed: String,
    /// The vehicle measures speed at the transmission output (a regear counts), for the tire setting saved per vehicle.
    t_at_transmission: bool,
    /// The connected vehicle's saved tire setting and what its speed reading is multiplied by for the real speed.
    tires: Option<(icarus_obd::garage::TireSetting, f64)>,
    /// The connected vehicle's drivetrain for the gear by ratio (ICA-119: the ratios entered for it, its saved tires), or
    /// why no gear is worked out; None with no VIN.
    drivetrain: Option<Result<icarus_obd::derived::Drivetrain, String>>,
    /// Values of my own, by formula (ICA-293).
    own_values: channels::Own,
    /// The Tools page's transmission ratios field ("3.54 2.06 1.40 1.00 0.71"), and what is saved for the vehicle.
    t_ratios: String,
    gearing: Option<String>,
    s_gauge: String,
    s_gps: String,
    /// The GPS source (`/dev/ttyACM0`, `tcp:HOST:PORT`, `sim`...), what it said last (and over how many seconds), and
    /// whether it is being listened to.
    gps_src: String,
    /// The GPS source is this run's (`--gps`, ICARUS_GPS) and was not changed since: never kept as the setting.
    gps_run: bool,
    gps_fix: Option<(icarus_obd::gps::Fix, f64)>,
    gps_busy: bool,
    /// A listening source's state when Listen 10 s ended: waiting, connected (TCP) or receiving (UDP), and from where
    /// (ICA-242).
    gps_status: Option<String>,
    /// This laptop on the USB tether, looked up now and then while the source is `listen` (ICA-242).
    gps_here: Option<(std::time::Instant, Result<icarus_obd::gps::Here, String>)>,
    /// Record drives with the GPS's columns too (opted into on the Live data page).
    record_gps: bool,
    /// The watch lists (`recsettings::WatchSettings`, ICA-218's watched values by name): the list shown in Settings and
    /// its values being edited (a name a line), a new list's name, and the list the next recording watches (Live data;
    /// the one marked for every recording, at first).
    watch: icarus_obd::recsettings::WatchSettings,
    watch_edit: String,
    watch_text: String,
    watch_new: String,
    record_list: String,
    /// `--gps`: listen once the Tools page is drawn.
    gps_now: bool,
    s_obd: String,
    page: Page,
    /// The window's levels (levels.rs).
    levels: levels::Levels,
    /// Which devices only listen (devices.rs, ICA-80), and a device listening now while another talks: what it heard
    /// (the requests it saw) beside what the talking device sent.
    roles: devices::Roles,
    listener: Option<listen::Listener>,
    listen_status: String,
    listen_file: Option<std::path::PathBuf>,
    listen_pick: usize,
    listen_protocol: u8,
    heard: VecDeque<icarus_obd::bus::Frame>,
    heard_frames: u64,
    sent_log: VecDeque<(f64, u32, Vec<u8>)>,
    new_device: String,
    /// Asks the window to draw again (for a listener's thread).
    repaint: std::sync::Arc<dyn Fn() + Send + Sync>,
    /// Turning Tuning on waits for this question's yes.
    tuning_ask: bool,
    /// The first-start welcome is open (ICA-78).
    welcome: bool,
    tx: Sender<Cmd>,
    rx: Receiver<Event>,
    /// Connect by itself, and again whenever the adapter answers once more (a real adapter is known; autoconn.rs).
    auto: bool,
    /// The adapter was named (`--adapter`, ICARUS_ADAPTER, typed and Connect pressed, or picked in the adapter list):
    /// when it does not answer it is tried again, and no other adapter is taken in its place by itself (ICA-233).
    named: bool,
    /// Disconnect was pressed: no more tries until Connect is.
    user_off: bool,
    last_try: std::time::Instant,
    /// The adapters seen (ICA-233, scout.rs): the OBD adapters plugged in on USB and the paired Bluetooth ones, and
    /// whether the first look at USB came (what was plugged in at start is no plugging in).
    scout: scout::Scout,
    seen_usb: Vec<autoconn::Candidate>,
    seen_paired: Vec<autoconn::Candidate>,
    /// The Linux CAN interfaces seen (ICA-67): listed, and opened only when picked.
    seen_can: Vec<autoconn::Candidate>,
    usb_looked: bool,
    /// The adapter a connect attempt was sent to and not yet answered (for the connection log and what follows).
    trying: Option<String>,
    /// Why the connection being ended was ended (said when it has: the adapter unplugged, a recording in the
    /// background).
    ended_why: Option<String>,
    /// The adapter I typed, picked or named this session (`vouch`), with the device seen at it then (its candidate's
    /// stable name): one I chose is opened when I ask, and on the tries again only while that device is still there.
    vouched: Option<(String, Option<String>)>,
    /// The adapter field was typed in since the last Connect.
    field_typed: bool,
    /// The recording lock while the window's own Record drive records a real vehicle (`reclock`), and when the window
    /// last looked whether another program holds it.
    rec_lock: Option<icarus_obd::reclock::Held>,
    lock_looked: Option<std::time::Instant>,
    /// The last connect attempt that did not answer (not one refused as in use): the adapter and why, until a connection.
    last_failed: Option<(String, String)>,
    /// What the paired Bluetooth adapters are being asked whether they answer for (one probe at a time), and when the
    /// others and the remembered one were last asked (not again on every try); an adapter picked while a probe was out,
    /// connected to once it is in.
    probing: Option<Probing>,
    probed_at: Option<std::time::Instant>,
    back_probed_at: Option<std::time::Instant>,
    pick_waits: bool,
    /// The adapter each round of tries starts with (the one named, picked or remembered: the only one tried again every
    /// `RETRY`), the adapters taken in its place already in this round (never tried again in it), and one to be taken
    /// in its place after `SWITCH_WAIT` (spec, why, since when).
    origin: String,
    tried: Vec<String>,
    pending_switch: Option<(String, String, std::time::Instant)>,
    /// Nothing was named, remembered or plugged in at start: the first paired Bluetooth OBD adapter is tried once the
    /// scout has listed them (off the window's thread).
    await_paired: bool,
    /// Whether a port may be opened by itself (`devices::may_open_by_itself`; a test's own).
    gate: Gate,
    /// The adapter remembered for next time (the adapter list marks it), and the connection log's last lines.
    remembered: Option<String>,
    conn_lines: Vec<String>,
    /// What a later `icarus-app ...` handed over (single.rs).
    handed: Receiver<Vec<String>>,
    adapter: String,
    link: Link,
    status: String,
    /// Modules left out of a broadcast's answers on this connection (`Event::Dropped`), shown under the status line.
    dropped: Vec<String>,
    error: Option<String>,
    info: Option<Info>,
    profile_choice: String,
    sweep: bool,
    scanning: bool,
    /// Basic's guided scan (ICA-75): where it is.
    guided: Guided,
    modules: Vec<ModuleView>,
    scan_note: String,
    unreachable: Vec<String>,
    live_on: bool,
    /// The live values read are the trail gauges' (their page started them), not the ones chosen on Live data.
    gauges_on: bool,
    /// In the order their cards are shown (kept per vehicle, ICA-279).
    chosen: Vec<u8>,
    /// The list of values to choose from is open on Live data.
    choosing: bool,
    /// What the open map's axes follow, read besides the values chosen while a map is on screen (ICA-279).
    map_needs: Vec<u8>,
    /// Tuning was opened: the live trace was switched on for it, once.
    tuning_seen: bool,
    history: HashMap<u8, VecDeque<(f64, f64)>>,
    /// The lowest and highest of each value since the gauges were started, or the connection made (the history is only
    /// the last minutes).
    extremes: HashMap<u8, (f64, f64)>,
    /// When each PID last gave a reading (the Maps page drops stale ones).
    reading_seen: HashMap<u8, std::time::Instant>,
    /// The other values in a live value's last answer (ICA-300).
    others: HashMap<u8, Vec<icarus_obd::j1979_parts::Value>>,
    /// A drive being recorded by the worker (icarus_obd::drive): its file, values a row and rows so far.
    recording: Option<Recording>,
    logs: logs::Logs,
    maps: Maps,
}

impl App {
    fn new(ctx: &egui::Context, start: Start) -> App {
        let (tx, wrx) = channel();
        let (wtx, rx) = channel();
        let c = ctx.clone();
        // the worker and the hand-over's thread are part of this window's guest session (ICA-172: in a real run every
        // thread is; said here so the tests' threads are wired the same way)
        let session = icarus_obd::guest::session();
        let of_worker = session.clone();
        let handle = std::thread::spawn(move || {
            of_worker.enter();
            worker::run(wrx, wtx, icarus_obd::fence::current, move || {
                c.request_repaint()
            })
        });
        // kept for the end: a recording still going when the window closes is stopped and its file closed (`wind_down`)
        if let Ok(mut w) = WORKER.lock() {
            *w = Some((tx.clone(), handle));
        }
        // the adapter: the one named, the one that last worked, the one plugged in, or a paired Bluetooth OBD adapter
        // (autoconn.rs)
        let chosen = autoconn::choose(
            start
                .adapter
                .clone()
                .or_else(|| std::env::var("ICARUS_ADAPTER").ok()),
            autoconn::remembered(),
            || {
                use scout::Look;
                // the paired Bluetooth adapters come from the scout, off this thread: bluetoothctl can wait
                (scout::ThisComputer.usb(), Vec::new())
            },
        );
        // later starts hand their arguments over here (single.rs)
        let (handed_tx, handed_rx) = channel::<Vec<String>>();
        let c2 = ctx.clone();
        single::listen(move |args| {
            session.enter();
            // the session floor first, on this thread and whatever the rest of the line says (ICA-192), so the start that
            // asked for it hears that this window holds it
            take_floor(&args, false, &icarus_obd::lock::hold_session_read_only);
            // and a guest session (ICA-172): this window is one from now on, and the action log says so
            handed_guest(&args);
            let held = icarus_obd::lock::session_read_only();
            let _ = handed_tx.send(args);
            c2.request_repaint();
            held
        });
        let c3 = ctx.clone();
        let scout = scout::Scout::start(scout::ThisComputer, scout::EVERY, move || {
            c3.request_repaint()
        });
        App::wired(
            ctx,
            start,
            Wires {
                tx,
                rx,
                handed: handed_rx,
                chosen,
                scout,
                gate: Box::new(icarus_obd::devices::may_open_by_itself),
            },
        )
    }

    /// The window on `wires` (`new` gives the worker's thread, the adapter chosen and the hand-over's socket; a test gives
    /// its own).
    fn wired(ctx: &egui::Context, start: Start, wires: Wires) -> App {
        let Wires {
            tx,
            rx,
            handed: handed_rx,
            chosen,
            scout,
            gate,
        } = wires;
        let levels = levels::Levels::load();
        // the notices and tones as the settings have them, for what the worker says without a recording too (ICA-183)
        let _ = tx.send(Cmd::RecordQuiet(levels.record_quiet));
        // ICA-234: the recording settings kept (the GPS); a file that does not read is said, and left as it is
        let (saved, saved_note) = match icarus_obd::recsettings::RecSettings::load() {
            Ok(s) => (s, None),
            Err(e) => (
                Default::default(),
                Some(format!("The recording settings were not read: {e}")),
            ),
        };
        // ICA-234 review: a GPS named for this run (--gps, ICARUS_GPS) is used, never kept as the setting
        let run_gps = start
            .gps
            .clone()
            .or_else(|| std::env::var("ICARUS_GPS").ok())
            .filter(|s| !s.trim().is_empty());
        let (bg_tx, bg_rx) = channel::<Bg>();
        let c2 = ctx.clone();
        let repaint: std::sync::Arc<dyn Fn() + Send + Sync> =
            std::sync::Arc::new(move || c2.request_repaint());
        let mut app = App {
            name_edit: String::new(),
            report_all: true,
            last_report: None,
            guest: icarus_obd::guest::on(),
            shown_report: None,
            guest_note: String::new(),
            kept_before: None,
            battery_now: None,
            module_data: None,
            reading_data: false,
            test_values: HashMap::new(),
            holding: None,
            release_needed: false,
            test_note: String::new(),
            test_reading: None,
            confirms: Default::default(),
            findings: Default::default(),
            selftests: None,
            misfire: None,
            egr: None,
            reading_egr: false,
            health: None,
            tasks: Default::default(),
            ecu_ids_kept: None,
            checking_health: false,
            setup: None,
            checking_setup: false,
            bench_make: String::new(),
            make_ids: icarus_obd::vehicles::load(icarus_obd::vehicles::user_dir().as_deref())
                .0
                .into_iter()
                .map(|p| p.id)
                .collect(),
            battery_agm: true,
            bg_tx: bg_tx.clone(),
            bg_rx,
            nhtsa: None,
            recalls: None,
            asking: false,
            charging: None,
            crank: CrankCard::default(),
            parked: false,
            low_battery: None,
            battery_told: None,
            bus_can: false,
            bus_ifname: "can0".into(),
            bus_dbc_path: String::new(),
            bus_dbc: None,
            bus_dbc_note: String::new(),
            bus_plots: Default::default(),
            bus_file: String::new(),
            bus_file_note: String::new(),
            bus_base: 0.0,
            bus_open: None,
            bus_names: (String::from("?"), Default::default()),
            bus: None,
            setting_views: Vec::new(),
            setting_pick: HashMap::new(),
            settings_asked: false,
            learn_mark: String::new(),
            learn_tests: Vec::new(),
            learn_settings: Vec::new(),
            learn_services: Vec::new(),
            learn_notes: Vec::new(),
            learn_saved: None,
            learn_sessions: Vec::new(),
            sarina_busy: false,
            sarina_answer: None,
            learn_stop_at: None,
            garage: icarus_obd::garage::vehicles(),
            garage_sel: None,
            garage_details: Default::default(),
            garage_edit: None,
            maintenance: Default::default(),
            fuel_card: Default::default(),
            dyno_card: Default::default(),
            read_only: icarus_obd::lock::read_only(),
            import_path: String::new(),
            t_stock: "P265/65R17".into(),
            t_new: "LT285/70R17".into(),
            t_gear: "3.91".into(),
            t_installed: "4.88".into(),
            t_speed: "65".into(),
            t_at_transmission: false,
            tires: None,
            drivetrain: None,
            own_values: channels::Own::default(),
            t_ratios: String::new(),
            gearing: None,
            s_gauge: String::new(),
            s_gps: String::new(),
            // ICA-234: --gps for this run, else ICARUS_GPS, else the source kept
            gps_src: run_gps.clone().unwrap_or_else(|| saved.gps.source.clone()),
            gps_run: run_gps.is_some(),
            gps_fix: None,
            gps_busy: false,
            gps_status: None,
            gps_here: None,
            record_gps: saved.gps.record,
            watch_edit: saved.watch.default_list().name,
            watch_text: icarus_obd::recsettings::text_of(&saved.watch.default_list()),
            watch_new: String::new(),
            record_list: saved.watch.default_list().name,
            watch: saved.watch.clone(),
            gps_now: start.gps.is_some(),
            s_obd: String::new(),
            // a start page the levels do not show (--page tests on Basic) is the vehicle's
            page: start
                .page
                .filter(|p| levels.allows(need(*p)))
                .unwrap_or(Page::Vehicle),
            levels,
            roles: devices::Roles::load(),
            listener: None,
            listen_status: String::new(),
            listen_file: None,
            listen_pick: 0,
            listen_protocol: 6,
            heard: VecDeque::new(),
            heard_frames: 0,
            sent_log: VecDeque::new(),
            new_device: String::new(),
            repaint,
            tuning_ask: false,
            // a plain first start (not one opened at a page) gets the welcome
            welcome: !levels.welcomed && start.page.is_none(),
            tx,
            rx,
            adapter: chosen.spec.clone(),
            auto: chosen.auto,
            named: chosen.named,
            user_off: false,
            last_try: std::time::Instant::now(),
            scout,
            seen_usb: Vec::new(),
            seen_paired: Vec::new(),
            seen_can: Vec::new(),
            usb_looked: false,
            trying: None,
            ended_why: None,
            vouched: chosen.named.then(|| (chosen.spec.trim().to_string(), None)),
            field_typed: false,
            rec_lock: None,
            lock_looked: None,
            last_failed: None,
            probing: None,
            probed_at: None,
            back_probed_at: None,
            pick_waits: false,
            origin: chosen.spec.clone(),
            tried: Vec::new(),
            pending_switch: None,
            // nothing named or remembered, and not one adapter plugged in: a paired one, once listed
            await_paired: !chosen.named && !chosen.auto,
            gate,
            remembered: autoconn::remembered(),
            conn_lines: connlog::path()
                .map(|p| connlog::tail_in(&p, CONN_LINES))
                .unwrap_or_default(),
            handed: handed_rx,
            link: Link::Off,
            status: "Not connected.".into(),
            dropped: Vec::new(),
            error: None,
            info: None,
            profile_choice: String::new(),
            sweep: false,
            scanning: false,
            guided: Guided::Off,
            modules: Vec::new(),
            scan_note: String::new(),
            unreachable: Vec::new(),
            live_on: false,
            gauges_on: false,
            chosen: vec![0x0C, 0x05, 0x06, 0x07, 0x44],
            choosing: false,
            map_needs: vec![],
            tuning_seen: false,
            history: HashMap::new(),
            extremes: HashMap::new(),
            reading_seen: HashMap::new(),
            others: HashMap::new(),
            recording: None,
            logs: logs::Logs::default(),
            maps: Maps::empty(),
            start,
        };
        if let Some(v) = app.start.view {
            app.maps.look.view = v;
        }
        if let Some(n) = saved_note {
            app.error = Some(n);
        }
        if let Some((d, b, c)) = app.start.maps.take() {
            (app.maps.def_path, app.maps.bin_path, app.maps.cmp_path) = (d, b, c);
            app.maps.load();
            if let (Some(name), Some(def)) = (app.start.map.take(), app.maps.def.as_ref()) {
                let want = name.to_lowercase();
                app.maps.selected = def
                    .elements
                    .iter()
                    .position(|e| e.title.to_lowercase().contains(&want));
                if let (Some(i), Some((r, c)), Some(rom)) =
                    (app.maps.selected, app.start.cell, app.maps.rom.as_ref())
                {
                    if let Kind::Table(t) = &def.elements[i].kind {
                        if let Ok(v) = def.values(rom, &t.z) {
                            // the value box is filled from the cell when the page is first drawn, in the units
                            // the window's settings give (ICA-142)
                            if v.get(r).and_then(|row| row.get(c)).is_some() {
                                app.maps.cell = Some((r, c));
                            }
                        }
                    }
                }
            }
        }
        // a real adapter known (named, the last one that worked, the one plugged in, or a paired Bluetooth OBD adapter):
        // connect at once
        if app.start.connect || app.auto {
            let named = app.named;
            app.connect_to(
                if named {
                    "at start, as named"
                } else {
                    "at start"
                },
                named,
            );
        }
        app
    }

    /// While a known adapter does not answer (asleep with the engine off), try again every few seconds.
    /// What is polled: the chosen values (or the trail gauges', when their page started them); while recording, the
    /// recording's sweep reads them besides its own.
    fn send_live(&self) {
        let wanted: Vec<u8> = if self.gauges_on {
            gauges::gauge_pids(self.info.as_ref().map_or(&[][..], |i| &i.live))
        } else {
            let mut all = self.chosen.clone();
            all.extend(self.map_needs.iter().filter(|p| !self.chosen.contains(p)));
            all
        };
        let _ = self.tx.send(Cmd::Live(wanted));
    }

    /// Records a drive: every value the vehicle offers and its module data (icarus_obd::drive, in the worker), live data
    /// started for it.
    fn start_recording(&mut self) {
        if self.info.is_none() {
            self.status = "Connect first: a recording starts once the vehicle answers.".into();
            return;
        }
        // ICA-233's third review: a recording of a real vehicle holds the recording lock, as icarus record's does; another
        // recording holding it refuses this one, with the reason
        if !icarus_obd::port::is_simulated(&self.adapter) {
            match icarus_obd::reclock::take() {
                Ok(h) => self.rec_lock = Some(h),
                Err(e) => {
                    self.status = format!(
                        "Not recording: {e} (a drive is being recorded in the background: icarus record, or icarus obd \
                         live --csv)."
                    );
                    return;
                }
            }
        }
        let gps = (self.record_gps && !self.gps_src.trim().is_empty())
            .then(|| self.gps_src.trim().to_string());
        let list = self
            .watch
            .find(&self.record_list)
            .unwrap_or_else(|| self.watch.default_list());
        // a recording with no GPS says when that is because the settings did not read (ICA-234 review)
        let settings_error = gps
            .is_none()
            .then(|| icarus_obd::recsettings::RecSettings::load().err())
            .flatten();
        let _ = self.tx.send(Cmd::Record(Some(worker::RecordStart {
            gps,
            settings_error,
            quiet: self.levels.record_quiet,
            watch: list.values,
            watch_slow: list.slow,
        })));
        self.status = "Starting the recording...".into();
        self.live_on = true;
        self.send_live();
    }

    fn stop_recording(&mut self) {
        if self.recording.is_some() {
            let _ = self.tx.send(Cmd::Record(None));
        }
    }

    /// What the worker's recording did.
    fn on_recording(&mut self, r: worker::Rec) {
        let name = |p: &std::path::Path| {
            p.file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        match r {
            worker::Rec::Started { path, values } => {
                // a new part keeps the rows counted so far; a new recording says which watch list it reads
                let list = format!("Watch list: {}.", self.record_list);
                let (rows, said) = self
                    .recording
                    .take()
                    .map_or((0, vec![list]), |r| (r.rows, r.said));
                // ICA-180: a recording's first file is made with the first row the vehicle answers
                self.status = if path.as_os_str().is_empty() {
                    format!(
                        "Recording {values} values: waiting for the first row the vehicle answers."
                    )
                } else {
                    format!(
                        "Recording {values} values to {} (the Logs page shows it as it comes in).",
                        name(&path)
                    )
                };
                self.recording = Some(Recording {
                    path,
                    values,
                    rows,
                    said,
                });
            }
            worker::Rec::Rows(n) => {
                if let Some(r) = self.recording.as_mut() {
                    r.rows = n;
                }
            }
            worker::Rec::Said(line) => {
                if let Some(r) = self.recording.as_mut() {
                    r.said.push(line);
                }
            }
            worker::Rec::Stopped { rows, paths } => {
                self.recording = None;
                self.rec_lock = None;
                self.status = if paths.is_empty() {
                    "Recording stopped: no rows were recorded (the vehicle never answered).".into()
                } else {
                    format!(
                        "Saved {rows} rows to {} (see the Logs page).",
                        paths
                            .iter()
                            .map(|p| p.display().to_string())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                };
                if self.live_on {
                    self.send_live();
                }
            }
            worker::Rec::Failed(why) => {
                self.rec_lock = None;
                if self.recording.take().is_some() {
                    self.status = format!("The recording ended: {why}");
                } else {
                    self.status = format!("Could not record: {why}");
                }
            }
        }
    }

    fn keep_trying(&mut self, ctx: &egui::Context) {
        self.tick();
        if self.link == Link::Off || self.pending_switch.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }
    }

    /// A later `icarus-app ARGS`: its page, and its adapter (connecting to it when asked), then to the front.
    fn take_handed(&mut self, ctx: &egui::Context) {
        while let Ok(args) = self.handed.try_recv() {
            // a later start asking for read-only made this window read-only as it was handed over, before its line was read
            // (single::listen in `new`); nothing makes it writable again. The same for a guest session (ICA-172)
            if icarus_obd::guest::held() {
                self.guest = true;
            }
            if let Ok(st) = Start::parse(&args) {
                if st.record {
                    if self.link == Link::On && self.recording.is_none() {
                        self.start_recording();
                    } else {
                        self.start.record = true;
                    }
                }
                if let Some(p) = st.page {
                    self.page = p;
                }
                if let Some(a) = st
                    .adapter
                    .filter(|a| *a != self.adapter && self.link == Link::Off)
                {
                    self.adapter = a.clone();
                    self.named = true;
                    self.vouch(&a);
                }
                if st.connect && self.link == Link::Off {
                    self.user_off = false;
                    self.auto = !icarus_obd::port::stands_in(&self.adapter);
                    self.connect_to("asked by a later start", true);
                }
            }
            single::raise(ctx);
        }
    }

    fn background(&mut self) {
        while let Ok(b) = self.bg_rx.try_recv() {
            self.asking = false;
            match b {
                Bg::Vin(Ok(d)) => {
                    self.name_edit = d.name();
                    self.status = "NHTSA's answer is in the name field: Save keeps it.".into();
                    self.nhtsa = Some(*d);
                }
                Bg::Recalls(Ok(r)) => {
                    self.status = format!("{} recall(s) on record.", r.len());
                    self.recalls = Some(r);
                }
                Bg::Vin(Err(e)) | Bg::Recalls(Err(e)) | Bg::Obdb(Err(e)) => self.error = Some(e),
                Bg::Obdb(Ok(repo)) => {
                    self.status = format!("OBDb's {repo} set is here: reading the module data.");
                    self.reading_data = true;
                    self.live_on = false;
                    let _ = self.tx.send(Cmd::ModuleData);
                }
                Bg::Gps(r, secs, status) => {
                    self.gps_busy = false;
                    self.gps_status = status;
                    match *r {
                        Ok(fx) => {
                            self.status = format!("GPS: {}.", fx.summary());
                            self.gps_fix = Some((fx, secs));
                        }
                        Err(e) => self.error = Some(format!("GPS: {e}")),
                    }
                }
                Bg::Setup(r) => {
                    self.checking_setup = false;
                    self.status = match (
                        r.count(icarus_obd::doctor::Verdict::Fail),
                        r.count(icarus_obd::doctor::Verdict::Warn),
                    ) {
                        (0, 0) => "Setup checked: everything Icarus needs is in place.".into(),
                        (f, w) => format!("Setup checked: {f} to fix, {w} to check (Settings)."),
                    };
                    self.setup = Some(*r);
                }
                Bg::Sarina(r) => {
                    self.sarina_busy = false;
                    self.status = if r.is_ok() {
                        "Sarina answered.".into()
                    } else {
                        "Sarina did not answer.".into()
                    };
                    if let Some(a) = self.sarina_answer.as_mut() {
                        a.1 = r;
                    }
                }
            }
        }
    }

    /// Under a module data read that found no set: the offer to get the vehicle's from OBDb, which sends the make and model
    /// and never the VIN. Returns them when it is taken.
    fn offer_obdb(&self, ui: &mut egui::Ui, why: &str) -> Option<(String, Option<String>)> {
        use icarus_obd::{garage, obdb_get, sim};
        if !why.starts_with(icarus_obd::vehicledata::NO_SET) {
            return None;
        }
        let vin = self.info.as_ref().and_then(|i| i.vin.clone())?;
        if vin == sim::VIN {
            return None;
        }
        let make = obdb_get::make_of(&vin)?;
        let model = garage::model(Some(&vin));
        if self.guest {
            ui.label(RichText::new("A guest session keeps nothing, a download included. With every set of OBDb's kept beforehand (icarus data get --all), a guest's vehicle uses them.").small().weak());
            return None;
        }
        let name = format!("{make} {}", model.as_deref().unwrap_or(""));
        let mut taken = false;
        ui.horizontal(|ui| {
            let label = format!("Get {} data from OBDb", name.trim());
            taken = ui
                .add_enabled(!self.asking, egui::Button::new(label))
                .clicked();
            if self.asking {
                ui.spinner();
            }
        });
        ui.label(RichText::new("From github.com/OBDb, made by volunteers (CC BY-SA 4.0). Only the make and model are sent, never the VIN.").small().weak());
        taken.then(|| (make.to_string(), model))
    }

    fn ask_nhtsa(&mut self, ctx: &egui::Context, job: impl FnOnce() -> Bg + Send + 'static) {
        self.asking = true;
        let (tx, c) = (self.bg_tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(job());
            c.request_repaint();
        });
    }

    fn events(&mut self) {
        // the listening device's frames: the requests it saw are kept for the comparison
        let mut ended = None;
        if let Some(l) = &self.listener {
            while let Ok(ev) = l.rx.try_recv() {
                match ev {
                    listen::Event::Status(s) => self.listen_status = s,
                    listen::Event::Frames(fs) => {
                        self.heard_frames += fs.len() as u64;
                        for f in fs.into_iter().filter(listen::is_request) {
                            self.heard.push_back(f);
                            if self.heard.len() > 200 {
                                self.heard.pop_front();
                            }
                        }
                    }
                    listen::Event::Ended(why) => ended = Some(why),
                }
            }
        }
        if let Some(why) = ended {
            self.listen_status = format!("Listening ended: {why}.");
            self.listener = None;
        }
        while let Ok(ev) = self.rx.try_recv() {
            // a confirmation waiting for a yes closes when its connection ends, another starts or the link fails (ICA-105)
            self.confirms.on_event(&ev);
            match ev {
                Event::Sent(v) => {
                    for x in v {
                        self.sent_log.push_back(x);
                        if self.sent_log.len() > 200 {
                            self.sent_log.pop_front();
                        }
                    }
                }
                Event::Status(s) => self.status = s,
                Event::Dropped(n) => self.dropped.push(n),
                Event::Connected(info) => {
                    self.link = Link::On;
                    // the connection kept the vehicle's calibration IDs before this event: read them again
                    self.ecu_ids_kept = None;
                    self.dropped.clear();
                    // ICA-180: a new connection is not parked, and its worker hears the battery fitted at once (its
                    // charging level ends a parking), not only once the Battery and charging card is shown
                    self.parked = false;
                    self.battery_told = Some(self.battery_agm);
                    let _ = self.tx.send(Cmd::BatteryKind(if self.battery_agm {
                        icarus_obd::charging::Battery::Agm
                    } else {
                        icarus_obd::charging::Battery::Flooded
                    }));
                    // the field shows the bench make this connection kept (ICA-222), none on any other: a reconnect,
                    // an auto-connect or another vehicle starts without it
                    self.bench_make = match &info.make {
                        Ok(m) if m.chosen => m.make.clone().unwrap_or_default(),
                        _ => String::new(),
                    };
                    self.settle_name();
                    self.tried.clear();
                    self.auto = !icarus_obd::port::stands_in(&self.adapter);
                    // ICA-233: the attempt's outcome in the connection log (the adapter and protocol, no VIN)
                    if let Some(s) = self.trying.take() {
                        self.note_conn(format!(
                            "connected {s}: {}, {}",
                            info.adapter, info.protocol
                        ));
                    }
                    self.last_failed = None;
                    self.probed_at = None;
                    self.error = None;
                    self.status = "Connected.".into();
                    if self.guided == Guided::Connecting {
                        // the guided scan goes on: every module's codes
                        self.guided = Guided::Scanning;
                        self.scanning = true;
                        let _ = self.tx.send(Cmd::Scan {
                            profile: None,
                            sweep: false,
                        });
                    }
                    // the values I picked for this vehicle, in my order (ICA-279)
                    if let Some(c) = info.vin.as_deref().and_then(icarus_obd::garage::cards) {
                        self.chosen = c;
                    }
                    self.chosen.retain(|p| info.live.contains(p));
                    // a name to start from: the saved one, else the model year and the make from the VIN
                    self.name_edit = info.vehicle.as_ref().map(|v| v.name()).unwrap_or_else(|| {
                        let year = info
                            .vin_info
                            .as_ref()
                            .and_then(|v| v.year)
                            .map(|y| y.to_string())
                            .unwrap_or_default();
                        let make = info
                            .profile
                            .as_ref()
                            .map(|p| p.name.split([' ', '/']).next().unwrap_or("").to_string())
                            .unwrap_or_default();
                        format!("{year} {make} ").trim_start().to_string()
                    });
                    self.battery_now = None;
                    if let Some(v) = info.vin.as_deref() {
                        // (refused in a guest session: no folder)
                        if let Ok(dir) = icarus_obd::garage::ensure(v) {
                            self.garage = icarus_obd::garage::vehicles();
                            // kept, as any vehicle outside a guest session: Guest turned on later says where
                            self.kept_before = Some(dir);
                        }
                    }
                    self.info = Some(*info);
                    self.refresh_tires();
                    self.modules.clear();
                    self.history.clear();
                    self.extremes.clear();
                    self.reading_seen.clear();
                    self.others.clear();
                    self.selftests = None;
                    self.misfire = None;
                    self.health = None;
                    self.checking_health = false;
                    self.setting_views.clear();
                    self.settings_asked = false;
                    self.refresh_sessions();
                    self.module_data = None;
                    if std::mem::take(&mut self.start.module_data) {
                        self.reading_data = true;
                        let _ = self.tx.send(Cmd::ModuleData);
                    }
                    if std::mem::take(&mut self.start.scan) {
                        self.scanning = true;
                        let _ = self.tx.send(Cmd::Scan {
                            profile: None,
                            sweep: false,
                        });
                    }
                    if std::mem::take(&mut self.start.bus) {
                        let _ = self.tx.send(Cmd::BusStart(None, false));
                    }
                    if std::mem::take(&mut self.start.learn) {
                        let _ = self.tx.send(Cmd::BusStart(None, true));
                        if let Some(m) = self.start.mark.take() {
                            let _ = self.tx.send(Cmd::BusMark(m));
                        }
                        self.learn_stop_at = self.start.learn_secs.map(|s| {
                            std::time::Instant::now() + std::time::Duration::from_secs_f64(s)
                        });
                    }
                    if std::mem::take(&mut self.start.live) && !self.chosen.is_empty() {
                        self.live_on = true;
                        self.send_live();
                    }
                    if std::mem::take(&mut self.start.gauges) {
                        self.gauges_on = true;
                        self.live_on = true;
                        self.send_live();
                    }
                    // a recording goes on where it was (the adapter dropped and came back), or starts when asked
                    if self.recording.is_some() {
                        self.live_on = true;
                        self.send_live();
                        self.status = "Connected again: recording goes on.".into();
                    } else if std::mem::take(&mut self.start.record) {
                        self.start_recording();
                    }
                }
                Event::Failed(m) => {
                    // ICA-233: a connect attempt's outcome in the connection log
                    let tried = self.trying.take();
                    if let Some(s) = &tried {
                        self.note_conn(format!("failed {s}: {m}"));
                    }
                    if self.link == Link::Busy {
                        self.link = Link::Off;
                    }
                    if matches!(self.guided, Guided::Connecting | Guided::Scanning) {
                        self.guided = Guided::Off;
                    }
                    self.scanning = false;
                    self.live_on = false;
                    if m.contains("speaks to an adapter") {
                        // one program per adapter: another (icarus record, its service, a phone app) holds it; said
                        // as it is, and no other adapter is taken in its place (one taken in place goes back)
                        if let Some(s) =
                            tried.filter(|s| !self.named && !autoconn::same_device(s, &self.origin))
                        {
                            self.tried.push(s);
                            self.adapter = self.origin.clone();
                        }
                        self.status = format!(
                            "The adapter is in use: {m}. A recording by icarus record (or its service) holds it: \
                             systemctl --user stop icarus-record to use it here."
                        );
                        self.error = None;
                    } else if let Some(s) =
                        tried.filter(|_| self.auto && !self.user_off && !self.named)
                    {
                        if !autoconn::same_device(&s, &self.origin) {
                            // one taken in the origin's place did not answer either: never tried again in this round,
                            // and the origin is tried again after RETRY (never this one every 10 s)
                            self.tried.push(s.clone());
                            self.adapter = self.origin.clone();
                            self.status = format!(
                                "{s} did not answer either ({m}): trying {} again every {} s.",
                                self.origin,
                                autoconn::RETRY.as_secs()
                            );
                            self.error = None;
                        } else {
                            self.last_failed = Some((s.clone(), m.clone()));
                            // ICA-233: not there; another adapter that is (plugged in, or a paired one that answers)
                            // is taken in its place, several are offered, none is said with what was tried
                            self.look_elsewhere(&s, &m);
                        }
                    } else if self.auto && !self.user_off {
                        // asleep or out of reach: say so, and try again shortly (keep_trying)
                        self.status = format!(
                            "Waiting for the adapter ({}): start the engine, or switch the ignition on and press its button.",
                            self.adapter.trim()
                        );
                        self.error = None;
                    } else {
                        self.status = "Something went wrong.".into();
                        self.error = Some(m);
                    }
                }
                Event::Disconnected => {
                    self.link = Link::Off;
                    self.info = None;
                    self.parked = false;
                    self.low_battery = None;
                    // a guest's report goes with its connection (ICA-172)
                    self.shown_report = None;
                    // a bench make belongs to the connection it was named for (ICA-222): gone with it
                    self.forget_bench_make();
                    self.live_on = false;
                    // the adapter taken in another's place is for its connection only: the round starts with the origin
                    if !self.named {
                        self.adapter = self.origin.clone();
                    }
                    self.status = self
                        .ended_why
                        .take()
                        .unwrap_or_else(|| "Not connected.".into());
                }
                Event::ScanStarted(profile, n) => {
                    self.modules.clear();
                    self.unreachable.clear();
                    self.misfire = None;
                    self.scan_note = format!("{profile}: {n} addresses");
                }
                Event::Module(m) => self.modules.push(m),
                Event::Misfire(m) => self.misfire = Some(*m),
                Event::ScanDone { found, unreachable } => {
                    self.scanning = false;
                    if self.guided == Guided::Scanning {
                        self.guided = Guided::Done;
                    }
                    self.unreachable = unreachable;
                    self.status = format!("Scan done: {found} module(s) answered.");
                }
                Event::TestStarted(name) => {
                    self.test_note = format!("Running: {name}. Let go to stop.");
                    self.test_reading = None;
                }
                Event::TestStopped { name, why } => {
                    self.test_note = format!("{name}: stopped ({why}).");
                    self.holding = None;
                    self.release_needed = true;
                }
                Event::TestReading(v) => self.test_reading = Some(v),
                Event::Bus(v) => {
                    if let Some(e) = &v.ended {
                        self.status = format!("Bus: {e}.");
                        // what was learned is named on the Learning page
                        self.learn_tests = v.learned.iter().map(|t| (t.clone(), false)).collect();
                        self.learn_settings = v.settings.iter().map(LearnSetting::new).collect();
                        self.learn_services =
                            v.services.iter().map(|s| (s.clone(), false)).collect();
                        self.learn_notes = v.notes.clone();
                        if v.learning {
                            self.learn_saved = v.saved.clone();
                            self.refresh_sessions();
                        }
                    }
                    if let Some(d) = &self.bus_dbc {
                        self.bus_plots.feed(d, v.at, &v.rows);
                    }
                    if !v.running {
                        // the watch is over: saved as candump, its times are the clock's at the time it began
                        self.bus_base = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_secs_f64() - v.at)
                            .unwrap_or(0.0);
                    }
                    self.bus = Some(*v);
                }
                Event::Settings(v) => self.setting_views = v,
                Event::ServiceDone(r) => match r {
                    Ok(m) => {
                        self.status = m;
                        self.error = None;
                    }
                    Err(m) => {
                        self.status = "The routine did not run to the end.".into();
                        self.error = Some(m);
                    }
                },
                Event::SettingDone(r) => (self.status, self.error) = setting_done(r),
                Event::Charging(c) => {
                    self.status = "Battery and charging measured.".into();
                    self.charging = Some(c);
                }
                Event::Crank(r) => {
                    self.status = match &r {
                        Ok((c, _)) => format!("Cranking test: {}.", c.verdict.word()),
                        Err(_) => "The cranking test did not run.".into(),
                    };
                    self.crank.running = false;
                    self.crank.result = Some(r);
                }
                Event::SelfTests(r) => {
                    self.status = format!("{} on-board test results read.", r.len());
                    self.selftests = Some(r);
                }
                Event::Task(kind, lines) => {
                    self.tasks.running = None;
                    self.tasks.said = Some((kind, lines));
                }
                Event::Egr(r) => {
                    self.reading_egr = false;
                    self.status = match &r {
                        Ok(c) => format!("EGR read: {} thing(s) to look at.", c.problems()),
                        Err(_) => "The EGR system could not be read.".into(),
                    };
                    self.egr = Some(r.map(|b| *b));
                }
                Event::Health(h) => {
                    self.checking_health = false;
                    self.status = match &h {
                        Ok(h) if h.drifts() > 0 => {
                            format!("Health check done: {} thing(s) drifted.", h.drifts())
                        }
                        Ok(_) => "Health check done.".into(),
                        Err(_) => "The health check could not be read.".into(),
                    };
                    self.health = Some(h.map(|b| *b));
                }
                Event::ClearFailed(m) => {
                    // said as it is: a refused clear is not the adapter going to sleep (`Failed` under `auto`)
                    self.status = "The clear did not run to the end.".into();
                    self.error = Some(m);
                }
                Event::Cleared(msg, info) => {
                    self.status = msg;
                    self.error = None;
                    self.info = Some(*info);
                    self.refresh_tires();
                    self.modules.clear();
                    self.scan_note =
                        "Codes were cleared: scan again to see the modules now.".into();
                }
                Event::ReportSaved(p) => {
                    self.status = format!("Report saved: {p}");
                    self.last_report = Some(p);
                }
                Event::ReportShown(text) => {
                    self.status = "Report shown, not saved (guest session).".into();
                    self.shown_report = Some(text);
                }
                Event::Guest(on) => {
                    self.guest = on;
                    if !on {
                        self.guest_note.clear();
                    }
                }
                Event::Battery(v) => self.battery_now = v,
                Event::ModuleData(r) => {
                    self.reading_data = false;
                    self.status = match &r {
                        Ok(v) => format!("Module data read with the set {}.", v.set),
                        Err(_) => "Module data could not be read.".into(),
                    };
                    self.module_data = Some(r.map(|b| *b));
                }
                Event::Recording(r) => self.on_recording(r),
                Event::Parked(p) => self.parked = p,
                Event::LowBattery(words) => self.low_battery = words,
                Event::Others(pid, values) => {
                    self.others.insert(pid, values);
                }
                Event::Reading { pid, value, at } => {
                    let e = self.extremes.entry(pid).or_insert((value, value));
                    *e = (e.0.min(value), e.1.max(value));
                    cards::keep(self.history.entry(pid).or_default(), at, value);
                    self.reading_seen.insert(pid, std::time::Instant::now());
                }
            }
        }
    }

    /// "Scan my vehicle" (the button): every module's codes, connecting first when the window is not connected.
    fn scan_pressed(&mut self) {
        self.error = None;
        if self.link == Link::On {
            self.guided = Guided::Scanning;
            self.scanning = true;
            self.live_on = false;
            let _ = self.tx.send(Cmd::Scan {
                profile: None,
                sweep: false,
            });
        } else {
            self.guided = Guided::Connecting;
            self.user_off = false;
            self.auto = !icarus_obd::port::stands_in(&self.adapter);
            // what I typed is mine to open, as with Connect; what the field held from memory is asked of the gate
            if std::mem::take(&mut self.field_typed) {
                let spec = self.adapter.trim().to_string();
                self.vouch(&spec);
            }
            self.connect_to("Scan my vehicle pressed", true);
        }
    }

    /// Basic's guided scan (ICA-75): one button from connecting to every module's codes, each in plain words with how soon
    /// it needs attention and what to check first, most urgent first.
    fn guided_scan(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        let busy = matches!(self.guided, Guided::Connecting | Guided::Scanning) || self.scanning;
        ui.horizontal(|ui| {
            let label = if self.guided == Guided::Done {
                "Scan again"
            } else {
                "Scan my vehicle"
            };
            if ui
                .add_enabled(
                    !busy,
                    egui::Button::new(RichText::new(label).size(16.0).strong()),
                )
                .clicked()
            {
                self.scan_pressed();
            }
            if busy {
                ui.spinner();
                ui.label(match self.guided {
                    Guided::Connecting => "Connecting to the adapter...".to_string(),
                    _ => format!(
                        "Asking every module for its trouble codes... ({} answered so far)",
                        self.modules.len()
                    ),
                });
            }
        });
        if self.guided == Guided::Off {
            ui.add(egui::Label::new(RichText::new("Plug the adapter into the OBD port (under the dashboard, driver's side), switch the ignition on (the engine can stay off), then press Scan my vehicle. Nothing is changed in the vehicle.").weak()).wrap());
            return;
        }
        if self.guided != Guided::Done {
            return;
        }
        // every code: the engine's OBD-II codes from connecting, and each module's own
        let profile = self.info.as_ref().and_then(|i| i.profile.clone());
        let mut found: Vec<(String, String)> = Vec::new();
        for (_, module, codes) in self
            .info
            .as_ref()
            .map(|i| i.codes.clone())
            .unwrap_or_default()
        {
            for c in codes {
                found.push((c, module.clone()));
            }
        }
        for m in &self.modules {
            if let Ok(read) = &m.dtcs {
                for d in &read.codes {
                    found.push((d.code.clone(), m.addr.name.clone()));
                }
            }
        }
        let fit = icarus_obd::vehicles::VehicleFit::with(
            self.info.as_ref().and_then(|i| i.vin.as_deref()),
            self.info.as_ref().and_then(|i| i.vehicle.as_ref()),
        );
        let rows = guided_rows(&found, profile.as_ref(), &fit);
        ui.add_space(6.0);
        if rows.is_empty() {
            ui.label(
                RichText::new(format!(
                    "No trouble codes: none of the {} modules that answered has one stored.",
                    self.modules.len()
                ))
                .color(pal.green)
                .strong(),
            );
            self.misfire_summary(ui, pal);
            return;
        }
        ui.label(
            RichText::new(format!(
                "{} trouble code{} in {} module{}, most urgent first:",
                rows.len(),
                if rows.len() == 1 { "" } else { "s" },
                self.modules.len(),
                if self.modules.len() == 1 { "" } else { "s" }
            ))
            .strong(),
        );
        let mut last: Option<dtc::Urgency> = None;
        for (u, code, text, why, first, modules) in rows {
            if last != Some(u) {
                ui.add_space(8.0);
                let color = match u {
                    dtc::Urgency::Serious => pal.red,
                    dtc::Urgency::Soon => pal.amber,
                    dtc::Urgency::CanWait => pal.dim,
                };
                ui.label(RichText::new(u.label()).color(color).strong());
                last = Some(u);
            }
            ui.label(RichText::new(format!("{code}  {text}")).strong());
            ui.add(egui::Label::new(RichText::new(format!("{why} ({modules})")).weak()).wrap());
            if let Some(f) = first {
                ui.add(egui::Label::new(RichText::new(format!("First check: {f}"))).wrap());
            }
            ui.add_space(4.0);
        }
        self.misfire_summary(ui, pal);
        ui.add_space(6.0);
        ui.add(egui::Label::new(RichText::new("This is where to start, not a diagnosis. Each code has more on the Modules page (causes, parts, a web search); clearing codes is there too.").small().weak()).wrap());
    }

    /// Scan my vehicle's misfire summary (ICA-175): which cylinders and how sure, from Mode 06's counts, the misfire
    /// codes and the long-term trims together; "not enough to tell" where the vehicle gives no misfire tests.
    fn misfire_summary(&self, ui: &mut egui::Ui, pal: &theme::Palette) {
        let Some(m) = &self.misfire else { return };
        let (headline, details) = misfire_text(m);
        ui.add_space(8.0);
        let color = if !m.enough() {
            pal.dim
        } else if m.any() {
            pal.amber
        } else {
            pal.green
        };
        ui.label(RichText::new(headline).color(color).strong());
        for d in details {
            ui.add(egui::Label::new(RichText::new(d).weak()).wrap());
        }
    }

    fn connect_row(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        ui.horizontal(|ui| {
            ui.label("Adapter");
            if ui
                .add_enabled(
                    self.link == Link::Off,
                    egui::TextEdit::singleline(&mut self.adapter).desired_width(280.0),
                )
                .changed()
            {
                self.field_typed = true;
            }
            match self.link {
                Link::Off => {
                    if ui.button("Connect").clicked() {
                        self.error = None;
                        self.user_off = false;
                        self.named = true;
                        self.auto = !icarus_obd::port::stands_in(&self.adapter);
                        self.connect_with_bench_make();
                    }
                }
                Link::Busy => {
                    ui.spinner();
                }
                Link::On => {
                    if ui.button("Disconnect").clicked() {
                        self.user_off = true;
                        let _ = self.tx.send(Cmd::Disconnect);
                    }
                }
            }
        });
        ui.label(
            RichText::new("sim (a simulated vehicle) · bt:AA:BB:CC:DD:EE:FF (paired Bluetooth, e.g. OBDLink MX+) · /dev/ttyUSB0 · tcp:192.168.0.10:35000")
                .small()
                .weak(),
        );
        // ICA-172: a friend's vehicle. Chosen before Connect and held for that connection: nothing of the vehicle is
        // written, and the session is read-only. A window started with --guest stays a guest
        ui.horizontal(|ui| {
            let held = icarus_obd::guest::held();
            if held {
                self.guest = true;
            }
            let mut guest = self.guest;
            let changed = ui
                .add_enabled(
                    self.link == Link::Off && !held,
                    egui::Checkbox::new(&mut guest, "Guest"),
                )
                .on_hover_text(GUEST_HOVER)
                .on_disabled_hover_text(if held {
                    "Started with --guest: a guest session until Icarus is closed"
                } else {
                    "Disconnect to change it: a connection is a guest's to its end"
                })
                .changed();
            if changed {
                self.set_guest(guest);
            }
            ui.label(RichText::new(GUEST_LABEL).small().weak());
        });
        if self.guest && !self.guest_note.is_empty() {
            ui.label(RichText::new(&self.guest_note).small().color(pal.amber));
        }
        // ICA-222: a bench ECU whose VIN reads blank gives no make, so every module write to it would be refused; its
        // make is named here before Connect, for that connection only (never guessed: a profile's own name)
        ui.horizontal(|ui| {
            ui.label("Bench make");
            ui.add_enabled_ui(self.link == Link::Off, |ui| {
                egui::ComboBox::from_id_salt("bench-make")
                    .selected_text(if self.bench_make.is_empty() {
                        "from the VIN"
                    } else {
                        self.bench_make.as_str()
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.bench_make, String::new(), "from the VIN");
                        for id in &self.make_ids {
                            ui.selectable_value(&mut self.bench_make, id.clone(), id);
                        }
                    });
            })
            .response
            .on_disabled_hover_text("Disconnect to change it: a session names its make once");
            ui.label(
                RichText::new(
                    "only for an ECU on the bench whose VIN reads blank; a VIN that names a make must agree",
                )
                .small()
                .weak(),
            );
        });
    }

    /// Connect (the button): the bench make chosen (ICA-222) goes with this connection alone; an automatic connection or
    /// a reconnect sends none.
    fn connect_with_bench_make(&mut self) {
        let m = Some(self.bench_make.clone()).filter(|m| !m.is_empty());
        let _ = self.tx.send(Cmd::BenchMake(m));
        self.origin = self.adapter.trim().to_string();
        self.tried.clear();
        self.pending_switch = None;
        self.last_failed = None;
        // what I typed is mine to open; what the field held from memory is still asked of the gate
        if std::mem::take(&mut self.field_typed) {
            let spec = self.adapter.trim().to_string();
            self.vouch(&spec);
        }
        self.connect_to("Connect pressed", true);
    }

    /// Settings' watch lists (ICA-218's watched values, by name): the list shown, whether every recording watches it,
    /// its values (edited as typed: a built-in one becomes my version of it), a new list from the one shown, and mine
    /// deleted (a built-in one back to its own values). Kept as changed, so `icarus record` and its service take the
    /// latest at their next drive.
    fn watch_lists(&mut self, ui: &mut egui::Ui) {
        use icarus_obd::recsettings::{text_of, values_of, WatchList};
        ui.label(RichText::new("Watch lists").strong());
        ui.add(egui::Label::new(RichText::new(format!(
            "The module values a recording reads every sweep, not only in their turn: whole words of a value's name, one a line (none alone: every value in turn; # starts a comment line). Every value read every sweep slows the others on the list: the requests carrying them take turns, up to {} a sweep, and each costs the rows a second a little. Lines beginning slow: are read one every {} s or so, in turn among them and in the place of the value read in turn, so each comes about that often times their number and they cost the every-sweep values nothing (a misfire count, a temperature, a drive mode). A name the vehicle's set does not have is said when a recording starts. The list for every recording is used by Record drive and icarus record (--watch-list NAME picks another for a run).",
            icarus_obd::drive::PRIORITY_PER_SWEEP,
            icarus_obd::drive::SLOW_EVERY.as_secs()
        )).weak()).wrap());
        let listed = self.watch.lists();
        let default = self.watch.default_list().name;
        let mut pick = None;
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("watch-edit")
                .selected_text(&self.watch_edit)
                .show_ui(ui, |ui| {
                    for l in &listed {
                        let mut words = l.list.name.clone();
                        if l.list.name == default {
                            words.push_str(" (every recording)");
                        }
                        if l.changed {
                            words.push_str(" (changed)");
                        }
                        if ui
                            .selectable_label(l.list.name == self.watch_edit, words)
                            .clicked()
                        {
                            pick = Some(l.list.clone());
                        }
                    }
                });
            if self.watch_edit == default {
                ui.label(RichText::new("every recording watches this one").weak());
            } else if ui.button("Use for every recording").clicked() {
                let name = self.watch_edit.clone();
                if self.watch.set_default(&name).is_ok() {
                    self.record_list = name;
                    self.save_watch_lists();
                }
            }
        });
        if let Some(l) = pick {
            self.watch_text = text_of(&l);
            self.watch_edit = l.name;
        }
        let edit = ui.add(
            egui::TextEdit::multiline(&mut self.watch_text)
                .desired_rows(5)
                .desired_width(320.0),
        );
        // kept as it is typed, so `icarus record --auto` (the service) reads the latest whenever it starts a drive
        if edit.changed() {
            let (values, slow) = values_of(&self.watch_text);
            let list = WatchList {
                name: self.watch_edit.clone(),
                values,
                slow,
            };
            if self.watch.keep(list).is_ok() {
                self.save_watch_lists();
            }
        }
        let shown = listed.iter().find(|l| l.list.name == self.watch_edit);
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.watch_new)
                    .hint_text("a new list's name")
                    .desired_width(160.0),
            );
            let name = self.watch_new.trim().to_string();
            let taken = self.watch.find(&name).is_some();
            if ui
                .add_enabled(
                    !name.is_empty() && !taken,
                    egui::Button::new("New list from this one"),
                )
                .on_disabled_hover_text(if taken {
                    "A list has that name"
                } else {
                    "Type its name first"
                })
                .clicked()
            {
                let (values, slow) = values_of(&self.watch_text);
                let list = WatchList {
                    name: name.clone(),
                    values,
                    slow,
                };
                if self.watch.keep(list).is_ok() {
                    self.watch_edit = name;
                    self.watch_new.clear();
                    self.save_watch_lists();
                }
            }
            let changed_built_in = shown.is_some_and(|l| l.built_in && l.changed);
            let mine = shown.is_some_and(|l| !l.built_in);
            if changed_built_in && ui.button("Back to its built-in values").clicked() {
                let name = self.watch_edit.clone();
                self.watch.remove(&name);
                if let Some(l) = self.watch.find(&name) {
                    self.watch_text = text_of(&l);
                }
                self.save_watch_lists();
            }
            if mine && ui.button("Delete this list").clicked() {
                let name = self.watch_edit.clone();
                self.watch.remove(&name);
                let d = self.watch.default_list();
                if self.watch.find(&self.record_list).is_none() {
                    self.record_list = d.name.clone();
                }
                self.watch_text = text_of(&d);
                self.watch_edit = d.name;
                self.save_watch_lists();
            }
        });
    }

    /// Keeps the watch lists (`recsettings`), the GPS setting kept as it is. A file that does not read is not replaced:
    /// said instead.
    fn save_watch_lists(&mut self) {
        let kept = icarus_obd::recsettings::RecSettings::load().and_then(|mut s| {
            s.watch = self.watch.clone();
            s.save()
        });
        if let Err(e) = kept {
            self.error = Some(format!("The watch lists were not kept: {e}"));
        }
    }

    /// Keeps the GPS source and "with GPS positions" (ICA-234: `recsettings`), so every recording follows them, the
    /// window's and `icarus record`'s. A source given for this run (`--gps`, ICARUS_GPS) and not changed since is not
    /// kept: the source kept stays. In a guest session nothing is kept (the choice holds for the session only, so the
    /// service never opens a source a guest named). A file that does not read is not replaced: said instead.
    fn save_gps(&mut self) {
        if icarus_obd::guest::on() {
            self.status =
                "Guest session: the GPS choice holds for this session only and is not kept.".into();
            return;
        }
        let (source, run_only) = (self.gps_src.trim().to_string(), self.gps_run);
        let kept = icarus_obd::recsettings::RecSettings::load().and_then(|mut s| {
            if !run_only {
                s.gps.source = source;
            }
            s.gps.record = self.record_gps;
            s.save()
        });
        if let Err(e) = kept {
            self.error = Some(format!("The GPS setting was not kept: {e}"));
        }
    }

    /// Sends a connect attempt to the adapter in the field (`why`, in words, for the connection log; ICA-233). Not to a
    /// real adapter while a drive is being recorded in the background (`reclock`: an automatic try waits and says so, one
    /// I `asked` for is refused with the reason), and by itself only to a device that names itself an OBD adapter
    /// (`gate`). Whether it was sent.
    fn connect_to(&mut self, why: &str, asked: bool) -> bool {
        let spec = self.adapter.trim().to_string();
        self.last_try = std::time::Instant::now();
        // a drive being recorded in the background (`icarus record` holds the recording lock): no second adapter onto the
        // vehicle; a stand-in is never kept from the window
        if !icarus_obd::port::is_simulated(&spec) && icarus_obd::reclock::held() {
            self.link = Link::Off;
            self.note_conn(format!("not tried {spec}: {RECORDING_ELSEWHERE}"));
            if asked {
                self.error = Some(format!(
                    "Not connected to {spec}: {RECORDING_ELSEWHERE}. Stop that recording first to use an adapter here \
                     (systemctl --user stop icarus-record, or Ctrl+C where icarus record runs)."
                ));
            } else {
                self.status = format!("{RECORDING_ELSEWHERE}.");
            }
            return false;
        }
        // ICA-233 reviews: only a device that names itself an OBD adapter is opened without my say (a remembered port
        // path may hold another device now): what I typed, picked or named this session is opened when I ask, and on
        // the tries again only while the device seen then is still there; anything from memory is asked of the gate,
        // a button pressed included
        let gated = match self
            .vouched
            .as_ref()
            .filter(|(v, _)| autoconn::same_device(v, &spec))
        {
            Some((_, seen)) => !asked && !(seen.is_some() && self.device_at(&spec) == *seen),
            None => true,
        };
        if gated {
            if let Err(why) = (self.gate)(&spec) {
                self.link = Link::Off;
                self.note_conn(format!("not opened {spec}: {why}"));
                if asked {
                    self.error = Some(format!(
                        "Not opened: {why}. Pick it in the adapter list to open it anyway."
                    ));
                } else {
                    self.status = format!("Not opened by itself: {why}.");
                }
                return false;
            }
        }
        self.link = Link::Busy;
        // the tries again of an adapter that sleeps are said by their outcome alone (the log counts them)
        if why != AGAIN {
            self.note_conn(format!("try {spec}: {why}"));
        }
        self.trying = Some(spec.clone());
        let _ = self.tx.send(Cmd::Connect(spec));
        true
    }

    /// A line in the connection log (connlog.rs), and among the last ones shown (the same line again counted).
    fn note_conn(&mut self, what: String) {
        connlog::fold(&mut self.conn_lines, connlog::write(&what));
        let over = self.conn_lines.len().saturating_sub(CONN_LINES);
        self.conn_lines.drain(..over);
    }

    /// The name the adapter just connected is known by from now on, and the adapter to start with next time
    /// (`Event::Connected`). It needs the scout's first look at USB: a connection that came before that look is settled
    /// again when it comes (`sights`), or a USB adapter would stay under its port path and its stable name never be kept.
    fn settle_name(&mut self) {
        // the adapter to start with next time: one I named, typed or picked, or the first ever connected;
        // never one taken in another's place, which is for this session only (the icarus-record service
        // reads the same file)
        // a USB adapter is known from now on by its stable name (`/dev/serial/by-id/...`), as the scout
        // sees it: the tries again, the unplug notice and the remembered file follow that device
        if let Some(c) = self.device_at(&self.adapter) {
            if autoconn::same_device(&self.origin, &self.adapter) {
                self.origin = c.clone();
            }
            // one I chose (named at start with no device seen then, typed, picked): the device that just
            // answered is the one its tries again open after a drop
            if let Some(v) = self
                .vouched
                .as_mut()
                .filter(|v| autoconn::same_device(&v.0, &self.adapter))
            {
                v.0 = c.clone();
                v.1 = Some(c.clone());
            }
            self.adapter = c;
        }
        let remembered_here = self
            .remembered
            .as_deref()
            .is_some_and(|r| autoconn::same_port(r, &self.adapter));
        // the remembered port answering under another name is an old-form file (`/dev/ttyUSB0@115200`),
        // rewritten to the device's stable name only while one OBD adapter is plugged in: with two, the
        // one at that port now (after a reboot) may not be the one I chose
        let one_sure = self.seen_usb.iter().filter(|c| c.sure).count() == 1;
        if self.named || self.remembered.is_none() || remembered_here {
            if let Some(r) = self
                .to_remember(self.adapter.trim())
                .filter(|r| Some(r) != self.remembered.as_ref())
                .filter(|_| self.named || !remembered_here || one_sure)
            {
                autoconn::remember(&r);
                self.remembered = autoconn::remembered();
            }
            if self.named || remembered_here {
                self.origin = self.adapter.trim().to_string();
            }
        }
    }

    /// The adapters of `seen` Icarus may talk through: never one set to listen only (ICA-80), nor the port the GPS
    /// source names, also through a symlink (ICA-234: a GPS receiver on a USB-serial chip an OBD cable also uses, named
    /// by `/dev/serial/by-id/...`).
    fn talkable(&self, seen: &[autoconn::Candidate]) -> Vec<autoconn::Candidate> {
        let gps = self.gps_src.trim();
        seen.iter()
            .filter(|c| self.roles.may_talk(&c.spec).is_ok())
            .filter(|c| gps.is_empty() || !autoconn::same_port(&c.spec, gps))
            .cloned()
            .collect()
    }

    /// The adapter `spec` as I chose it this session (typed, picked, named), with the device seen at it now.
    fn vouch(&mut self, spec: &str) {
        let spec = spec.trim().to_string();
        let seen = self.device_at(&spec);
        self.vouched = Some((spec, seen));
    }

    /// The device seen at the port `spec` names now: the stable name of the candidate on it (None when none is seen).
    fn device_at(&self, spec: &str) -> Option<String> {
        self.seen_usb
            .iter()
            .find(|c| autoconn::same_port(&c.spec, spec))
            .map(|c| c.spec.clone())
    }

    /// What to keep as the adapter to start with for `spec`, which I chose and which has connected (ICA-233 review): a USB
    /// adapter by its stable name (the candidate's `/dev/serial/by-id/...` spec), and only one that names itself an OBD
    /// adapter; a bare USB-serial chip, a port Icarus does not see on USB and a stand-in are this session's only.
    fn to_remember(&self, spec: &str) -> Option<String> {
        let spec = spec.trim();
        if icarus_obd::port::stands_in(spec) {
            return None;
        }
        // a CAN interface is this session's only (ICA-67): it is opened only when picked or named, never at start
        if matches!(
            icarus_obd::port::Target::parse(spec),
            Ok(icarus_obd::port::Target::Can(_))
        ) {
            return None;
        }
        if !spec.starts_with('/') {
            return Some(spec.to_string());
        }
        self.seen_usb
            .iter()
            .find(|c| autoconn::same_port(&c.spec, spec))
            .filter(|c| c.sure)
            .map(|c| c.spec.clone())
    }

    /// Whether the window is on an adapter taken in place of the one the round starts with (`origin`), by itself.
    fn on_switch(&self) -> bool {
        !self.named && !autoconn::same_device(&self.adapter, &self.origin)
    }

    /// Takes `c` in place of the adapter that did not answer (ICA-233): said now, connected to after `SWITCH_WAIT`
    /// (`tick`).
    fn switch_later(&mut self, c: autoconn::Candidate, words: String) {
        self.error = None;
        self.status = words.clone();
        self.pending_switch = Some((c.spec, words, std::time::Instant::now()));
    }

    /// `tried` (the adapter this round starts with) did not answer (`why`): the next step (autoconn::after_failure),
    /// taken, never with an adapter tried already in this round.
    fn look_elsewhere(&mut self, tried: &str, why: &str) {
        let (usb, paired) = (
            self.talkable(&self.seen_usb),
            self.talkable(&self.seen_paired),
        );
        let probed = self.probed_at.is_some_and(|t| t.elapsed() < PROBE_AGAIN);
        self.error = None;
        match autoconn::after_failure(tried, why, &usb, &paired, probed, &self.tried) {
            autoconn::After::Switch(c, words) => self.switch_later(c, words),
            autoconn::After::Choose(_, words) | autoconn::After::Nothing(words) => {
                self.status = words
            }
            autoconn::After::Probe(list) => {
                self.status = format!(
                    "{} did not answer ({}): asking the other paired Bluetooth adapters whether they answer...",
                    tried.trim(),
                    why.trim()
                );
                self.probing = Some(Probing::Others(tried.to_string(), why.to_string()));
                self.probed_at = Some(std::time::Instant::now());
                self.scout.probe(list);
            }
        }
    }

    /// What is due now (ICA-233): a switch after its wait, a look whether the remembered Bluetooth adapter answers again
    /// while the window is on another one, the adapter the round starts with tried again every `RETRY`.
    fn tick(&mut self) {
        // ICA-233's third review: a recording started elsewhere (icarus record, icarus obd live --csv) while the window is
        // on a real adapter and not recording: the window lets go of the vehicle, says why, and connects again by
        // itself when the recording ends (its tries again wait while the lock is held)
        if self.link == Link::On
            && self.recording.is_none()
            && self.rec_lock.is_none()
            && !icarus_obd::port::is_simulated(&self.adapter)
            && self
                .lock_looked
                .is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(1))
        {
            self.lock_looked = Some(std::time::Instant::now());
            if icarus_obd::reclock::held() {
                let spec = self.adapter.trim().to_string();
                self.note_conn(format!("let go of {spec}: {RECORDING_ELSEWHERE}"));
                let _ = self.tx.send(Cmd::Disconnect);
                self.ended_why = Some(format!("{RECORDING_ELSEWHERE}."));
            }
        }
        let free = self.link == Link::Off && !self.user_off && self.trying.is_none();
        if let Some((spec, words, at)) = self.pending_switch.clone() {
            if !free {
                self.pending_switch = None;
            } else if at.elapsed() >= autoconn::SWITCH_WAIT {
                self.pending_switch = None;
                self.adapter = spec;
                self.auto = true;
                self.connect_to(&words, false);
            }
        } else if free && self.auto && self.last_try.elapsed() >= autoconn::RETRY {
            // the adapter the round starts with; never one taken in its place
            if self.on_switch() {
                self.adapter = self.origin.clone();
            }
            self.connect_to(AGAIN, false);
        }
        // the remembered Bluetooth adapter answering again while the window is on another: it goes back to it
        if self.link == Link::On
            && self.recording.is_none()
            && self.on_switch()
            && self.origin.starts_with("bt:")
            && self.probing.is_none()
            && self
                .back_probed_at
                .is_none_or(|t| t.elapsed() >= PROBE_AGAIN)
        {
            self.back_probed_at = Some(std::time::Instant::now());
            self.probing = Some(Probing::Back(self.origin.clone()));
            self.scout.probe(vec![autoconn::Candidate {
                spec: self.origin.clone(),
                label: self.origin.clone(),
                sure: true,
                port: None,
            }]);
        }
    }

    /// Back to the remembered adapter (`origin`), which is there again (ICA-233): the connection on the one taken in its
    /// place ended cleanly first. Not while recording.
    fn go_back(&mut self, why: &str) {
        let origin = self.origin.clone();
        self.note_conn(format!("{why}: going back to {origin}"));
        let _ = self.tx.send(Cmd::Disconnect);
        self.adapter = origin;
        self.tried.clear();
        self.connect_to(why, false);
    }

    /// What the scout saw (ICA-233): an adapter plugged in or unplugged, the paired ones, which of them answered.
    fn sights(&mut self) {
        while let Ok(s) = self.scout.rx.try_recv() {
            let free = self.link == Link::Off
                && !self.user_off
                && self.trying.is_none()
                && self.pending_switch.is_none();
            match s {
                scout::Sight::Usb(now) => {
                    let before = std::mem::replace(&mut self.seen_usb, now.clone());
                    let first = !std::mem::replace(&mut self.usb_looked, true);
                    let talkable = self.talkable(&now);
                    // a connection that came before this first look: its adapter is named by what the look found now
                    if first && self.link == Link::On {
                        self.settle_name();
                    }
                    // the adapter in use unplugged (a recording opens it again by itself when it is back)
                    if !first
                        && self.link == Link::On
                        && self.recording.is_none()
                        && autoconn::unplugged(&self.adapter, &before, &now)
                    {
                        let spec = self.adapter.trim().to_string();
                        self.note_conn(format!("unplugged {spec}"));
                        let _ = self.tx.send(Cmd::Disconnect);
                        self.ended_why = Some(format!(
                            "Not connected: the adapter on {spec} was unplugged."
                        ));
                        continue;
                    }
                    let plugged_now = if first {
                        Vec::new()
                    } else {
                        self.talkable(&autoconn::plugged(&before, &now))
                    };
                    // something plugged in is a new round: nothing is held against an adapter tried before
                    if !plugged_now.is_empty() {
                        self.tried.clear();
                    }
                    // the remembered adapter plugged in again while the window is on another: back to it
                    if self.link == Link::On
                        && self.recording.is_none()
                        && self.on_switch()
                        && plugged_now
                            .iter()
                            .any(|c| c.sure && autoconn::same_port(&c.spec, &self.origin))
                    {
                        self.go_back("the remembered adapter is plugged in again");
                        continue;
                    }
                    if !free {
                        continue;
                    }
                    // the adapter the round starts with did not answer before this look came (or before one was
                    // plugged in): what names itself an adapter now is taken in its place; with none, the words for
                    // what to do are said again with what the first look found (a bare USB-serial chip plugged in)
                    if let Some((tried, why)) = self
                        .last_failed
                        .clone()
                        .filter(|_| self.auto && !self.named)
                    {
                        if first || (talkable.iter().any(|c| c.sure) && !plugged_now.is_empty()) {
                            self.look_elsewhere(&tried, &why);
                            continue;
                        }
                    }
                    let sure: Vec<autoconn::Candidate> =
                        talkable.iter().filter(|c| c.sure).cloned().collect();
                    if first {
                        // what was plugged in at start: several and nothing chosen, the person chooses
                        if !self.auto && !self.named && sure.len() > 1 {
                            self.status = choose_words(&sure);
                        }
                        continue;
                    }
                    if plugged_now.is_empty() {
                        continue;
                    }
                    if !plugged_now.iter().any(|c| c.sure) {
                        // a bare USB-serial chip: listed, never opened by itself
                        self.status = format!(
                            "Plugged in: {}. It does not name itself an OBD adapter, so the window does not open it by \
                             itself: pick it in the adapter list to try it.",
                            plugged_now
                                .iter()
                                .map(|c| c.label.as_str())
                                .collect::<Vec<_>>()
                                .join("; ")
                        );
                        continue;
                    }
                    if self.named {
                        // an adapter I named or picked is never replaced by itself
                        self.status = format!(
                            "{} was plugged in: pick it in the adapter list to use it in place of {}.",
                            plugged_now[0].label,
                            self.adapter.trim()
                        );
                        continue;
                    }
                    match sure.as_slice() {
                        [one] => {
                            let words = format!(
                                "{} was plugged in: connecting to it in {} s.",
                                one.label,
                                autoconn::SWITCH_WAIT.as_secs()
                            );
                            self.switch_later(one.clone(), words);
                        }
                        [] => {}
                        several => self.status = choose_words(several),
                    }
                }
                scout::Sight::Paired(p) => {
                    self.seen_paired = p;
                    // nothing named, remembered or plugged in at start: a paired Bluetooth OBD adapter, as before the
                    // paired list was read off the window's own thread
                    if std::mem::take(&mut self.await_paired) && free && !self.named {
                        if let Some(c) = self
                            .talkable(&self.seen_paired)
                            .into_iter()
                            .find(|c| c.sure)
                        {
                            self.adapter = c.spec;
                            self.origin = self.adapter.clone();
                            self.auto = true;
                            self.connect_to("a paired Bluetooth OBD adapter, at start", false);
                        }
                    }
                }
                // ICA-67: only listed; nothing connects to a CAN interface by itself
                scout::Sight::Can(c) => self.seen_can = c,
                scout::Sight::Reached(r) => {
                    for (c, answer) in &r {
                        self.note_conn(match answer {
                            Ok(()) => format!("asked {}: it answers", c.spec),
                            Err(e) => format!("asked {}: no answer ({e})", c.spec),
                        });
                    }
                    let probing = self.probing.take();
                    // an adapter picked while the probe was out: connected to now that the probe is done
                    if std::mem::take(&mut self.pick_waits) {
                        self.connect_to("picked in the adapter list", true);
                        continue;
                    }
                    match probing {
                        Some(Probing::Back(origin)) => {
                            let back = r
                                .iter()
                                .any(|(c, a)| a.is_ok() && autoconn::same_device(&c.spec, &origin));
                            if back
                                && self.link == Link::On
                                && self.recording.is_none()
                                && self.on_switch()
                            {
                                self.go_back("the remembered adapter answers again");
                            }
                        }
                        Some(Probing::Others(tried, why)) if free => {
                            match autoconn::after_probe(&tried, &why, &r, &self.tried) {
                                autoconn::After::Switch(c, words) => self.switch_later(c, words),
                                autoconn::After::Choose(_, words)
                                | autoconn::After::Nothing(words) => self.status = words,
                                autoconn::After::Probe(_) => {}
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    /// The adapter list's entries (ICA-233): the USB-serial devices plugged in that an OBD adapter can be on (a bare chip
    /// marked so), the paired Bluetooth ones, the Linux CAN interfaces (ICA-67: opened only when picked), the remembered
    /// one marked (listed even when it is not seen), the one in the field, and the simulated vehicle at Advanced. Never a
    /// device set to listen only. (spec, words).
    fn adapter_entries(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        let remembered = self.remembered.clone().unwrap_or_default();
        let mark = |spec: &str, label: String| {
            if !remembered.is_empty() && autoconn::same_port(spec, &remembered) {
                format!("{label} (remembered)")
            } else {
                label
            }
        };
        for c in self
            .talkable(&self.seen_usb)
            .into_iter()
            .chain(self.talkable(&self.seen_paired))
        {
            let label = if c.sure {
                c.label
            } else {
                format!("{} (a USB-serial cable: opened only when picked)", c.label)
            };
            out.push((c.spec.clone(), mark(&c.spec, label)));
        }
        // the CAN interfaces, each labeled as opened only when picked (`autoconn::can_candidates`)
        for c in self.talkable(&self.seen_can) {
            out.push((c.spec.clone(), mark(&c.spec, c.label)));
        }
        for spec in [remembered.clone(), self.adapter.trim().to_string()] {
            if spec.is_empty()
                || icarus_obd::port::stands_in(&spec)
                || self.roles.is_listen(&spec)
                || out.iter().any(|e| autoconn::same_port(&e.0, &spec))
            {
                continue;
            }
            out.push((spec.clone(), mark(&spec, spec.clone())));
        }
        if self.levels.advanced {
            out.push(("sim".into(), "sim (a simulated vehicle)".into()));
        }
        out
    }

    /// The adapter list (ICA-233), between Settings and the connection light: picking one disconnects cleanly, connects
    /// to it, and keeps it as the adapter to start with. Not while a recording runs or a connection is being made.
    fn adapter_list(&mut self, ui: &mut egui::Ui) {
        let entries = self.adapter_entries();
        let shown = entries
            .iter()
            .find(|e| autoconn::same_device(&e.0, &self.adapter))
            .map(|e| e.1.clone())
            .unwrap_or_else(|| self.adapter.trim().to_string());
        let free = self.recording.is_none() && self.link != Link::Busy;
        let mut pick = None;
        ui.add_enabled_ui(free, |ui| {
            egui::ComboBox::from_id_salt("adapter-list")
                .width(ui.available_width())
                .selected_text(RichText::new(shown).small())
                .show_ui(ui, |ui| {
                    if entries.is_empty() {
                        ui.label(RichText::new("No adapter seen: plug one in, or pair one").weak());
                    }
                    for (spec, label) in &entries {
                        let on = autoconn::same_device(spec, &self.adapter);
                        if ui.selectable_label(on, label).clicked() {
                            pick = Some(spec.clone());
                        }
                    }
                });
        })
        .response
        .on_hover_text("The adapter: the OBD adapters plugged in on USB, the paired Bluetooth ones, and the Linux CAN interfaces. Picking one disconnects, connects to it, and keeps it for next time (a CAN interface for this session only).")
        .on_disabled_hover_text(if self.recording.is_some() {
            "Stop the recording first: it holds this adapter"
        } else {
            "Connecting: wait for it to answer or fail"
        });
        if let Some(spec) = pick {
            self.pick_adapter(spec);
        }
    }

    /// The adapter picked in the list (ICA-233): the connection open now ended cleanly, then this one connected to, and
    /// kept for next time once it has connected (`to_remember`: not a stand-in or a bare USB-serial chip, nor in a guest
    /// session). While the paired
    /// adapters are being asked whether they answer, it waits for that to end rather than meet the question on the
    /// adapter. Refused, with the reason, while another Icarus program is on the vehicle (`connect_to`).
    fn pick_adapter(&mut self, spec: String) {
        if self.link == Link::On && autoconn::same_device(&spec, &self.adapter) {
            return;
        }
        // refused before the connection open now is ended: a drive recorded in the background keeps real adapters off
        if !icarus_obd::port::is_simulated(&spec) && icarus_obd::reclock::held() {
            self.error = Some(format!(
                "Not connected to {spec}: {RECORDING_ELSEWHERE}. Stop that recording first to use an adapter here \
                 (systemctl --user stop icarus-record, or Ctrl+C where icarus record runs)."
            ));
            return;
        }
        if self.link == Link::On {
            let _ = self.tx.send(Cmd::Disconnect);
        }
        self.adapter = spec.clone();
        self.origin = spec.clone();
        self.vouch(&spec);
        self.user_off = false;
        self.named = true;
        self.auto = !icarus_obd::port::stands_in(&spec);
        self.error = None;
        self.tried.clear();
        self.pending_switch = None;
        self.last_failed = None;
        if self.probing.is_some() {
            self.pick_waits = true;
            self.status = format!(
                "Connecting to {spec} once the Bluetooth adapters being asked have answered."
            );
            return;
        }
        self.connect_to("picked in the adapter list", true);
    }

    /// The Guest switch (ICA-172), asked of the worker, which holds it and answers with what holds now (it changes only
    /// between connections).
    fn set_guest(&mut self, on: bool) {
        self.guest = on;
        let _ = self.tx.send(Cmd::Guest(on));
        self.guest_note.clear();
        if !on {
            return;
        }
        let mut note = Vec::new();
        // a capture a listening device is writing holds the vehicle's answers (its VIN among them): stopped, and said
        if let Some(l) = &self.listener {
            l.stop();
            note.push(match &self.listen_file {
                Some(f) => format!(
                    "The listening device's capture was stopped: a guest session keeps none. What it wrote before is in {}.",
                    f.display()
                ),
                None => "The listening device was stopped.".to_string(),
            });
        }
        // the window connects by itself at start, before this switch can be reached: what that kept is said, not hidden
        if let Some(dir) = &self.kept_before {
            note.push(format!(
                "The vehicle connected before Guest was on was kept like any other: its folder is {} (delete it by hand if it was the guest's). To be a guest from the first connection, start with icarus-app --guest.",
                dir.display()
            ));
        }
        self.guest_note = note.join(" ");
    }

    /// Asks the worker for the battery now, for the confirmation about to be shown (ICA-111).
    fn ask_battery(&mut self) {
        self.battery_now = None;
        let _ = self.tx.send(Cmd::Battery);
    }

    /// The battery's advice for a confirmation (ICA-111): under 12.4 V a charger is safer; nothing at 12.4 V or more,
    /// when it was not measured, and under 12 V (the write is refused then, and says why).
    fn battery_advice(&self) -> Option<String> {
        self.battery_now
            .and_then(icarus_obd::settings::battery_advice_at)
    }

    /// Forgets the bench make (ICA-222): the field emptied, and the worker told, so no later connection takes it.
    fn forget_bench_make(&mut self) {
        self.bench_make.clear();
        let _ = self.tx.send(Cmd::BenchMake(None));
    }

    /// The make writes follow on the connection open now, as every confirmation says it (ICA-222).
    fn make_words(&self) -> String {
        match self.info.as_ref().map(|i| &i.make) {
            Some(Ok(m)) => m.words(),
            Some(Err(why)) => why.clone(),
            None => "not connected".into(),
        }
    }

    fn page_vehicle(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        self.connect_row(ui, pal);
        ui.add_space(12.0);
        card(ui, pal, "Trouble codes", |ui| self.guided_scan(ui, pal));
        // not connected: the card above says how to start
        let Some(info) = &self.info else {
            return;
        };
        card(ui, pal, "Vehicle", |ui| {
            egui::Grid::new("veh")
                .num_columns(2)
                .spacing(vec2(16.0, 6.0))
                .show(ui, |ui| {
                    // once the modules are scanned, the VIN most of them keep where the 09 02 answer is another (ICA-178)
                    let vin = modules_vin_check(Some(info), &self.modules).vehicle_vin(info.vin.as_deref());
                    row(ui, "VIN", vin.as_deref().unwrap_or("(not given)"));
                    row(
                        ui,
                        "Writes",
                        if self.guest {
                            "none: a guest session (nothing is changed on the vehicle, nothing of it is kept)"
                        } else if icarus_obd::lock::session_read_only() {
                            "none: this session is read-only (--read-only or ICARUS_READ_ONLY=1)"
                        } else if info.vin.as_deref().is_some_and(|v| self.is_read_only(v)) {
                            "none: Read-Only is on (Garage)"
                        } else {
                            "allowed, each with its own checks (Read-Only is off)"
                        },
                    );
                    if let Some(v) = &info.vin_info {
                        row(ui, "Built in", v.region);
                        if let Some(y) = v.year {
                            row(ui, "Model year", &y.to_string());
                            let spec = icarus_obd::vinmodel::spec(&v.vin, y);
                            for (what, is) in [
                                ("Engine", spec.engine()),
                                ("Body, drive", spec.body_and_drive()),
                            ] {
                                if !is.is_empty() {
                                    row(ui, what, &is);
                                }
                            }
                        }
                    }
                    row(
                        ui,
                        "Profile",
                        info.profile
                            .as_ref()
                            .map_or("generic OBD-II (no profile for this VIN)", |p| {
                                p.name.as_str()
                            }),
                    );
                    row(
                        ui,
                        "Make for writes",
                        &match &info.make {
                            Ok(m) => m.words(),
                            Err(why) => why.clone(),
                        },
                    );
                    row(ui, "Adapter", &info.adapter);
                    if let Some(v) = info.voltage {
                        row(ui, "Battery", &format!("{v:.1} V at the OBD port"));
                    }
                    row(ui, "Protocol", &info.protocol);
                    if let Some(f) = info.fuel_system {
                        row(ui, "Fuel system", f);
                    }
                    if let Some(s) =
                        icarus_obd::report::Extras::standard_words(&info.extras.standards)
                    {
                        row(ui, "OBD standard", &s);
                    }
                });
        });
        let mut links: Vec<String> = Vec::new();
        let mut ask_clear = false;
        let mut ask_vin = false;
        let mut ask_recalls = false;
        let mut read_selftests = false;
        let mut measure = false;
        let mut save_name = false;
        let mut report = false;
        card(ui, pal, "This vehicle's name", |ui| {
            ui.label(RichText::new("A VIN gives the year and make, not the model: name it once, and code searches and parts links use it.").weak());
            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.name_edit)
                        .hint_text("2017 Toyota Tacoma 3.5L V6")
                        .desired_width(320.0),
                );
                // a name is kept by VIN: not for a replayed capture's masked one, a blank one or one that is no VIN
                let nameable = info.vin.as_deref().is_some_and(garage::storable);
                if ui
                    .add_enabled(nameable, egui::Button::new("Save"))
                    .on_disabled_hover_text(
                        "A name is kept by VIN, and this connection gave none that names a vehicle (a replayed \
                         capture, a blank VIN)",
                    )
                    .clicked()
                {
                    save_name = true;
                }
                // not in a guest session (ICA-172): it would send the friend's VIN to an outside service
                if ui
                    .add_enabled(
                        info.vin.is_some() && !self.asking && !self.guest,
                        egui::Button::new("Fill in from NHTSA"),
                    )
                    .on_hover_text("Asks NHTSA (US Department of Transportation) for the model, engine and drive: this sends the VIN to NHTSA")
                    .on_disabled_hover_text(if self.guest {
                        "Not in a guest session: it would send this vehicle's VIN to NHTSA"
                    } else {
                        "Needs the vehicle's VIN"
                    })
                    .clicked()
                {
                    ask_vin = true;
                }
                if let Some(url) = info.vehicle.as_ref().and_then(lookup::parts_catalog) {
                    if ui.button("Parts catalog").on_hover_text(&url).clicked() {
                        links.push(url);
                    }
                }
            });
        });
        card(ui, pal, "Trouble codes (OBD-II)", |ui| {
            if info.codes.is_empty() {
                ui.label(RichText::new("None stored, pending or permanent.").color(pal.green));
            }
            for (kind, module, codes) in &info.codes {
                ui.label(RichText::new(format!("{kind}: {module}")).weak());
                for c in codes {
                    let col = if *kind == "pending" {
                        pal.amber
                    } else {
                        pal.red
                    };
                    code_row(
                        ui,
                        pal,
                        c,
                        kind,
                        col,
                        info.profile.as_ref(),
                        info.vehicle.as_ref(),
                        info.vin.as_deref(),
                        &mut links,
                    );
                }
            }
            ui.label(
                RichText::new(
                    "The Modules page reads every module's own codes (ABS, airbags, body...).",
                )
                .weak(),
            );
            if !info.codes.is_empty() && ui.button("Clear codes...").clicked() {
                ask_clear = true;
            }
        });
        for f in &info.freeze {
            let title = format!("Freeze frame: {} ({})", f.module, f.from);
            card(ui, pal, &title, |ui| {
                ui.label(
                    RichText::new(format!(
                        "What the engine was doing when {} set the check-engine light:",
                        f.code.as_deref().unwrap_or("the code")
                    ))
                    .weak(),
                );
                egui::Grid::new(("ff", f.from.as_str()))
                    .num_columns(2)
                    .spacing(vec2(16.0, 4.0))
                    .show(ui, |ui| {
                        // in the chosen units, as live values are
                        for (p, v) in &f.values {
                            if let Some(x) = j1979::pid(*p) {
                                row(ui, x.name, &logs::pid_value_text(*p, x.unit, *v, 1));
                            }
                        }
                    });
            });
        }
        for (module, m) in &info.monitors {
            card(
                ui,
                pal,
                &format!("Check-engine light and monitors: {module}"),
                |ui| {
                    let (txt, col) = if m.mil {
                        ("ON", pal.red)
                    } else {
                        ("off", pal.green)
                    };
                    ui.label(
                        RichText::new(format!(
                            "Check-engine light {txt}, {} confirmed code(s)",
                            m.codes
                        ))
                        .color(col)
                        .strong(),
                    );
                    ui.add_space(4.0);
                    // this drive cycle's state beside it, where the module gives it (01 PID 41, ICA-173)
                    let cycle = info
                        .extras
                        .cycle
                        .iter()
                        .find(|c| &c.0 == module)
                        .map(|c| &c.1[..]);
                    for (name, done) in &m.tests {
                        ui.horizontal(|ui| {
                            dot(ui, if *done { pal.green } else { pal.amber }, *done);
                            ui.label(*name);
                            ui.label(
                                RichText::new(j1979::monitor_words(name, *done, cycle)).weak(),
                            );
                        });
                    }
                },
            );
        }
        // ICA-174: whether the codes were cleared recently, before an empty code list is trusted
        if let Some(c) = &info.extras.cleared {
            card(ui, pal, "Codes recently cleared?", |ui| {
                let (headline, notes) = cleared_text(c);
                let color = match c.verdict {
                    icarus_obd::cleared::Verdict::Recent => pal.amber,
                    icarus_obd::cleared::Verdict::NoSign => pal.green,
                    icarus_obd::cleared::Verdict::CannotTell => pal.dim,
                };
                ui.add(egui::Label::new(RichText::new(headline).color(color).strong()).wrap());
                for n in notes {
                    ui.add(egui::Label::new(RichText::new(n).weak()).wrap());
                }
            });
        }
        // ICA-173: the monitors' in-use counters (how often each ran, and how often its driving conditions were counted)
        for u in &info.extras.in_use {
            let title = format!("How often the monitors have run: {} ({})", u.module, u.from);
            card(ui, pal, &title, |ui| {
                ui.label(
                    RichText::new(
                        "The engine computer's own counters: how often each monitor ran to a result, and how often \
                         the driving conditions set for it were counted. The two are counted by different rules, so \
                         the first can be the larger.",
                    )
                    .weak(),
                );
                for line in j1979::in_use_lines(u) {
                    ui.add(egui::Label::new(line).wrap());
                }
            });
        }
        card(ui, pal, "Code history", |ui| match &info.history {
            // a guest session keeps none (ICA-172): said, not shown as a fault
            Err(why) if why.starts_with(icarus_obd::guest::SAID) => {
                ui.label(RichText::new(why).weak());
            }
            Err(why) => {
                ui.colored_label(pal.amber, format!("The history could not be kept: {why}"));
            }
            Ok(h) if h.is_empty() => {
                ui.label(
                    RichText::new(if info.vin.is_some() {
                        "No code seen on this vehicle yet. Every reading is kept in its folder (Logs/codes-history.tsv)."
                    } else {
                        "The VIN could not be read, so no history is kept (the codes could belong to any vehicle)."
                    })
                    .weak(),
                );
            }
            Ok(h) => {
                ui.label(
                    RichText::new(
                        "When each code came and went, from every reading of this vehicle's codes.",
                    )
                    .weak(),
                );
                for sp in h {
                    ui.horizontal_wrapped(|ui| {
                        dot(
                            ui,
                            if sp.gone.is_none() {
                                pal.amber
                            } else {
                                pal.green
                            },
                            sp.gone.is_none(),
                        );
                        ui.label(icarus_obd::history::describe(sp));
                    });
                }
            }
        });
        if let Some(d) = &self.nhtsa {
            card(ui, pal, "NHTSA's record for this VIN", |ui| {
                egui::Grid::new("vpic")
                    .num_columns(2)
                    .spacing(vec2(16.0, 4.0))
                    .show(ui, |ui| {
                        for (k, v) in [
                            ("Model", d.name()),
                            ("Trim", d.trim.clone()),
                            ("Drive", d.drive.clone()),
                            ("Body", d.body.clone()),
                            ("Fuel", d.fuel.clone()),
                            ("Built in", d.plant_country.clone()),
                        ] {
                            if !v.is_empty() {
                                row(ui, k, &v);
                            }
                        }
                    });
                if let Some(n) = &d.note {
                    ui.label(RichText::new(n).small().weak());
                }
            });
        }
        card(ui, pal, "Recalls", |ui| {
            let named = info
                .vehicle
                .as_ref()
                .filter(|v| v.year.is_some() && !v.make.is_empty() && !v.model.is_empty());
            ui.label(RichText::new("Recalls on record at NHTSA for this year, make and model (only those three are sent).").weak());
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        named.is_some() && !self.asking,
                        egui::Button::new("Look up recalls"),
                    )
                    .clicked()
                {
                    ask_recalls = true;
                }
                if ui
                    .button("Check this VIN at NHTSA")
                    .on_hover_text(
                        "Whether this vehicle is affected and still open (opens nhtsa.gov)",
                    )
                    .clicked()
                {
                    links.push(icarus_obd::nhtsa::VIN_RECALL_CHECK.to_string());
                }
                if named.is_none() {
                    ui.label(
                        RichText::new("Name the vehicle first (year make model).")
                            .small()
                            .weak(),
                    );
                }
            });
            if let Some(list) = &self.recalls {
                if list.is_empty() {
                    ui.label(RichText::new("None on record.").color(pal.green));
                }
                for r in list {
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!("{} ({}) {}", r.campaign, r.date, r.component))
                            .strong(),
                    );
                    ui.label(&r.summary);
                    if !r.remedy.is_empty() {
                        ui.label(RichText::new(format!("Remedy: {}", r.remedy)).weak());
                    }
                }
            }
        });
        card(ui, pal, "Battery and charging", |ui| {
            ui.label(RichText::new("About 20 seconds of the voltage the engine computer sees. Engine running: is it charging this battery well. Engine off, after the vehicle has sat an hour: how charged it is.").weak());
            ui.horizontal(|ui| {
                ui.radio_value(&mut self.battery_agm, true, "AGM");
                ui.radio_value(&mut self.battery_agm, false, "flooded");
                if ui.button("Measure").clicked() {
                    measure = true;
                }
            });
            if let Some(c) = &self.charging {
                ui.label(RichText::new(&c.verdict).color(if c.ok { pal.text } else { pal.amber }));
                ui.label(
                    RichText::new(format!(
                        "{} samples, {:.2} V average ({:.2} to {:.2}), engine {}",
                        c.samples,
                        c.avg,
                        c.min,
                        c.max,
                        if c.running { "running" } else { "off" }
                    ))
                    .small()
                    .weak(),
                );
            }
            // the battery fitted, for a parked vehicle's charging level (ICA-180)
            if self.battery_told != Some(self.battery_agm) {
                self.battery_told = Some(self.battery_agm);
                let _ = self.tx.send(Cmd::BatteryKind(if self.battery_agm {
                    icarus_obd::charging::Battery::Agm
                } else {
                    icarus_obd::charging::Battery::Flooded
                }));
            }
            ui.separator();
            if let Some(setup) = self.crank.ui(ui, pal, self.battery_agm) {
                self.live_on = false;
                let _ = self.tx.send(Cmd::Crank(setup));
            }
        });
        card(ui, pal, "On-board test results (Mode 06)", |ui| {
            ui.label(RichText::new("Each emissions monitor's last measurement against its limits: a value near a limit shows a part on its way out before a code sets; misfire counts per cylinder.").weak());
            if ui
                .button(if self.selftests.is_some() {
                    "Read again"
                } else {
                    "Read"
                })
                .clicked()
            {
                read_selftests = true;
            }
            if let Some(r) = &self.selftests {
                if r.is_empty() {
                    ui.label("The engine module gave none.");
                }
                let mut last = None;
                for t in r {
                    if last != Some(t.mid) {
                        ui.add_space(4.0);
                        ui.label(RichText::new(t.monitor_label()).strong());
                        last = Some(t.mid);
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(if t.passed() { "pass" } else { "FAIL" })
                                .strong()
                                .color(if t.passed() { pal.green } else { pal.red }),
                        );
                        ui.label(t.test_label());
                        ui.label(RichText::new(icarus_obd::report::selftest_values(t)).weak());
                    });
                }
            }
        });
        let mut check_health = false;
        card(ui, pal, "Health check", |ui| {
            ui.label(RichText::new("How everything looks, beside this vehicle's own earlier checks: failed codes (every module), monitors not yet run, misfire counts and the total fuel trim per bank (warm idle, and a cruise when driving). It reads every module's codes first (as long as a module scan), then samples the fuel trims for a few seconds; the status line says where it is. Reads only; each check is kept in the vehicle's folder (Logs/health-history.jsonl).").weak());
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        !self.checking_health,
                        egui::Button::new(if self.health.is_some() {
                            "Check again"
                        } else {
                            "Check"
                        }),
                    )
                    .clicked()
                {
                    check_health = true;
                }
                if self.checking_health {
                    ui.spinner();
                    ui.label(
                        RichText::new(
                            "keep the engine running (warm, at idle or a steady cruise): the status line says what is being read",
                        )
                        .small()
                        .weak(),
                    );
                }
            });
            match &self.health {
                None => {}
                Some(Err(why)) => {
                    ui.colored_label(pal.amber, why);
                }
                Some(Ok(h)) => {
                    use icarus_obd::health::Kind;
                    ui.label(RichText::new(&h.check.entry.when).small().weak());
                    for s in &h.said {
                        ui.horizontal_wrapped(|ui| {
                            let (col, on) = match s.kind {
                                Kind::Drift => (pal.red, true),
                                Kind::Changed => (pal.amber, true),
                                Kind::Steady => (pal.green, false),
                                Kind::Info => (pal.text, false),
                            };
                            dot(ui, col, on);
                            ui.label(&s.text);
                        });
                    }
                    for n in &h.check.notes {
                        ui.label(RichText::new(n).small().weak());
                    }
                    match &h.kept {
                        Ok(p) => ui.label(
                            RichText::new(format!("Kept in {}", p.display()))
                                .small()
                                .weak(),
                        ),
                        Err(why) => ui.label(
                            RichText::new(format!("Not kept: {why}"))
                                .small()
                                .color(pal.amber),
                        ),
                    };
                }
            }
        });
        card(ui, pal, "Report", |ui| {
            ui.label(RichText::new("Everything above (and, if chosen, every module's codes) in one file to keep or show a mechanic, with search and parts links. Saved in ~/Documents/Icarus/reports.").weak());
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.report_all, "with every module");
                // a guest's report is shown here, not saved (ICA-172)
                let button = if self.guest {
                    "Show report"
                } else {
                    "Save report"
                };
                if ui.button(button).clicked() {
                    report = true;
                }
                if let Some(p) = &self.last_report {
                    if ui.button("Open the last one").on_hover_text(p).clicked() {
                        open_file(p);
                    }
                }
            });
            if let Some(text) = &self.shown_report {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Guest session: shown, not saved.").weak());
                    if ui.button("Copy").clicked() {
                        ui.ctx().copy_text(text.clone());
                    }
                });
                egui::ScrollArea::vertical()
                    .id_salt("guest-report")
                    .max_height(260.0)
                    .show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(text).monospace().small()).wrap());
                    });
            }
        });
        if let Some(p) = &info.profile {
            if !p.notes.is_empty() {
                card(ui, pal, "About this make", |ui| {
                    ui.label(p.notes.split_whitespace().collect::<Vec<_>>().join(" "));
                });
            }
        }
        let vin = info.vin.clone();
        self.open_links(links);
        if save_name {
            if let Some(v) = vin.clone() {
                match garage::set(&v, &self.name_edit) {
                    Ok(()) => {
                        if let Some(i) = self.info.as_mut() {
                            i.vehicle = Some(Described::parse(&self.name_edit))
                                .filter(|d| !d.name().is_empty());
                        }
                        self.status = "Name saved.".into();
                    }
                    Err(e) => self.error = Some(e),
                }
            }
        }
        if report {
            self.live_on = false;
            let _ = self.tx.send(Cmd::Report(self.report_all));
        }
        if ask_vin && !self.guest {
            if let Some(v) = vin.clone() {
                self.ask_nhtsa(ui.ctx(), move || {
                    Bg::Vin(icarus_obd::nhtsa::decode_vin(&v).map(Box::new))
                });
            }
        }
        if ask_recalls {
            if let Some(v) = self.info.as_ref().and_then(|i| i.vehicle.clone()) {
                if let Some(y) = v.year {
                    self.ask_nhtsa(ui.ctx(), move || {
                        Bg::Recalls(icarus_obd::nhtsa::recalls(&v.make, &v.model, y))
                    });
                }
            }
        }
        if measure {
            self.live_on = false;
            let b = if self.battery_agm {
                icarus_obd::charging::Battery::Agm
            } else {
                icarus_obd::charging::Battery::Flooded
            };
            let _ = self.tx.send(Cmd::Charging(20, b));
        }
        if read_selftests {
            self.live_on = false;
            let _ = self.tx.send(Cmd::SelfTests);
        }
        if check_health {
            self.live_on = false;
            self.checking_health = true;
            let _ = self.tx.send(Cmd::Health);
        }
        if ask_clear {
            self.confirms.clear =
                self.ask((None, "every engine and transmission module (OBD-II)".into()));
        }
    }

    /// The connected vehicle's saved tire setting, read again (after connecting, or saving one).
    fn refresh_tires(&mut self) {
        self.tires = self
            .info
            .as_ref()
            .and_then(|i| i.vin.as_deref())
            .and_then(icarus_obd::garage::tires)
            .and_then(|t| t.factor().ok().map(|f| (t, f)));
        self.refresh_gearing();
    }

    /// The connected vehicle's gearing, read again (after connecting, or saving its tires or its ratios): what the gear
    /// in use is worked out from (ICA-119), and what is entered, for the Tools page.
    fn refresh_gearing(&mut self) {
        let vin = self.info.as_ref().and_then(|i| i.vin.clone());
        self.drivetrain = vin.as_deref().map(icarus_obd::derived::drivetrain);
        self.gearing = vin
            .as_deref()
            .filter(|v| *v != icarus_obd::sim::VIN)
            .and_then(|v| icarus_obd::derived::load(&icarus_obd::fuel::folder(v)).ok())
            .filter(|g| !g.is_empty())
            .map(|g| g.words());
    }

    /// "Save a report and clear" in the clear's confirmation: the clear goes to the worker with the connection it was asked
    /// on, and the confirmation closes.
    fn clear_yes(&mut self, target: ClearTarget, on: worker::Connection) {
        self.live_on = false;
        let _ = self.tx.send(Cmd::Clear { target, on });
        self.status = "Saving a report, then clearing...".into();
        self.confirms.clear = None;
    }

    /// A confirmation of `what` on the connection open now (None when there is none: nothing is asked).
    fn ask<T>(&self, what: T) -> Option<confirm::Asked<T>> {
        self.info.as_ref().map(|i| confirm::Asked {
            what,
            on: i.connection.clone(),
        })
    }

    /// Whether this vehicle's Read-Only switch is on.
    fn is_read_only(&self, vin: &str) -> bool {
        self.read_only.contains(&vin.trim().to_uppercase())
    }

    fn open_links(&mut self, links: Vec<String>) {
        for url in links {
            if let Err(e) = lookup::open(&url) {
                self.error = Some(format!("could not open the browser: {e}"));
            }
        }
    }

    fn page_modules(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        if self.link != Link::On {
            ui.label("Connect on the Vehicle page first.");
            ui.add_space(8.0);
            // naming needs no vehicle
            self.findings_card(ui, pal);
            return;
        }
        ui.horizontal(|ui| {
            ui.label("Make");
            let auto = self
                .info
                .as_ref()
                .and_then(|i| i.profile.as_ref())
                .map_or("generic".to_string(), |p| p.name.clone());
            egui::ComboBox::from_id_salt("make")
                .selected_text(if self.profile_choice.is_empty() {
                    format!("from the VIN ({auto})")
                } else {
                    self.profile_choice.clone()
                })
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(self.profile_choice.is_empty(), "from the VIN")
                        .clicked()
                    {
                        self.profile_choice.clear();
                    }
                    for p in
                        icarus_obd::vehicles::load(icarus_obd::vehicles::user_dir().as_deref()).0
                    {
                        if ui
                            .selectable_label(self.profile_choice == p.id, &p.name)
                            .clicked()
                        {
                            self.profile_choice = p.id.clone();
                        }
                    }
                });
            ui.checkbox(&mut self.sweep, "every request ID 700-7F7 (slower)")
                .on_hover_text("Never 7DF or an answer ID (7E8-7EF, or one a vehicle profile names): a request there would look like another module's answer.");
            if self.scanning {
                ui.spinner();
            } else if ui.button("Scan").clicked() {
                self.scanning = true;
                self.live_on = false;
                let profile =
                    (!self.profile_choice.is_empty()).then(|| self.profile_choice.clone());
                let _ = self.tx.send(Cmd::Scan {
                    profile,
                    sweep: self.sweep,
                });
            }
        });
        if !self.scan_note.is_empty() {
            ui.label(RichText::new(&self.scan_note).weak());
        }
        ui.add_space(8.0);
        card(ui, pal, "Module data", |ui| {
            ui.label(RichText::new("Each module's own values (a dealer tool's data list), from the module-data set that fits this vehicle (icarus import obdb or abrp). Read only: data reads, paced; airbag modules identity only.").weak());
            ui.horizontal(|ui| {
                if self.reading_data {
                    ui.spinner();
                } else if ui.button("Read module data").clicked() {
                    self.reading_data = true;
                    self.live_on = false;
                    let _ = self.tx.send(Cmd::ModuleData);
                }
            });
            let mut chose = None;
            let mut get_from_obdb = None;
            match &self.module_data {
                None => {}
                Some(Err(why)) => {
                    ui.colored_label(pal.amber, why);
                    get_from_obdb = self.offer_obdb(ui, why);
                }
                Some(Ok(v)) => {
                    for n in &v.notes {
                        ui.label(RichText::new(n).small().weak());
                    }
                    chose = variant_choices(ui, pal, &v.asks);
                    for m in &v.modules {
                        egui::CollapsingHeader::new(format!("{}  {}", m.label, m.name))
                            .id_salt(("module-data", &m.label))
                            .default_open(true)
                            .show(ui, |ui| {
                                egui::Grid::new(("md", &m.label))
                                    .num_columns(2)
                                    .spacing(vec2(16.0, 2.0))
                                    .show(ui, |ui| {
                                        for (name, val, checked) in &m.values {
                                            ui.label(name);
                                            ui.label(if *checked {
                                                format!("{val}  (checked)")
                                            } else {
                                                val.clone()
                                            });
                                            ui.end_row();
                                        }
                                    });
                                for n in &m.notes {
                                    ui.label(RichText::new(n).small().weak());
                                }
                            });
                    }
                    if !v.attribution.is_empty() {
                        ui.label(RichText::new(&v.attribution).small().color(pal.dim));
                    }
                }
            }
            if let Some((make, model)) = get_from_obdb {
                self.ask_nhtsa(ui.ctx(), move || {
                    Bg::Obdb(get_obdb(&make, model.as_deref()))
                });
            }
            if let Some(cmd) = chose {
                self.reading_data = true;
                self.live_on = false;
                let _ = self.tx.send(cmd);
            }
        });
        self.findings_card(ui, pal);
        let mut links: Vec<String> = Vec::new();
        let all = icarus_obd::vehicles::load(icarus_obd::vehicles::user_dir().as_deref()).0;
        let chosen = icarus_obd::vehicles::find(&all, &self.profile_choice)
            .ok()
            .filter(|_| !self.profile_choice.is_empty());
        let profile = chosen.or(self.info.as_ref().and_then(|i| i.profile.as_ref()));
        let vehicle = self.info.as_ref().and_then(|i| i.vehicle.as_ref());
        // the make the worker clears on: the VIN's profile, not one chosen for its explanations
        let clear_make = self
            .info
            .as_ref()
            .and_then(|i| i.profile.as_ref())
            .map(|p| p.id.clone());
        let mut ask_clear: Option<(u16, u16, Dialect, String)> = None;
        let vins = modules_vin_check(self.info.as_ref(), &self.modules);
        for n in &vins.notes {
            ui.colored_label(pal.amber, format!("VINs: {n}."));
        }
        for m in &self.modules {
            let adv = self.levels.advanced;
            let title = module_title(&m.addr, adv);
            card(ui, pal, &title, |ui| {
                if adv && !(m.addr.checked && m.addr.source.is_empty()) {
                    ui.label(
                        RichText::new(module_provenance(m.addr.checked, &m.addr.source))
                            .small()
                            .weak(),
                    );
                }
                // a module keeping a VIN other than most modules' (ICA-178): said, and that VIN never in full
                if let Some(flag) = vins.flag((m.addr.rx(), m.addr.ext)) {
                    ui.colored_label(pal.amber, icarus_obd::report::capital(flag));
                }
                let identity = vins.identity_shown(&m.identity);
                egui::Grid::new(("id", m.addr.tx))
                    .num_columns(2)
                    .spacing(vec2(16.0, 4.0))
                    .show(ui, |ui| {
                        for (what, v) in &identity {
                            row(ui, what, v);
                        }
                        if let Some(unit) = icarus_obd::headunit::of_identity(&identity) {
                            row(ui, "head unit", &unit);
                        }
                    });
                // Advanced: what it did not give, each with the request and why (a refusal's words)
                if adv && !m.notes.is_empty() {
                    ui.label(RichText::new("Not given:").small().strong());
                    for n in &m.notes {
                        ui.label(RichText::new(n).small().weak());
                    }
                }
                match &m.dtcs {
                    Err(why) if adv => {
                        ui.label(
                            RichText::new("None of Icarus's requests gave its trouble codes:")
                                .weak(),
                        );
                        ui.add(egui::Label::new(RichText::new(why).small().weak()).wrap());
                    }
                    Err(_) => {
                        ui.label(
                            RichText::new("This module would not tell us its trouble codes.")
                                .weak(),
                        );
                    }
                    Ok(read) => {
                        let (d, codes) = (&read.dialect, &read.codes);
                        let lang = d.name();
                        // a module listing every code it can set, none failed (UDS 19 02 FF), is clean (ICA-207)
                        if let Some(clean) = clean_codes_label(read, lang) {
                            ui.label(RichText::new(clean).color(pal.green));
                        }
                        for c in codes {
                            let confirmed = c.states.iter().any(|s| {
                                matches!(*s, "confirmed" | "stored" | "warning light requested")
                            });
                            let extra = code_extra(&c.states, c.failure_type, lang, adv);
                            code_row(
                                ui,
                                pal,
                                &c.code,
                                &extra,
                                if confirmed { pal.red } else { pal.amber },
                                profile,
                                vehicle,
                                self.info.as_ref().and_then(|i| i.vin.as_deref()),
                                &mut links,
                            );
                            // the module's own freeze frame for this code, beside it (ICA-176)
                            let kept = snapshot_lines(&m.snapshots, &c.code, c.failure_type);
                            if !kept.is_empty() {
                                ui.label(
                                    RichText::new("What the module kept when the code set:")
                                        .small()
                                        .strong(),
                                );
                                for line in kept {
                                    ui.add(
                                        egui::Label::new(RichText::new(line).small().weak()).wrap(),
                                    );
                                }
                            }
                        }
                        if let Some(more) = read.others() {
                            ui.label(RichText::new(more).small().color(pal.dim));
                        }
                        // Advanced: why a module's snapshot records were not read, or not all of them
                        if adv {
                            for n in &m.snapshots.notes {
                                ui.add(egui::Label::new(RichText::new(n).small().weak()).wrap());
                            }
                        }
                        // airbag modules: never cleared by Icarus (clear::refused); say so where the button would be. The
                        // clear path takes 11-bit IDs on the main bus only: a 29-bit module, one answering outside
                        // 700-7FF (GM's body range) or one on Ford's MS-CAN gets no button
                        let small = |id: u32| u16::try_from(id).ok().filter(|i| *i <= 0x7FF);
                        let airbag = icarus_obd::actuator::is_airbag(m.addr.tx, &m.addr.name)
                            || icarus_obd::actuator::is_airbag(m.addr.rx(), "")
                            || m.addr.kind.eq_ignore_ascii_case("airbag");
                        // as the worker judges it (ICA-200): on the make the VIN picks, where its profile names no
                        // airbag module a module of unknown kind could be it, so it gets no button and says why
                        let unknown = icarus_obd::clear::refused_on(
                            &all,
                            clear_make.as_deref(),
                            m.addr.tx,
                            m.addr.rx(),
                            &m.addr.name,
                        )
                        .filter(|why| {
                            small(m.addr.tx).is_some() && why.contains("could be the airbag module")
                        });
                        let clear_ids = small(m.addr.tx)
                            .zip(small(m.addr.rx()))
                            .filter(|(t, r)| {
                                icarus_obd::clear::refused_on(
                                    &all,
                                    clear_make.as_deref(),
                                    (*t).into(),
                                    (*r).into(),
                                    &m.addr.name,
                                )
                                .is_none()
                            })
                            .filter(|_| m.addr.ext.is_none() && !m.addr.on_ms_can());
                        if !codes.is_empty() && !airbag {
                            if let Some(why) = &unknown {
                                ui.label(
                                    RichText::new(format!(
                                        "Not cleared by Icarus: {}.",
                                        why.trim_start_matches("refused: ")
                                    ))
                                    .small()
                                    .color(pal.dim),
                                );
                            }
                        }
                        if !codes.is_empty() && airbag {
                            ui.label(
                                RichText::new(
                                    "Airbag codes are never cleared by Icarus: a dealer or an airbag specialist \
                                     clears them after the repair.",
                                )
                                .small()
                                .color(pal.dim),
                            );
                        }
                        // a key module (immobilizer, smart key, certification) by its profile kind or name: no button
                        // either (clear_module refuses it by address too, `fence`)
                        let key = icarus_obd::fence::Kind::of(&m.addr.kind, &m.addr.name).is_some();
                        if !codes.is_empty() && key {
                            ui.label(
                                RichText::new(
                                    "A key module's codes are never cleared by Icarus: its identity and codes are \
                                     read, nothing else.",
                                )
                                .small()
                                .color(pal.dim),
                            );
                        }
                        // a module behind a gateway is read only in this build (no clear path carries its address)
                        if let Some((tx, rx)) =
                            clear_ids.filter(|_| !codes.is_empty() && !airbag && !key)
                        {
                            if ui.button("Clear this module's codes...").clicked() {
                                ask_clear = Some((
                                    tx,
                                    rx,
                                    *d,
                                    format!("{:03X} {}", m.addr.tx, m.addr.name),
                                ));
                            }
                        }
                    }
                }
            });
        }
        if let Some((tx, rx, d, label)) = ask_clear {
            self.confirms.clear = self.ask((Some((tx, rx, d)), label));
        }
        if !self.unreachable.is_empty() {
            card(ui, pal, "Not reachable yet", |ui| {
                for u in &self.unreachable {
                    ui.label(u);
                }
            });
        }
        self.open_links(links);
    }

    fn findings_card(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        let guest = self.guest;
        card(ui, pal, "Findings to name", |ui| {
            self.findings.show(ui, pal, guest)
        });
    }

    fn page_live(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        let Some(info) = &self.info else {
            ui.label("Connect on the Vehicle page first.");
            return;
        };
        let offered = info.live.clone();
        if self.live_on && self.gauges_on {
            ui.label(RichText::new("The trail gauges are being read (their page); Start here reads these values instead.").weak());
        }
        if self.parked {
            ui.label(
                RichText::new(format!(
                    "Parked: no module answers, so the values are not asked for. Every {:.0} s the battery is read and \
                     the engine computer asked once; the values come back when the battery shows the engine running \
                     or anything answers. To read now: Stop and Start here, start a recording, or run any read (Scan, \
                     a report).",
                    worker::PARKED_LOOK
                ))
                .color(pal.amber),
            );
        }
        ui.horizontal(|ui| {
            if self.live_on && !self.gauges_on {
                if ui.button("Stop").clicked() {
                    self.live_on = false;
                    self.stop_recording();
                    let _ = self.tx.send(Cmd::Live(vec![]));
                }
                ui.spinner();
            } else if ui
                .add_enabled(
                    !self.chosen.is_empty() && !self.scanning,
                    egui::Button::new("Start"),
                )
                .clicked()
            {
                self.live_on = true;
                self.gauges_on = false;
                self.send_live();
            }
            if let Some((rows, n, file)) = self.recording.as_ref().map(|r| (r.rows, r.values, r.path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| "no file yet: waiting for the first row the vehicle answers".into()))) {
                if ui.button("Stop recording").clicked() {
                    self.stop_recording();
                }
                ui.label(RichText::new(format!("● recording {n} values, {rows} rows")).color(pal.red)).on_hover_text(file);
            } else if ui
                .add_enabled(!self.scanning, egui::Button::new("Record drive"))
                .on_hover_text(
                    "Record every value the vehicle offers (fuel trims, timing, air flow, throttle and mixture every sweep, \
                     the rest every few seconds) and each module's own values (transmission temperature, knock...: the \
                     vehicle's module-data set, answers kept; the watch list's values every sweep, the list beside this \
                     button, the lists in Settings) until stopped, keeping the laptop awake and going on through adapter drops; a tone and a \
                     notice when it starts, stalls, resumes and stops (Settings); see it on the Logs page",
                )
                .clicked()
            {
                self.start_recording();
            }
            // the watch list this recording reads (the one for every recording, at first)
            if self.recording.is_none() {
                let mut list = self.record_list.clone();
                egui::ComboBox::from_id_salt("record-list")
                    .selected_text(format!("watch: {list}"))
                    .show_ui(ui, |ui| {
                        for l in self.watch.lists() {
                            ui.selectable_value(&mut list, l.list.name.clone(), l.list.name);
                        }
                    })
                    .response
                    .on_hover_text("The module values this recording reads every sweep (Settings: Watch lists)");
                self.record_list = list;
            }
            if self.recording.is_none() && !self.gps_src.trim().is_empty() {
                // ICA-234: kept, so every recording (icarus record too) follows it until it is unticked
                if ui
                    .checkbox(&mut self.record_gps, "with GPS positions")
                    .on_hover_text("Latitude, longitude, elevation and GPS speed from the Tools page's GPS source, in the recording's file only; kept for every recording, icarus record's too")
                    .changed()
                {
                    self.save_gps();
                }
            }
            ui.label(
                RichText::new(format!(
                    "{} of {} values chosen; fewer values update faster",
                    self.chosen.len(),
                    offered.len()
                ))
                .weak(),
            );
        });
        // ICA-118: how fast the values come, all of them together
        if let Some(r) = readings_a_second(&self.history) {
            let fresh = self
                .reading_seen
                .values()
                .any(|t| t.elapsed() < std::time::Duration::from_secs(3));
            if fresh {
                ui.label(RichText::new(format!("{r:.1} readings a second")).weak())
                    .on_hover_text(
                        "All the values together, over the last five seconds. Fewer values chosen come more often each.",
                    );
            }
        }
        // ICA-218: the module values read every sweep, and the rows a second once known
        if let Some(r) = &self.recording {
            for line in &r.said {
                ui.add(egui::Label::new(RichText::new(line).weak()).wrap());
            }
        }
        // Advanced: the request going out now (ICA-76)
        let adv = self.levels.advanced;
        if adv {
            if let Some((_, id, b)) = self.sent_log.back() {
                let hex = b
                    .iter()
                    .map(|x| format!("{x:02X}"))
                    .collect::<Vec<_>>()
                    .join(" ");
                ui.label(
                    RichText::new(format!("Last request: {}  {hex}", id_text(*id)))
                        .small()
                        .monospace()
                        .weak(),
                );
            }
        }
        ui.add_space(6.0);
        let before = self.chosen.clone();
        ui.horizontal(|ui| {
            let label = if self.choosing {
                "Done choosing"
            } else {
                "Choose values"
            };
            if ui.button(label).clicked() {
                self.choosing = !self.choosing;
            }
            // every value at once, or none: the same as ticking or clearing each box (a recording keeps its own values)
            if ui
                .add_enabled(
                    self.chosen.len() < offered.len(),
                    egui::Button::new("Select all"),
                )
                .on_hover_text(
                    "Every value the vehicle offers; with many values each one updates more slowly",
                )
                .clicked()
            {
                let more: Vec<u8> = offered
                    .iter()
                    .copied()
                    .filter(|p| !self.chosen.contains(p))
                    .collect();
                self.chosen.extend(more);
            }
            if ui
                .add_enabled(
                    !self.chosen.is_empty(),
                    egui::Button::new("Clear selections"),
                )
                .clicked()
            {
                self.chosen.clear();
            }
        });
        ui.add_space(4.0);
        if self.choosing {
            card(ui, pal, "Values this vehicle offers", |ui| {
                let columns = cards::per_row(ui.available_width(), 270.0);
                let rows = offered.len().div_ceil(columns).max(1);
                ui.columns(columns, |cols| {
                    for (col, list) in cols.iter_mut().zip(offered.chunks(rows)) {
                        for p in list {
                            let d = j1979::pid(*p).unwrap();
                            let mut on = self.chosen.contains(p);
                            if col
                                .checkbox(&mut on, pid_label(*p, d.name, adv))
                                .on_hover_text(d.about)
                                .changed()
                            {
                                self.chosen.retain(|x| x != p);
                                if on {
                                    self.chosen.push(*p);
                                }
                            }
                        }
                    }
                });
            });
        }
        self.derived_card(ui, pal);
        let history = &self.history;
        let latest = |p: u8| history.get(&p).and_then(|h| h.back()).map(|x| x.1);
        if self.own_values.card(ui, pal, &latest) {
            self.logs.read_again();
        }
        let shown = self.chosen.clone();
        if shown.is_empty() {
            ui.label(
                RichText::new("No values chosen: Choose values lists what this vehicle offers.")
                    .weak(),
            );
        }
        if let Some((pid, act)) = self.card_grid(ui, pal, &shown, CardSize::Small) {
            cards::apply(&mut self.chosen, pid, act);
        }
        self.egr_card(ui, pal);
        if self.chosen != before {
            self.keep_cards();
            let same_values = {
                let set = |v: &[u8]| v.iter().copied().collect::<BTreeSet<u8>>();
                set(&before) == set(&self.chosen)
            };
            if self.live_on && !self.gauges_on && !same_values {
                self.send_live();
            }
        }
    }

    /// What the Maps page's map is given before it is drawn, on that page and on Tuning.
    fn feed_maps(&mut self) {
        // whose an image opened is, when it is not in a vehicle's folder (ICA-143)
        self.maps.vin = self.info.as_ref().and_then(|i| i.vin.clone());
        // the level for maps is the window's, changed on the page (ICA-138)
        self.maps.expert = self.levels.expert;
        // ICA-145: the live trace's readings: the latest of each, only while they are being read
        self.maps.look.live = maps::trace_readings(
            self.live_on && self.link == Link::On,
            &self.history,
            &self.reading_seen,
            std::time::Instant::now(),
        );
    }

    /// Reads what the open map's axes follow besides the values chosen, while a map is on screen and live values are read:
    /// asked again only when that changes.
    fn follow_map(&mut self) {
        let shown =
            matches!(self.page, Page::Maps | Page::Tuning) && self.live_on && !self.gauges_on;
        let offered = self.info.as_ref().map_or(&[][..], |i| &i.live);
        let needs: Vec<u8> = self
            .maps
            .trace_needs()
            .iter()
            .copied()
            .filter(|p| shown && offered.contains(p))
            .collect();
        if needs != self.map_needs {
            self.map_needs = needs;
            if self.live_on && !self.gauges_on {
                self.send_live();
            }
        }
    }

    /// Tuning (ICA-279): the live values as cards and in charts on the left, the map in use on the right with the cell the
    /// engine is in, a divider I can move between them, and a line of values at the bottom. It shows: nothing is sent to
    /// the vehicle beyond the live reads, and an edit is to the image in memory, saved on the Maps page.
    fn page_tuning(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        if !std::mem::replace(&mut self.tuning_seen, true) {
            self.maps.look.trace_on = true;
        }
        egui::Panel::bottom("tuning-line")
            .show_separator_line(true)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for p in self.chosen.iter().take(5) {
                        if let Some(c) = self.live_card(*p, CardSize::Small) {
                            let name = j1979::pid(*p).map_or("", |d| d.name);
                            ui.label(
                                RichText::new(format!("{name} {} {}", c.value, c.unit)).small(),
                            );
                            ui.add_space(8.0);
                        }
                    }
                    if let Some(r) = readings_a_second(&self.history).filter(|_| self.live_on) {
                        ui.label(
                            RichText::new(format!("{r:.0} readings a second"))
                                .small()
                                .weak(),
                        );
                    }
                });
            });
        egui::Panel::left("tuning-cards")
            .resizable(true)
            .default_size(360.0)
            .size_range(220.0..=900.0)
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("tuning-cards")
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.tuning_cards(ui, pal));
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::new().inner_margin(Margin {
                left: 12,
                ..Margin::ZERO
            }))
            .show(ui, |ui| self.maps.map_only(ui, pal));
    }

    fn tuning_cards(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        let Some(offered) = self.info.as_ref().map(|i| i.live.clone()) else {
            ui.label("Not connected: connect on the Vehicle page for live values. The map can be worked on without.");
            return;
        };
        let on = self.live_on && !self.gauges_on;
        ui.horizontal(|ui| {
            if on {
                if ui.button("Stop").clicked() {
                    self.live_on = false;
                    self.stop_recording();
                    let _ = self.tx.send(Cmd::Live(vec![]));
                }
                ui.spinner();
            } else if ui
                .add_enabled(!self.scanning, egui::Button::new("Start"))
                .on_hover_text(
                    "Reads the values chosen on Live data, and those the map's axes follow",
                )
                .clicked()
            {
                self.live_on = true;
                self.gauges_on = false;
                self.send_live();
            }
            if ui
                .button("Choose values")
                .on_hover_text("On Live data: the same cards, in the same order")
                .clicked()
            {
                self.page = Page::Live;
                self.choosing = true;
            }
        });
        ui.add_space(4.0);
        let shown = self.chosen.clone();
        if let Some((pid, act)) = self.card_grid(ui, pal, &shown, CardSize::Narrow) {
            cards::apply(&mut self.chosen, pid, act);
            self.keep_cards();
            if act == cards::Act::Hide && on {
                self.send_live();
            }
        }
        let mut add = Vec::new();
        for (title, pids) in cards::GROUPS {
            let (read, not): (Vec<u8>, Vec<u8>) = pids
                .iter()
                .copied()
                .filter(|p| offered.contains(p))
                .partition(|p| self.chosen.contains(p) || self.map_needs.contains(p));
            let series: Vec<cards::Series> = read
                .iter()
                .filter_map(|p| {
                    let c = self.live_card(*p, CardSize::Small)?;
                    Some(cards::Series {
                        pid: *p,
                        raw_unit: c.raw_unit,
                        name: j1979::pid(*p)?.name.to_string(),
                        now: format!("{} {}", c.value, c.unit),
                        history: c.history?,
                    })
                })
                .collect();
            if !series.is_empty() {
                cards::group(ui, pal, title, &series);
            }
            if !series.is_empty() && !not.is_empty() {
                let names: Vec<&str> = not
                    .iter()
                    .filter_map(|p| Some(j1979::pid(*p)?.name))
                    .collect();
                if ui
                    .small_button(format!("Add {} more", not.len()))
                    .on_hover_text(format!("Reads these too: {}", names.join(", ")))
                    .clicked()
                {
                    add = not;
                }
            }
            ui.add_space(8.0);
        }
        if !add.is_empty() {
            self.chosen.extend(add);
            self.keep_cards();
            if on {
                self.send_live();
            }
        }
    }

    /// Keeps the values chosen and their order for the vehicle connected (none in a guest session, which keeps nothing).
    fn keep_cards(&mut self) {
        let Some(vin) = self.info.as_ref().and_then(|i| i.vin.clone()) else {
            return;
        };
        if self.guest || icarus_obd::garage::unsavable(&vin).is_err() {
            return;
        }
        if let Err(e) = icarus_obd::garage::set_cards(&vin, &self.chosen) {
            self.status = format!("The values chosen could not be kept: {e}");
        }
    }

    /// The cards of `pids`, as many beside each other as fit: what a card's menu asked, if anything.
    fn card_grid(
        &self,
        ui: &mut egui::Ui,
        pal: &theme::Palette,
        pids: &[u8],
        size: CardSize,
    ) -> Option<(u8, cards::Act)> {
        let (least, text) = match size {
            CardSize::Narrow => (150.0, 20.0),
            CardSize::Small => (230.0, 26.0),
            CardSize::Large => (250.0, 44.0),
        };
        let mut asked = None;
        let per_row = cards::per_row(ui.available_width(), least);
        for row in pids.chunks(per_row) {
            ui.columns(per_row, |cols| {
                for (c, p) in cols.iter_mut().zip(row) {
                    let Some(card) = self.live_card(*p, size) else {
                        continue;
                    };
                    let act = c
                        .push_id(("card", *p), |ui| {
                            cards::show(ui, pal, &card, text, size != CardSize::Large)
                        })
                        .inner;
                    asked = asked.or(act.map(|a| (*p, a)));
                }
            });
            ui.add_space(8.0);
        }
        asked
    }

    /// What the card of standard value `pid` says now. The large ones are the trail gauges': speed corrected for the tires,
    /// and the lowest and highest.
    fn live_card(&self, pid: u8, size: CardSize) -> Option<cards::Card<'_>> {
        let d = j1979::pid(pid)?;
        let large = size == CardSize::Large;
        let h = self.history.get(&pid);
        let last = h.and_then(|h| h.back()).map(|x| x.1);
        let tires = match (pid, &self.tires) {
            (0x0D, Some((_, f))) => Some(*f),
            _ => None,
        };
        let f = tires.filter(|_| large).unwrap_or(1.0);
        let dec = match (large, pid) {
            // volts and pressure move in small steps: one decimal
            (true, 0x42 | 0x33) => 1,
            (true, _) | (false, 0x0C) => 0,
            // tenths of a degree, a mile an hour or a percent are as fine as these are read
            (false, _) if matches!(d.unit, "°C" | "km/h" | "%") => 1,
            (false, _) => 2,
        };
        let text = |v: f64| format!("{:.dec$}", logs::shown(d.unit, v * f).0);
        let mut lines = Vec::new();
        if large {
            lines.push((
                self.extremes
                    .get(&pid)
                    .map_or("low - · high -".to_string(), |&(lo, hi)| {
                        format!("low {} · high {}", text(lo), text(hi))
                    }),
                false,
            ));
        }
        match (tires, last) {
            (Some(f), _) if large => {
                lines.push((format!("corrected for the tires (x{f:.3})"), true))
            }
            (Some(f), Some(v)) => {
                let (x, unit) = logs::shown(d.unit, v * f);
                lines.push((
                    format!("{x:.1} {unit} corrected for the tires (x{f:.3})"),
                    true,
                ));
            }
            _ => {}
        }
        // what else the same answer held: a target, the second bank, turbo B (ICA-300)
        if !large {
            lines.extend(
                self.others
                    .get(&pid)
                    .into_iter()
                    .flatten()
                    .map(|v| (other_line(v), false)),
            );
        }
        let gauge = gauges::GAUGES.iter().find(|g| g.pid == pid);
        Some(cards::Card {
            pid,
            name: if large {
                d.name.to_string()
            } else {
                pid_label(pid, d.name, self.levels.advanced && size == CardSize::Small)
            },
            value: last.map_or("-".to_string(), text),
            // "psi absolute" for manifold and barometric pressure (ICA-224)
            unit: logs::pid_unit(pid, d.unit),
            // both units chosen: the other beside it
            also: last
                .and_then(|v| logs::pid_also(pid, d.unit, v * f))
                .map(|(x, u)| format!("{x:.1} {u}")),
            level: last.map_or(gauges::Level::Fine, |v| gauges::level(pid, v)),
            raw_unit: d.unit,
            history: h,
            lines,
            about: match gauge {
                Some(g) if large => g.about.to_string(),
                Some(g) if g.high_watch.is_some() || g.low_watch.is_some() => {
                    format!("{}\nFor a petrol engine in general: {}", d.about, g.about)
                }
                _ => d.about.to_string(),
            },
        })
    }

    /// The EGR card (ICA-96, icarus-obd's `egr`): commanded against actual (2C/2D, or 69), the EGR temperature (6B), the
    /// engine computer's EGR test results (Mode 06) judged, and each EGR code explained. Read on a button (it asks for the
    /// codes and test results too, so it stops the live values while it reads); reads only.
    fn egr_card(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        use icarus_obd::egr::Kind;
        let mut read = false;
        card(ui, pal, "EGR", |ui| {
            ui.label(RichText::new("Commanded against actual EGR opening, the EGR temperature, the engine computer's own EGR test results and each EGR code in plain words, with what it checks. Reads only; the limits are rules of thumb, the computer's monitor decides pass or fail. On an engine stand: icarus obd egr --stand (docs/EGR-STAND.md).").weak());
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        !self.reading_egr && !self.scanning,
                        egui::Button::new(if self.egr.is_some() {
                            "Read again"
                        } else {
                            "Read EGR"
                        }),
                    )
                    .clicked()
                {
                    read = true;
                }
                if self.reading_egr {
                    ui.spinner();
                }
            });
            match &self.egr {
                None => {}
                Some(Err(why)) => {
                    ui.colored_label(pal.amber, why);
                }
                Some(Ok(c)) => {
                    for (title, list) in c.sections() {
                        ui.label(RichText::new(title).strong());
                        for x in list {
                            ui.horizontal_wrapped(|ui| {
                                let (col, on) = match x.kind {
                                    Kind::Problem => (pal.red, true),
                                    Kind::Watch => (pal.amber, true),
                                    Kind::Ok => (pal.green, false),
                                    Kind::Info => (pal.text, false),
                                };
                                dot(ui, col, on);
                                ui.label(&x.text);
                            });
                        }
                    }
                }
            }
        });
        if read {
            self.live_on = false;
            self.reading_egr = true;
            let _ = self.tx.send(Cmd::Egr);
        }
    }

    /// What the values chosen give when put together (ICA-119, icarus-obd's `derived`): manifold vacuum, AFR as lambda x
    /// 14.7, each bank's total fuel trim, and the gear by ratio from the ratios entered for this vehicle (Tools), named
    /// once the ratio has held over the last readings;
    /// only those whose values are chosen, from each one's latest reading. Nothing more is asked of the vehicle.
    fn derived_card(&self, ui: &mut egui::Ui, pal: &theme::Palette) {
        use icarus_obd::derived;
        let chosen = self.chosen.clone();
        let drivetrain = self.drivetrain.as_ref().and_then(|d| d.as_ref().ok());
        let which = derived::available(&chosen, drivetrain.is_some());
        // why no gear, when engine speed and road speed are both chosen
        let no_gear = match &self.drivetrain {
            Some(Err(e)) if chosen.contains(&0x0C) && chosen.contains(&0x0D) => Some(e.as_str()),
            _ => None,
        };
        if which.is_empty() && no_gear.is_none() {
            return;
        }
        let latest = |p: u8| self.history.get(&p).and_then(|h| h.back()).map(|x| x.1);
        // the gear by ratio: the latest readings of engine speed and road speed, oldest first, the ratio held over them
        let gear = drivetrain.and_then(|d| {
            let last = |p: u8| -> Vec<f64> {
                let mut v: Vec<f64> = self.history.get(&p).map_or(vec![], |h| {
                    h.iter()
                        .rev()
                        .take(derived::GEAR_HOLD_ROWS)
                        .map(|x| x.1)
                        .collect()
                });
                v.reverse();
                v
            };
            let (rpm, kmh) = (last(0x0C), last(0x0D));
            let rows: Vec<(f64, f64)> = rpm.into_iter().zip(kmh).collect();
            d.held(&rows)
        });
        let values = derived::values(&latest, gear);
        card(ui, pal, "Worked out from these values", |ui| {
            egui::Grid::new("derived")
                .num_columns(2)
                .spacing(vec2(12.0, 4.0))
                .show(ui, |ui| {
                    for &k in &which {
                        ui.label(derived::label(k));
                        ui.label(
                            RichText::new(values[k].map_or("-".to_string(), |v| {
                                derived::text(k, v, logs::us_first())
                            }))
                            .strong(),
                        );
                        ui.end_row();
                    }
                });
            if which
                .iter()
                .any(|k| (derived::AFR_COMMANDED..derived::AFR_COMMANDED + 3).contains(k))
            {
                ui.label(
                    RichText::new(format!("{}.", derived::AFR_NOTE))
                        .small()
                        .weak(),
                );
            }
            if let Some(d) = drivetrain.filter(|_| which.contains(&derived::GEAR)) {
                ui.label(
                    RichText::new(format!(
                        "The gear is by ratio: named once engine speed against road speed has held within {:.0} % of \
                         one gear's ratio for {} readings (a locked converter); a higher gear slipping steadily by the \
                         step between two ratios reads as the lower one.",
                        d.tolerance() * 100.0,
                        derived::GEAR_HOLD_ROWS
                    ))
                    .small()
                    .weak(),
                );
                if let Some(c) = d.caution() {
                    ui.label(RichText::new(format!("Note: {c}.")).small().weak());
                }
            }
            if let Some(why) = no_gear {
                ui.label(
                    RichText::new(format!("Gear by ratio: {why}."))
                        .small()
                        .weak(),
                );
            }
        });
    }

    /// Trail gauges (ICA-27): the trail values the vehicle gives as big readouts, colored when one wants watching (amber)
    /// or stopping (red), with the lowest and highest since they started. Read through the same live polling as Live data,
    /// in its place.
    fn page_gauges(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        let Some(info) = &self.info else {
            ui.label("Connect on the Vehicle page first.");
            return;
        };
        let pids = gauges::gauge_pids(&info.live);
        if pids.is_empty() {
            ui.label("This vehicle offers none of the trail values (coolant, oil and intake temperatures, voltage, speed...).");
            return;
        }
        let on = self.live_on && self.gauges_on;
        ui.horizontal(|ui| {
            if on {
                if ui.button(RichText::new("Stop").size(16.0)).clicked() {
                    self.gauges_on = false;
                    self.live_on = false;
                    // a recording goes on reading its own values
                    if self.recording.is_some() {
                        self.send_live();
                    } else {
                        let _ = self.tx.send(Cmd::Live(vec![]));
                    }
                }
                ui.spinner();
            } else if ui
                .add_enabled(!self.scanning, egui::Button::new(RichText::new("Start").size(16.0)))
                .clicked()
            {
                self.gauges_on = true;
                self.live_on = true;
                self.extremes.clear();
                self.send_live();
            }
            ui.label(
                RichText::new(format!(
                    "{} values for the trail. Amber: watch it; red: stop and look. Lowest and highest since they started.",
                    pids.len()
                ))
                .weak(),
            );
        });
        ui.add_space(8.0);
        self.card_grid(ui, pal, &pids, CardSize::Large);
        ui.label(
            RichText::new("The bands are general ones for a petrol engine, not this vehicle's own limits: point at a gauge for them.")
                .small()
                .weak(),
        );
    }

    fn page_tests(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        let Some(info) = &self.info else {
            ui.label("Connect on the Vehicle page first. (The simulated vehicle with its engine off is sim:off.)");
            return;
        };
        let tests = info.tests.clone();
        let services = info.services.clone();
        let on = info.connection.clone();
        // the make tests and routines follow (ICA-222): a held test has no dialog of its own to say it
        ui.label(RichText::new(format!("Make: {}.", self.make_words())).weak());
        ui.add_space(4.0);
        if !services.is_empty() {
            card(ui, pal, "Service routines", |ui| {
                ui.label(RichText::new("Relearns, resets, TPMS, coding: each the maker's own routine, run once after a confirmation. Its conditions, the battery and the Read-Only switch are checked first; every run is logged.").weak());
                for s in &services {
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Run...").clicked() {
                            self.confirms.service = Some(confirm::Asked {
                                what: s.clone(),
                                on: on.clone(),
                            });
                            self.ask_battery();
                        }
                        ui.label(RichText::new(&s.name).strong());
                        ui.label(
                            RichText::new(format!(
                                "{}, routine {:04X}{}{}{}",
                                s.at(),
                                s.routine,
                                if s.wired { ", cable only" } else { "" },
                                if s.checked {
                                    ""
                                } else {
                                    ", not yet checked on a vehicle"
                                },
                                from_source(&s.source)
                            ))
                            .small()
                            .weak(),
                        );
                    });
                }
            });
        }
        card(ui, pal, "Before you test", |ui| {
            ui.label("Actuator tests make the vehicle move parts: fans, throttle, pumps, valves. Park it: in Park (or neutral with the parking brake on), wheels chocked for brake and ABS tests, people and hands clear.");
            ui.label("Hold the button to run a test. Letting go stops it at once and hands control back to the module; so does a time limit, a broken condition or a lost connection. Every test is logged in ~/.local/state/icarus/actions.log.");
        });
        if !self.test_note.is_empty() {
            ui.label(
                RichText::new(&self.test_note)
                    .strong()
                    .color(if self.holding.is_some() {
                        pal.amber
                    } else {
                        pal.text
                    }),
            );
            ui.add_space(4.0);
        }
        if tests.is_empty() {
            card(ui, pal, "No tests for this vehicle yet", |ui| {
                ui.label("The IDs behind each test (which output, which module) are each maker's own and often per model. A vehicle's tests go in its profile as [[test]] entries once they are known: from the maker's service information, or by watching what another scan tool sends while it runs the test.");
            });
            return;
        }
        let mut press: Option<(icarus_obd::actuator::TestDef, f64)> = None;
        let mut held_now: Option<String> = None;
        for t in &tests {
            card(ui, pal, &t.name, |ui| {
                ui.label(
                    RichText::new(format!(
                        "module {}, {}, up to {} s{}{}",
                        t.at(),
                        t.protocol.label(),
                        t.max_seconds,
                        if t.checked {
                            ""
                        } else {
                            " · IDs not yet checked on a vehicle"
                        },
                        from_source(&t.source)
                    ))
                    .small()
                    .weak(),
                );
                if !t.conditions.is_empty() {
                    ui.label(format!(
                        "Needs: {}",
                        t.conditions
                            .iter()
                            .map(|c| c.describe())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
                if !t.warning.is_empty() {
                    ui.label(RichText::new(&t.warning).color(pal.amber));
                }
                let value = self.test_values.entry(t.name.clone()).or_insert(25.0);
                ui.horizontal(|ui| {
                    ui.visuals_mut().widgets.inactive.bg_fill = pal.bg;
                    ui.visuals_mut().widgets.inactive.weak_bg_fill = pal.bg;
                    if t.control == icarus_obd::actuator::Control::Percent {
                        ui.add_enabled(
                            self.holding.is_none(),
                            egui::Slider::new(value, 0.0..=100.0).suffix(" %").integer(),
                        );
                    }
                    let mine = self.holding.as_deref() == Some(t.name.as_str());
                    let label = if mine {
                        "Running: let go to stop"
                    } else {
                        "Hold to run"
                    };
                    let b = ui.add_enabled(
                        self.holding.is_none() || mine,
                        egui::Button::new(RichText::new(label).strong().color(pal.on_accent()))
                            .fill(if mine { pal.amber } else { pal.accent })
                            .min_size(vec2(190.0, 34.0))
                            .sense(Sense::click_and_drag()),
                    );
                    if b.is_pointer_button_down_on() {
                        held_now = Some(t.name.clone());
                        if self.holding.is_none() {
                            press = Some((t.clone(), *value));
                        }
                    }
                    if mine {
                        if let (Some(w), Some(v)) =
                            (t.watch.and_then(j1979::pid), self.test_reading)
                        {
                            ui.label(
                                RichText::new(format!("{}: {v:.1} {}", w.name, w.unit)).strong(),
                            );
                        }
                    }
                });
            });
        }
        // start on press, keep alive while held, stop on release; never restart without a release in between
        if held_now.is_none() {
            self.release_needed = false;
        }
        match (&self.holding, held_now) {
            (None, Some(_)) if self.release_needed => {}
            (None, Some(_)) => {
                if let Some((def, value)) = press {
                    self.holding = Some(def.name.clone());
                    self.live_on = false;
                    self.test_note = format!("Starting: {}...", def.name);
                    let _ = self.tx.send(Cmd::TestStart { def, value });
                }
            }
            (Some(_), Some(_)) => {
                let _ = self.tx.send(Cmd::TestHold);
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(60));
            }
            (Some(_), None) => {
                let _ = self.tx.send(Cmd::TestStop);
                self.holding = None;
            }
            (None, None) => {}
        }
    }

    /// The profile the Bus page names IDs from: the one chosen on the Modules page, else the connected vehicle's (VIN).
    fn refresh_bus_names(&mut self) {
        let from_vin = self.info.as_ref().and_then(|i| i.profile.as_ref());
        let key = if self.profile_choice.is_empty() {
            from_vin.map(|p| p.id.clone()).unwrap_or_default()
        } else {
            self.profile_choice.clone()
        };
        if self.bus_names.0 == key {
            return;
        }
        let names = if self.profile_choice.is_empty() {
            icarus_obd::vehicles::bus_names(from_vin)
        } else {
            let all = icarus_obd::vehicles::load(icarus_obd::vehicles::user_dir().as_deref()).0;
            icarus_obd::vehicles::bus_names(icarus_obd::vehicles::find(&all, &key).ok())
        };
        self.bus_names = (key, names);
    }

    /// What the Bus and Learning pages watch through: the connected adapter, or a CAN interface or SLCAN adapter as
    /// written (ICA-67: `can0`, `can:can0`, `slcan:/dev/ttyACM0[@baud][#bitrate]`), opened for watching only.
    fn bus_source(&mut self, ui: &mut egui::Ui) {
        ui.radio_value(&mut self.bus_can, false, "the connected adapter");
        ui.radio_value(&mut self.bus_can, true, "a CAN interface or SLCAN adapter");
        if self.bus_can {
            ui.add(
                egui::TextEdit::singleline(&mut self.bus_ifname)
                    .hint_text("can0 or slcan:/dev/ttyACM0")
                    .desired_width(180.0),
            )
            .on_hover_text("A Linux CAN interface (can0, can:can0), or an SLCAN adapter on a serial port (slcan:/dev/ttyACM0, with @baud and #bit rate when not 115200 and 500k). Opened listen-only: nothing is sent onto the bus.");
        }
    }

    fn page_bus(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        let running = self.bus.as_ref().is_some_and(|b| b.running);
        ui.horizontal(|ui| {
            ui.add_enabled_ui(!running, |ui| self.bus_source(ui));
            if running {
                if ui.button("Stop").clicked() {
                    let _ = self.tx.send(Cmd::BusStop);
                }
                ui.spinner();
            } else if ui.button("Watch").clicked() {
                self.live_on = false;
                self.bus = None;
                self.bus_open = None;
                self.bus_plots.hist.iter_mut().for_each(|h| h.clear());
                let _ = self.tx.send(Cmd::BusStart(
                    self.bus_can.then(|| self.bus_ifname.trim().to_string()),
                    false,
                ));
            }
        });
        ui.label(RichText::new("Watching only: nothing is sent onto the bus. Press a pedal or a switch and see which byte follows (changed bytes light up). Diagnostic messages are put in words; actuator tests another tool runs, and settings it changes, are learned.").weak());
        // a CAN database names the bytes (ICA-88)
        ui.horizontal(|ui| {
            ui.label("CAN database (.dbc)");
            ui.add(
                egui::TextEdit::singleline(&mut self.bus_dbc_path)
                    .hint_text("optional: a vehicle's .dbc, to name the signals")
                    .desired_width(320.0),
            );
            if ui.button("Open").clicked() {
                let p = self.bus_dbc_path.trim().to_string();
                match std::fs::read_to_string(&p) {
                    Ok(t) => {
                        let d = icarus_core::dbc::parse(&t);
                        self.bus_dbc_note = format!(
                            "{} message(s){}",
                            d.messages.len(),
                            if d.skipped.is_empty() {
                                String::new()
                            } else {
                                format!("; left out: {}", d.skipped.join("; "))
                            }
                        );
                        self.bus_dbc = Some(d);
                    }
                    Err(e) => {
                        self.bus_dbc_note = format!("{p}: {e}");
                        self.bus_dbc = None;
                    }
                }
            }
            if self.bus_dbc.is_some() && ui.button("Close it").clicked() {
                self.bus_dbc = None;
                self.bus_dbc_note.clear();
            }
        });
        if !self.bus_dbc_note.is_empty() {
            ui.label(RichText::new(&self.bus_dbc_note).small().weak());
        }
        // captures other CAN tools read and write (ICA-247)
        ui.horizontal(|ui| {
            ui.label("Capture file (.log candump, .asc Vector)");
            ui.add(
                egui::TextEdit::singleline(&mut self.bus_file)
                    .hint_text("a file to open, or to save the last watch to")
                    .desired_width(320.0),
            );
            if ui
                .add_enabled(!running && self.bus_open.is_none(), egui::Button::new("Open"))
                .clicked()
            {
                let p = self.bus_file.trim().to_string();
                // read and put together off the UI thread: a big file takes a while
                let (tx, rx) = std::sync::mpsc::channel();
                let ctx = ui.ctx().clone();
                self.bus_open = Some(rx);
                self.bus_file_note = "Opening...".into();
                std::thread::spawn(move || {
                    let r = icarus_obd::canlog::read_file(&p).map(|records| {
                        let mut a = icarus_obd::bus::Analyzer::watching(
                            icarus_obd::fence::Fence::default(),
                        );
                        // a remote frame has no data: kept for saving, not counted in the table or the load
                        let remote = records.iter().filter(|r| r.remote).count();
                        for r in records.iter().filter(|r| !r.remote) {
                            a.add(&r.frame());
                        }
                        let at = records.last().map(|r| r.at).unwrap_or(0.0);
                        let mut v = worker::view(&a, at, false, Some(format!("opened {p}")));
                        let note = format!(
                            "Opened {} frame(s){}. Graphs follow a live watch only.",
                            records.len(),
                            if remote > 0 {
                                format!(" ({remote} remote, kept for saving but not in the table)")
                            } else {
                                String::new()
                            }
                        );
                        v.capture = records;
                        (v, note)
                    });
                    let _ = tx.send(r);
                    ctx.request_repaint();
                });
            }
            if let Some(rx) = &self.bus_open {
                match rx.try_recv() {
                    Ok(r) => {
                        self.bus_open = None;
                        match r {
                            Ok((v, note)) => {
                                self.bus_file_note = note;
                                self.bus_base = 0.0;
                                self.bus_plots.hist.iter_mut().for_each(|h| h.clear());
                                self.bus = Some(v);
                            }
                            Err(e) => self.bus_file_note = e,
                        }
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                    Err(_) => {
                        self.bus_open = None;
                        self.bus_file_note = "The file could not be read.".into();
                    }
                }
            }
            let can_save = !running && self.bus_open.is_none() && self.bus.as_ref().is_some_and(|b| !b.capture.is_empty());
            if ui
                .add_enabled(can_save, egui::Button::new("Save"))
                .on_hover_text("Writes the frames of the last watch (or the file opened) in the format the name ends in")
                .clicked()
            {
                let p = self.bus_file.trim().to_string();
                self.bus_file_note = match (
                    icarus_obd::canlog::Format::from_path(&p),
                    self.bus.as_ref(),
                ) {
                    (Some(f), Some(b)) => {
                        let base = self.bus_base;
                        let iface = if self.bus_can {
                            self.bus_ifname.trim().to_string()
                        } else {
                            "adapter".into()
                        };
                        let text = icarus_obd::canlog::write(f, &b.capture, &iface, base);
                        match std::fs::write(&p, text) {
                            Ok(()) => format!("Saved {} frame(s) to {p}.", b.capture.len()),
                            Err(e) => format!("{p}: {e}"),
                        }
                    }
                    (None, _) => "The file name must end in .log or .asc.".into(),
                    _ => "Nothing watched yet.".into(),
                };
            }
        });
        if !self.bus_file_note.is_empty() {
            ui.label(RichText::new(&self.bus_file_note).small().weak());
        }
        ui.add_space(8.0);
        card(ui, pal, "Listen with another device", |ui| {
            self.listen_body(ui, pal)
        });
        self.refresh_bus_names();
        let Some(b) = &self.bus else { return };
        ui.label(
            RichText::new(format!(
                "{} frames{}, {} IDs{}",
                b.frames,
                if b.fd_frames > 0 {
                    format!(" ({} CAN FD)", b.fd_frames)
                } else {
                    String::new()
                },
                b.rows.len(),
                b.ended
                    .as_ref()
                    .map(|e| format!(" ({e})"))
                    .unwrap_or_default()
            ))
            .weak(),
        );
        // how busy and how healthy the bus is (ICA-248)
        ui.label(RichText::new(bus_health(b)).small());
        self.bus_signal_graphs(ui, pal);
        let Some(b) = &self.bus else { return };
        ui.horizontal_top(|ui| {
            egui::ScrollArea::vertical()
                .id_salt("bus-ids")
                .max_height(420.0)
                .show(ui, |ui| {
                    egui::Grid::new("bus-table")
                        .striped(true)
                        .spacing(vec2(12.0, 2.0))
                        .show(ui, |ui| {
                            for h in ["ID", "what", "Hz", "count", "bytes"] {
                                ui.label(RichText::new(h).small().weak());
                            }
                            if self.bus_dbc.is_some() {
                                ui.label(RichText::new("signals").small().weak());
                            }
                            ui.end_row();
                            for (id, count, hz, data, ages, ext) in &b.rows {
                                let fd = if b.fd_ids.contains(&(*id, *ext)) {
                                    " FD"
                                } else {
                                    ""
                                };
                                ui.label(
                                    RichText::new(if *ext {
                                        format!("{id:08X}{fd}")
                                    } else {
                                        format!("{id:03X}{fd}")
                                    })
                                    .monospace(),
                                );
                                // what the profile calls it, cut to fit (a cut label shows the whole name on hover)
                                let what = bus_name(&self.bus_names.1, *id, *ext);
                                ui.allocate_ui_with_layout(
                                    vec2(200.0, 14.0),
                                    egui::Layout::left_to_right(egui::Align::Center),
                                    |ui| {
                                        ui.add(
                                            egui::Label::new(RichText::new(what).small())
                                                .truncate(),
                                        )
                                    },
                                );
                                ui.label(RichText::new(format!("{hz:.1}")).monospace());
                                ui.label(RichText::new(count.to_string()).monospace());
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    for (i, byte) in data.iter().enumerate() {
                                        let age = ages.get(i).copied().unwrap_or(f64::INFINITY);
                                        let col = if age < 1.0 { pal.amber } else { pal.text };
                                        ui.label(
                                            RichText::new(format!("{byte:02X}"))
                                                .monospace()
                                                .color(col),
                                        );
                                    }
                                });
                                if let Some(d) = &self.bus_dbc {
                                    ui.label(RichText::new(dbc_cell(d, *id, *ext, data)).small());
                                }
                                ui.end_row();
                            }
                        });
                });
            egui::ScrollArea::vertical()
                .id_salt("bus-log")
                .max_height(420.0)
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    ui.vertical(|ui| {
                        if b.log.is_empty() {
                            ui.label(RichText::new("No diagnostic messages yet.").weak());
                        }
                        for l in &b.log {
                            ui.label(RichText::new(l).monospace().small());
                        }
                    });
                });
        });
        if !b.learned.is_empty() || !b.settings.is_empty() || !b.services.is_empty() {
            ui.add_space(6.0);
            ui.label(format!(
                "Learned while watching: {} test(s), {} setting(s), {} routine(s). The Learning page names them and adds them to the vehicle's file.",
                b.learned.len(),
                b.settings.len(),
                b.services.len()
            ));
        }
        if running {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(250));
        }
    }

    /// Up to six decoded signals graphed over time (ICA-249).
    fn bus_signal_graphs(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        let (Some(dbc), Some(b)) = (&self.bus_dbc, &self.bus) else {
            return;
        };
        // the signals of the messages the bus has shown
        let mut offer: Vec<sigplot::Pick> = Vec::new();
        for (id, _, _, _, _, ext) in &b.rows {
            if let Some(m) = dbc.message(*id, *ext) {
                for s in &m.signals {
                    offer.push(sigplot::Pick {
                        id: *id,
                        ext: *ext,
                        signal: s.name.clone(),
                        unit: s.unit.clone(),
                    });
                }
            }
        }
        if offer.is_empty() && self.bus_plots.picks.is_empty() {
            return;
        }
        let mut toggled: Option<sigplot::Pick> = None;
        egui::CollapsingHeader::new(format!(
            "Graph signals ({} of {})",
            self.bus_plots.picks.len(),
            sigplot::MAX
        ))
        .id_salt("bus-signal-graphs")
        .default_open(!self.bus_plots.picks.is_empty())
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                for p in &offer {
                    let on = self.bus_plots.is_picked(p.id, p.ext, &p.signal);
                    let full = !on && self.bus_plots.picks.len() >= sigplot::MAX;
                    let mut v = on;
                    if ui
                        .add_enabled(!full, egui::Checkbox::new(&mut v, &p.signal))
                        .on_disabled_hover_text("Six signals at most: untick one first")
                        .changed()
                    {
                        toggled = Some(p.clone());
                    }
                }
            });
            if !self.bus_plots.picks.is_empty() && ui.small_button("Stop graphing all").clicked() {
                self.bus_plots.clear();
            }
            for (p, h) in self.bus_plots.picks.iter().zip(&self.bus_plots.hist) {
                let now = h
                    .back()
                    .map(|(_, v)| format!("{v:.2} {}", p.unit))
                    .unwrap_or_default();
                ui.label(RichText::new(format!("{}: {now}", p.signal)).small());
                graph(ui, pal, h);
            }
        });
        if let Some(p) = toggled {
            self.bus_plots.toggle(p);
        }
    }

    fn refresh_sessions(&mut self) {
        let vin = self.info.as_ref().and_then(|i| i.vin.clone());
        self.learn_sessions = icarus_obd::garage::logs_dir(vin.as_deref())
            .map(|d| icarus_obd::learning::sessions(&d))
            .unwrap_or_default();
    }

    fn ask_sarina(&mut self, ctx: &egui::Context, file: std::path::PathBuf) {
        self.sarina_busy = true;
        self.status = "Sarina is reading the session (she only reads)...".into();
        let name = file
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        self.sarina_answer = Some((name, Err("asking...".into())));
        let (tx, c) = (self.bg_tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Bg::Sarina(icarus_obd::learning::ask_sarina(&file)));
            c.request_repaint();
        });
    }

    /// Check my setup (ICA-216): `icarus doctor`'s checks, run on a thread of their own (bluetoothctl can take a few
    /// seconds), each with its verdict and what to do. Reads only; the adapter itself is asked only by `icarus doctor
    /// --adapter`, since the window may be connected to it.
    fn setup_check(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        use icarus_obd::doctor::Verdict;
        ui.label(RichText::new("Check my setup").strong());
        ui.add(egui::Label::new(RichText::new("Whether this computer is ready for Icarus: the adapters and who may open them, Bluetooth and a paired adapter, who holds an adapter, notices and tones, the version, the units, the Read-Only list and where the files are. It only reads: what to do is said, never done. icarus doctor says the same.").weak()).wrap());
        let label = if self.checking_setup {
            "Checking..."
        } else {
            "Check my setup"
        };
        if ui
            .add_enabled(!self.checking_setup, egui::Button::new(label))
            .clicked()
        {
            self.checking_setup = true;
            let (tx, c) = (self.bg_tx.clone(), ui.ctx().clone());
            std::thread::spawn(move || {
                let r = icarus_obd::doctor::run(&icarus_obd::systree::ThisSystem);
                let _ = tx.send(Bg::Setup(Box::new(r)));
                c.request_repaint();
            });
        }
        let Some(r) = &self.setup else {
            return;
        };
        ui.add_space(6.0);
        for c in &r.checks {
            let color = match c.verdict {
                Verdict::Ok => pal.green,
                Verdict::Note => pal.dim,
                Verdict::Warn => pal.amber,
                Verdict::Fail => pal.red,
            };
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(c.verdict.word()).color(color).strong());
                ui.label(RichText::new(c.title).strong());
                ui.label(&c.found);
            });
            if let Some(f) = &c.fix {
                ui.add(
                    egui::Label::new(RichText::new(format!("What to do: {f}")).color(color)).wrap(),
                );
            }
            if !c.lines.is_empty() {
                egui::CollapsingHeader::new(RichText::new("Details").small())
                    .id_salt(("setup-check", c.id))
                    .show(ui, |ui| {
                        for l in &c.lines {
                            ui.add(egui::Label::new(RichText::new(l).small().weak()).wrap());
                        }
                    });
            }
            ui.add_space(4.0);
        }
    }

    /// The window's own settings (the gear): the levels (Advanced shows more and unlocks module control; Tuning shows only while
    /// Advanced is on and asks first), the units, the theme, and the adapters, protocols and devices Icarus works with.
    fn page_app(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        ui.heading("Settings");
        ui.label(RichText::new("Icarus on this computer.").weak());
        ui.add_space(10.0);
        // each switch on its row, its words below it (wrapped: a grid's cells do not wrap)
        let row = |ui: &mut egui::Ui, name: &str, on: &mut bool, words: &str| -> bool {
            let changed = ui
                .horizontal(|ui| {
                    let c = switch(ui, pal, on).changed();
                    ui.label(RichText::new(name).strong());
                    c
                })
                .inner;
            ui.add(egui::Label::new(RichText::new(words).weak()).wrap());
            ui.add_space(10.0);
            changed
        };
        let mut adv = self.levels.advanced;
        if row(ui, "Advanced", &mut adv, "More detail on every page, and control of each module: actuator tests (the throttle and the rest), module settings, service routines, learning from another tool and the bus view.") {
            self.levels.set_advanced(adv);
            self.save_levels();
        }
        if self.levels.advanced {
            let mut tun = self.levels.tuning;
            if row(
                ui,
                "Tuning",
                &mut tun,
                "Maps and tuning files for the engine and the other computers.",
            ) {
                if tun {
                    self.tuning_ask = true;
                } else {
                    self.levels.tuning = false;
                    self.levels.expert = false;
                    self.save_levels();
                }
            }
        }
        ui.add_space(12.0);
        ui.label(RichText::new("Every change to a vehicle keeps its own checks, and a vehicle set to Read-Only in the Garage stays read-only at every level.").weak());
        ui.add_space(18.0);

        // units and looks (ICA-79): kept with the levels, on this computer
        ui.label(RichText::new("Units").strong());
        let mut u = self.levels.units;
        for x in levels::Units::ALL {
            ui.radio_value(&mut u, x, x.label());
        }
        ui.add(egui::Label::new(RichText::new("For speed, temperature, pressure, distance, fuel flow and torque on every page. Vehicles report metric; drive summaries give both.").weak()).wrap());
        if u != self.levels.units {
            self.levels.units = u;
            self.save_levels();
        }
        ui.add_space(14.0);
        ui.label(RichText::new("Theme").strong());
        let mut t = self.levels.theme;
        for x in levels::Theme::ALL {
            ui.radio_value(&mut t, x, x.label());
        }
        if t != self.levels.theme {
            self.levels.theme = t;
            self.save_levels();
        }
        ui.add_space(14.0);
        // ICA-209: what a recording tells the driver without a look at the screen; ICA-183: a gauge held red, a new code
        ui.label(RichText::new("Recording a drive").strong());
        let mut sound = !self.levels.record_quiet;
        ui.checkbox(
            &mut sound,
            "A tone and a notice when a recording starts, stalls, resumes and stops, or a trail gauge stays red",
        );
        ui.add(egui::Label::new(RichText::new(format!("Through the desktop's sound and notifications. A gauge is said once it has been red for {:.0} s, and again only after it is back in its normal band; a trouble code that appears during a drive (codes read again every {:.0} minutes while live values are read or a drive is recorded) is a notice with no tone. Off, none of these. icarus record has its own: --quiet, or ICARUS_QUIET=1.", gauges::RED_FOR, codecheck::EVERY / 60.0)).weak()).wrap());
        if sound == self.levels.record_quiet {
            self.levels.record_quiet = !sound;
            self.save_levels();
            let _ = self.tx.send(Cmd::RecordQuiet(self.levels.record_quiet));
        }
        // ICA-218: the module values read every sweep, not only in their turn, in named lists
        ui.add_space(8.0);
        self.watch_lists(ui);
        ui.add_space(18.0);
        self.setup_check(ui, pal);
        ui.add_space(18.0);

        // ICA-233: why the window connected where it did, or did not
        ui.label(RichText::new("Connections").strong());
        ui.add(egui::Label::new(RichText::new(format!(
            "Every connect attempt and how it ended, newest last{}. No VIN is kept in it, and nothing in a guest session.",
            connlog::path().map(|p| format!(" (all of them in {})", p.display())).unwrap_or_default()
        )).weak()).wrap());
        if self.conn_lines.is_empty() {
            ui.label(RichText::new("No attempt yet.").small().weak());
        }
        for l in &self.conn_lines {
            ui.add(egui::Label::new(RichText::new(l).small().monospace()).wrap());
        }
        ui.add_space(18.0);

        // the devices and their roles (ICA-80): talk, or listen only (never sent a request)
        ui.label(RichText::new("Devices").strong());
        ui.add(egui::Label::new(RichText::new("Talk: Icarus asks the vehicle through it. Listen only: it watches silently on the Bus page and is never sent a request (the USB cable on a Y-splitter while the Bluetooth adapter or another program talks).").weak()).wrap());
        let mut known: Vec<String> = Vec::new();
        for d in [
            Some(self.adapter.trim().to_string()),
            autoconn::remembered(),
        ]
        .into_iter()
        .flatten()
        .chain(self.roles.listen.clone())
        {
            if !d.is_empty() && !known.contains(&d) {
                known.push(d);
            }
        }
        let connected_to = (self.link == Link::On).then(|| self.adapter.trim().to_string());
        // ICA-131: beside each role, which jobs the device is capable of on the vehicle connected (any OBD-II vehicle's
        // needs without one): advice only
        let info = self.info.as_ref();
        let needs = icarus_obd::cables::needs_for(
            info.and_then(|i| i.profile.as_ref()).map(|p| p.id.as_str()),
            &icarus_obd::vehicles::VehicleFit::with(
                info.and_then(|i| i.vin.as_deref()),
                info.and_then(|i| i.vehicle.as_ref()),
            ),
        );
        let seen: Vec<autoconn::Candidate> = self
            .seen_usb
            .iter()
            .chain(&self.seen_paired)
            .cloned()
            .collect();
        let link_wired = info.map(|i| i.wired);
        let mut change: Option<(String, bool)> = None;
        egui::Grid::new("device-roles")
            .num_columns(3)
            .show(ui, |ui| {
                for d in &known {
                    ui.label(RichText::new(d).monospace());
                    let mut listen = self.roles.is_listen(d);
                    ui.horizontal(|ui| {
                        let busy = connected_to.as_deref() == Some(d.as_str());
                        ui.add_enabled_ui(!busy, |ui| {
                            ui.radio_value(&mut listen, false, "Talk");
                            ui.radio_value(&mut listen, true, "Listen only");
                        });
                        if busy {
                            ui.label(
                                RichText::new("(connected: disconnect to change)")
                                    .small()
                                    .weak(),
                            );
                        }
                    });
                    if listen != self.roles.is_listen(d) {
                        change = Some((d.clone(), listen));
                    }
                    let connected = connected_to.as_deref().zip(link_wired);
                    match devices::cable_row(d, &seen, connected, needs) {
                        Some((cap, row)) => {
                            ui.vertical(|ui| {
                                ui.label(RichText::new(cap.name).small().strong())
                                    .on_hover_text(cap.summary());
                                for (task, cell) in &row {
                                    let text = RichText::new(format!(
                                        "{}: {}",
                                        task.name(),
                                        cell.word(*task)
                                    ))
                                    .small();
                                    let text = if cell.capable() {
                                        text.color(pal.green)
                                    } else {
                                        text.weak()
                                    };
                                    let l = ui.label(text);
                                    if !cell.why().is_empty() {
                                        l.on_hover_text(cell.why().join("; "));
                                    }
                                }
                            });
                        }
                        None => {
                            ui.label(RichText::new("not an adapter Icarus reads").small().weak());
                        }
                    }
                    ui.end_row();
                }
            });
        ui.add(
            egui::Label::new(
                RichText::new(format!(
                    "Which jobs each device is capable of, for {}: advice only. Nothing that writes asks it, and a \
                     flash's own preflight decides. Hover a job for why; icarus cables lists every adapter Icarus knows.",
                    needs.name
                ))
                .small()
                .weak(),
            )
            .wrap(),
        );
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.new_device)
                    .hint_text("another device: /dev/ttyUSB0, bt:…")
                    .desired_width(220.0),
            );
            if ui
                .add_enabled(
                    !self.new_device.trim().is_empty(),
                    egui::Button::new("Add as listen only"),
                )
                .clicked()
            {
                change = Some((self.new_device.trim().to_string(), true));
                self.new_device.clear();
            }
        });
        if let Some((d, listen)) = change {
            self.roles.set_listen(&d, listen);
            if let Err(e) = self.roles.save() {
                self.error = Some(format!("The devices' roles were not saved: {e}"));
            }
        }
        ui.add_space(18.0);

        // what Icarus works with: the vehicle adapters and protocols, and the tuners and interfaces it recognises by their USB
        // IDs (icarus_obd::devices::KNOWN, the table in docs/INTERFACES.md)
        ui.label(RichText::new("Adapters and protocols").strong());
        ui.add(egui::Label::new(RichText::new("ELM327 and OBDLink (STN) adapters over USB, Bluetooth or Wi-Fi; a CAN interface through Linux's SocketCAN; a CAN-to-USB (slcan) adapter for listening only. OBD-II on every protocol those adapters speak (CAN, ISO 9141-2, KWP2000 on the K-line, J1850), and each module's own diagnostics on CAN (UDS and KWP2000).").weak()).wrap());
        ui.add_space(10.0);
        ui.label(RichText::new("Tuners and interfaces Icarus recognises").strong());
        egui::Grid::new("known-devices")
            .striped(true)
            .num_columns(3)
            .show(ui, |ui| {
                for h in ["Device", "USB ID", "What Icarus does with it"] {
                    ui.label(RichText::new(h).strong());
                }
                ui.end_row();
                for k in icarus_obd::devices::KNOWN {
                    ui.label(format!("{} {}", k.maker, k.name));
                    ui.label(match k.product {
                        Some(p) => format!("{:04x}:{p:04x}", k.vendor),
                        None => format!("{:04x} (any)", k.vendor),
                    });
                    ui.add(egui::Label::new(RichText::new(k.note).weak()).wrap());
                    ui.end_row();
                }
            });
    }

    /// A second device listening while the connected one talks (ICA-80): which one, start and stop, and what it saw beside
    /// what Icarus sent.
    fn listen_body(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        let devices = self.roles.listen.clone();
        if devices.is_empty() {
            ui.add(egui::Label::new(RichText::new("Set a device to listen only in Settings (the gear): the USB cable on a Y-splitter, for example, while the Bluetooth adapter talks. It is never sent a request: it watches what another device or program asks and what the modules answer.").weak()).wrap());
            return;
        }
        self.listen_pick = self.listen_pick.min(devices.len() - 1);
        let running = self.listener.is_some();
        ui.horizontal(|ui| {
            ui.add_enabled_ui(!running, |ui| {
                egui::ComboBox::from_id_salt("listen-device")
                    .selected_text(&devices[self.listen_pick])
                    .show_ui(ui, |ui| {
                        for (i, d) in devices.iter().enumerate() {
                            ui.selectable_value(&mut self.listen_pick, i, d);
                        }
                    });
                let protos = [
                    (6u8, "CAN 11-bit, 500 kbit/s"),
                    (7, "CAN 29-bit, 500 kbit/s"),
                    (8, "CAN 11-bit, 250 kbit/s"),
                    (9, "CAN 29-bit, 250 kbit/s"),
                ];
                let shown = protos
                    .iter()
                    .find(|p| p.0 == self.listen_protocol)
                    .map_or("CAN", |p| p.1);
                egui::ComboBox::from_id_salt("listen-protocol")
                    .selected_text(shown)
                    .show_ui(ui, |ui| {
                        for (n, name) in protos {
                            ui.selectable_value(&mut self.listen_protocol, n, name);
                        }
                    });
            });
            if running {
                if ui.button("Stop listening").clicked() {
                    if let Some(l) = &self.listener {
                        l.stop();
                    }
                }
                ui.spinner();
            } else if ui.button("Listen").clicked() {
                let spec = devices[self.listen_pick].clone();
                // a guest session (ICA-172) keeps no capture: what is heard is shown only
                let dir = icarus_obd::drivelog::folders()
                    .into_iter()
                    .next()
                    .filter(|_| !icarus_obd::guest::on());
                let r = self.repaint.clone();
                let l = listen::start(&spec, self.listen_protocol, dir, move || r());
                self.listen_file = l.file.clone();
                self.listen_status = format!("Starting {spec}...");
                self.heard.clear();
                self.heard_frames = 0;
                self.listener = Some(l);
            }
        });
        if !self.listen_status.is_empty() {
            ui.label(RichText::new(&self.listen_status).weak());
        }
        if let Some(f) = &self.listen_file {
            ui.label(
                RichText::new(format!(
                    "Kept in {} (icarus import buslog learns from it).",
                    f.display()
                ))
                .small()
                .weak(),
            );
        }
        let hex = |b: &[u8]| {
            b.iter()
                .map(|x| format!("{x:02X}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        let sent: Vec<(u32, Vec<u8>)> = self
            .sent_log
            .iter()
            .map(|(_, id, b)| (*id, b.clone()))
            .collect();
        let seen: Vec<(u32, Vec<u8>)> = self
            .heard
            .iter()
            .map(|f| (f.id, listen::request_bytes(f)))
            .collect();
        let matched = sent.iter().filter(|s| seen.contains(s)).count();
        ui.label(format!(
            "The listener saw {} frames; {} of the {} requests Icarus sent here were seen by it.",
            self.heard_frames,
            matched,
            sent.len()
        ));
        ui.columns(2, |cols| {
            cols[0].label(RichText::new("Sent by Icarus (the talking device)").strong());
            for (id, b) in sent.iter().rev().take(14) {
                let mark = if seen.contains(&(*id, b.clone())) {
                    "  seen by it"
                } else {
                    ""
                };
                cols[0].label(RichText::new(format!("{id:03X}  {}{mark}", hex(b))).monospace());
            }
            cols[1].label(RichText::new("Requests the listener saw").strong());
            for (id, b) in seen.iter().rev().take(14) {
                let mark = if sent.contains(&(*id, b.clone())) {
                    "  (Icarus)"
                } else {
                    ""
                };
                cols[1].label(
                    RichText::new(format!("{id:03X}  {}{mark}", hex(b)))
                        .monospace()
                        .color(if mark.is_empty() { pal.accent } else { pal.dim }),
                );
            }
        });
        ui.add(egui::Label::new(RichText::new("A request the listener saw that Icarus did not send is another device or program asking (the OBDLink app, VF Tuner): what Icarus learns from.").small().weak()).wrap());
    }

    fn save_levels(&mut self) {
        if let Err(e) = self.levels.save() {
            self.error = Some(format!("Icarus's settings were not saved: {e}"));
        }
        // a page the levels no longer show is left for the vehicle's
        if !self.levels.allows(need(self.page)) {
            self.page = Page::Vehicle;
        }
    }

    fn page_settings(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        let Some(info) = &self.info else {
            ui.label("Connect on the Vehicle page first. (The simulated vehicle with its engine off is sim:off.)");
            return;
        };
        let defs = info.settings.clone();
        // the connected port, as it was opened (not the adapter field, which may have been edited since)
        let wired = info.wired;
        if !defs.is_empty() && !self.settings_asked {
            self.settings_asked = true;
            let _ = self.tx.send(Cmd::SettingsRead);
        }
        card(ui, pal, "Module settings", |ui| {
            ui.label("What dealer tools call customizations: a feature a module keeps switched on or off, or a value it keeps (a chime, a lock behaviour, a light).");
            ui.label("A change writes the module's memory, so Icarus asks first, needs the conditions (by default engine off, parked) and a wired adapter, keeps the value there before in the vehicle's Logs folder, reads the new one back, and puts the old one back if the module did not take it. Never airbags, immobiliser, keys or odometer.");
        });
        if !wired {
            ui.colored_label(pal.amber, "This adapter is not a USB cable (Bluetooth, Wi-Fi, or a port Linux does not put on USB): settings can be read, but changing one needs a wired adapter (USB).");
        }
        if defs.is_empty() {
            card(ui, pal, "No settings for this vehicle yet", |ui| {
                ui.label("Each maker's settings are its own, and they differ by model and year, so Icarus learns them from your vehicle: the Learning page watches another tool change one and names it.");
            });
            return;
        }
        ui.horizontal(|ui| {
            if ui.button("Read the values again").clicked() {
                let _ = self.tx.send(Cmd::SettingsRead);
            }
        });
        ui.add_space(4.0);
        let mut ask: Option<(icarus_obd::settings::SettingDef, Option<String>)> = None;
        for d in &defs {
            let view = self.setting_views.iter().find(|v| v.name == d.name);
            let now = view
                .map(|v| v.now.clone())
                .unwrap_or_else(|| "not read yet".into());
            // the value offered first is one it does not have now (chosen once its value is known)
            let mut unread = d.values.keys().next().cloned().unwrap_or_default();
            let pick = if view.is_some() {
                self.setting_pick.entry(d.name.clone()).or_insert_with(|| {
                    d.values
                        .keys()
                        .find(|k| **k != now)
                        .cloned()
                        .unwrap_or_default()
                })
            } else {
                &mut unread
            };
            card(ui, pal, &d.name, |ui| {
                ui.label(
                    RichText::new(format!(
                        "module {}, {}{}{}",
                        d.at(),
                        d.protocol.label(),
                        if d.checked {
                            ""
                        } else {
                            ", not yet checked on a vehicle"
                        },
                        from_source(&d.source)
                    ))
                    .small()
                    .weak(),
                );
                if !d.note.is_empty() {
                    ui.label(RichText::new(&d.note).small().weak());
                }
                ui.horizontal(|ui| {
                    ui.label("Now:");
                    ui.label(RichText::new(&now).strong());
                    ui.add_space(12.0);
                    if d.number.is_some() {
                        // a numeric setting (ICA-186): a number typed with its unit ("45mph"), bare only where the
                        // unit does not convert (`parse_value` says so)
                        ui.add(
                            egui::TextEdit::singleline(pick)
                                .hint_text(d.takes())
                                .desired_width(140.0),
                        )
                        .on_hover_text(d.takes());
                    } else {
                        egui::ComboBox::from_id_salt(("setting-pick", &d.name))
                            .selected_text(pick.as_str())
                            .show_ui(ui, |ui| {
                                for k in d.values.keys() {
                                    ui.selectable_value(pick, k.clone(), k);
                                }
                            });
                    }
                    if ui
                        .add_enabled(
                            wired && *pick != now && !pick.is_empty(),
                            egui::Button::new("Change..."),
                        )
                        .clicked()
                    {
                        ask = Some((d.clone(), Some(pick.clone())));
                    }
                    if let Some(back) = view.and_then(|v| v.undo_to.as_ref()) {
                        if ui
                            .add_enabled(
                                wired && *back != now,
                                egui::Button::new(format!("Undo the last change (back to {back})")),
                            )
                            .clicked()
                        {
                            ask = Some((d.clone(), None));
                        }
                    }
                });
            });
        }
        if let Some(a) = ask {
            self.confirms.setting = self.ask(a);
            self.ask_battery();
        }
    }

    /// Adds learned routine `i` (as named on the Learning page) to the user's file for make `profile_id` (ICA-220), as a
    /// setting or a test is added: unchecked, with the learner's cautious conditions; refused (nothing written) on an
    /// airbag module, a key module, or a module of unknown kind where the make's profile names no airbag module. Once
    /// added, the Tests page offers it.
    fn add_learned_service(&mut self, profile_id: &str, i: usize) {
        let Some((s, _)) = self.learn_services.get(i) else {
            return;
        };
        let s = s.as_learned();
        match icarus_obd::vehicles::add_service_to_user_file(profile_id, &s) {
            Ok(p) => {
                self.status = added_status(&p, ": the Tests page offers it under Service routines");
                self.error = None;
                self.learn_services[i].1 = true;
                if let Some(info) = self.info.as_mut() {
                    info.services.push(s);
                }
            }
            Err(e) => self.error = Some(e),
        }
    }

    fn page_learn(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        // Sarina is optional: nothing about her shows unless she is installed
        let sarina = icarus_obd::learning::sarina().is_some();
        let running = self.bus.as_ref().is_some_and(|b| b.running && b.learning);
        let other_watch = self.bus.as_ref().is_some_and(|b| b.running && !b.learning);
        card(ui, pal, "Learning from another tool", |ui| {
            ui.label("Icarus learns a vehicle's settings, output tests and service routines by watching another tool use them on it: a dealer tool, a shop scan tool, a phone app that does customizations. It only listens; the other tool does the work.");
            ui.label("1. A Y-splitter on the OBD port: the other tool on one side, Icarus's adapter on the other (or a CAN interface tapped into the bus). Ignition on, engine off.");
            ui.label("2. Start learning. Before each change in the other tool, type what you are about to do (\"seat belt chime off\") and press Mark: what the module accepts next is named by it. One change per mark works best.");
            ui.label(if sarina {
                "3. Stop. Name the values, add each to the vehicle's file; the Settings and Tests pages then offer them (a routine, the Tests page's service routines). The session is saved in the vehicle's Logs folder, and Sarina can read it and say what she makes of anything Icarus could not work out."
            } else {
                "3. Stop. Name the values, add each to the vehicle's file; the Settings and Tests pages then offer them (a routine, the Tests page's service routines). The session is saved in the vehicle's Logs folder."
            });
        });
        ui.horizontal(|ui| {
            ui.add_enabled_ui(!running && !other_watch, |ui| self.bus_source(ui));
            if running {
                if ui.button("Stop and save").clicked() {
                    let _ = self.tx.send(Cmd::BusStop);
                }
                ui.spinner();
            } else if ui
                .add_enabled(
                    !other_watch,
                    egui::Button::new(RichText::new("Start learning").color(pal.on_accent()))
                        .fill(pal.accent),
                )
                .clicked()
            {
                self.live_on = false;
                self.bus = None;
                self.learn_saved = None;
                self.sarina_answer = None;
                let _ = self.tx.send(Cmd::BusStart(
                    self.bus_can.then(|| self.bus_ifname.trim().to_string()),
                    true,
                ));
            }
        });
        if other_watch {
            ui.label(RichText::new("The Bus page is watching: stop it there first.").weak());
        }
        if running {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("About to do:");
                let r = ui.add(
                    egui::TextEdit::singleline(&mut self.learn_mark)
                        .hint_text("seat belt chime off")
                        .desired_width(320.0),
                );
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (ui.button("Mark").clicked() || enter) && !self.learn_mark.trim().is_empty() {
                    let _ = self
                        .tx
                        .send(Cmd::BusMark(std::mem::take(&mut self.learn_mark)));
                    r.request_focus();
                }
            });
        }
        if let Some(b) = &self.bus {
            if b.learning {
                ui.label(
                    RichText::new(format!(
                        "{} frames; learned so far: {} setting(s), {} test(s), {} routine(s); {} thing(s) seen but not learned",
                        b.frames,
                        b.settings.len(),
                        b.learned.len(),
                        b.services.len(),
                        b.notes.len()
                    ))
                    .weak(),
                );
                egui::ScrollArea::vertical()
                    .id_salt("learn-log")
                    .max_height(220.0)
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        for l in b.log.iter().filter(|l| !l.contains(" 7DF ")) {
                            let mark = l.contains("-- mark:");
                            ui.label(RichText::new(l).monospace().small().color(if mark {
                                pal.accent
                            } else {
                                pal.text
                            }));
                        }
                    });
            }
        }
        if running {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(250));
            return;
        }
        match &self.learn_saved {
            Some(Ok(p)) => {
                ui.add_space(6.0);
                ui.label(format!("Session saved: {p}"));
            }
            Some(Err(e)) => {
                ui.colored_label(pal.red, format!("The session could not be saved: {e}"));
            }
            None => {}
        }
        let profile = self
            .info
            .as_ref()
            .and_then(|i| i.profile.as_ref())
            .map(|p| (p.id.clone(), p.name.clone()));
        let add_label = profile.as_ref().map_or(
            "Connect to a vehicle with a make profile to add it".to_string(),
            |p| format!("Add to the {} file", p.1),
        );
        let mut add_setting: Option<usize> = None;
        let mut add_test: Option<usize> = None;
        for (i, ls) in self.learn_settings.iter_mut().enumerate() {
            card(
                ui,
                pal,
                &format!("Setting {:X} on module {}", ls.def.id, ls.def.at()),
                |ui| {
                    ui.label(RichText::new("The other tool changed this and the module took it. \"was\" is what it read just before. Name the setting and its values; it is added unchecked, to be changed only parked with the engine off.").weak());
                    ui.add_enabled_ui(!ls.added, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Name");
                            ui.add(
                                egui::TextEdit::singleline(&mut ls.def.name).desired_width(360.0),
                            );
                        });
                        for (old, new) in ls.names.iter_mut() {
                            ui.horizontal(|ui| {
                                let bytes = ls.def.values[old.as_str()]
                                    .iter()
                                    .map(|b| format!("{b:02X}"))
                                    .collect::<Vec<_>>()
                                    .join(" ");
                                ui.label(RichText::new(format!("{bytes:>8}")).monospace());
                                ui.add(egui::TextEdit::singleline(new).desired_width(160.0));
                                if old != new {
                                    ui.label(
                                        RichText::new(format!("(was {old:?})")).small().weak(),
                                    );
                                }
                            });
                        }
                        ui.checkbox(
                            &mut ls.def.extended,
                            "needs the extended session (seen: the tool opened it first)",
                        );
                    });
                    if ls.added {
                        ui.colored_label(
                            pal.green,
                            "In the vehicle's file: the Settings page offers it.",
                        );
                    } else if ui
                        .add_enabled(profile.is_some(), egui::Button::new(add_label.as_str()))
                        .clicked()
                    {
                        add_setting = Some(i);
                    }
                },
            );
        }
        for (i, (t, added)) in self.learn_tests.iter_mut().enumerate() {
            card(
                ui,
                pal,
                &format!("Output test {:X} on module {}", t.id, t.at()),
                |ui| {
                    ui.label(RichText::new("The other tool ran this output test. Name it after what it drives; it is added unchecked, with the most cautious conditions.").weak());
                    ui.add_enabled_ui(!*added, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Name");
                            ui.add(egui::TextEdit::singleline(&mut t.name).desired_width(360.0));
                        });
                    });
                    if *added {
                        ui.colored_label(
                            pal.green,
                            "In the vehicle's file: the Tests page offers it.",
                        );
                    } else if ui
                        .add_enabled(profile.is_some(), egui::Button::new(add_label.as_str()))
                        .clicked()
                    {
                        add_test = Some(i);
                    }
                },
            );
        }
        let mut add_service: Option<usize> = None;
        for (i, (s, added)) in self.learn_services.iter_mut().enumerate() {
            card(
                ui,
                pal,
                &format!("Service routine {:04X} on module {}", s.routine, s.at()),
                |ui| {
                    ui.label(RichText::new("The other tool started this routine and the module took it. Name it after what it does (a relearn, a reset...); it is added unchecked, run only parked with the engine off, over a cable, for 30 s at most, in the extended session.").weak());
                    ui.label(RichText::new(service_detail(s)).monospace().small());
                    ui.add_enabled_ui(!*added, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Name");
                            ui.add(egui::TextEdit::singleline(&mut s.name).desired_width(360.0));
                        });
                    });
                    if *added {
                        ui.colored_label(
                            pal.green,
                            "In the vehicle's file: the Tests page offers it under Service routines.",
                        );
                    } else if ui
                        .add_enabled(profile.is_some(), egui::Button::new(add_label.as_str()))
                        .clicked()
                    {
                        add_service = Some(i);
                    }
                },
            );
        }
        if !self.learn_notes.is_empty() {
            card(ui, pal, "Seen but not learned", |ui| {
                ui.label(RichText::new(if sarina {
                    "What the other tool did that Icarus does not make into a setting or a test. Sarina can say what she makes of it."
                } else {
                    "What the other tool did that Icarus does not make into a setting or a test."
                }).weak());
                for n in &self.learn_notes {
                    ui.label(format!("• {n}"));
                }
            });
        }
        if let Some(i) = add_setting {
            let id = profile.as_ref().map(|p| p.0.clone()).unwrap_or_default();
            match self.learn_settings[i].named() {
                Err(e) => self.error = Some(e),
                // the entry in my file, the session it was learned in beside it (ICA-177)
                Ok(d) => match icarus_obd::vehicles::add_learned_setting(&id, &d) {
                    Ok(p) => {
                        self.status = added_status(&p, "");
                        self.error = None;
                        self.learn_settings[i].added = true;
                        if let Some(info) = self.info.as_mut() {
                            info.settings.push(d);
                        }
                        self.settings_asked = false;
                    }
                    Err(e) => self.error = Some(e),
                },
            }
        }
        if let Some(i) = add_test {
            let id = profile.as_ref().map(|p| p.0.clone()).unwrap_or_default();
            let mut t = self.learn_tests[i].0.clone();
            t.name = t.name.trim().to_string();
            match icarus_obd::vehicles::add_learned_test(&id, &t) {
                Ok(p) => {
                    self.status = added_status(&p, ": it is on the Tests page now");
                    self.error = None;
                    self.learn_tests[i].1 = true;
                    if let Some(info) = self.info.as_mut() {
                        info.tests.push(t);
                    }
                }
                Err(e) => self.error = Some(e),
            }
        }
        if let Some(i) = add_service {
            let id = profile.as_ref().map(|p| p.0.clone()).unwrap_or_default();
            self.add_learned_service(&id, i);
        }
        // the saved sessions (Ask Sarina only when Sarina is installed)
        if !self.learn_sessions.is_empty() {
            let mut ask: Option<std::path::PathBuf> = None;
            card(ui, pal, "Sessions", |ui| {
                for p in self.learn_sessions.iter().take(8) {
                    let name = p
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("")
                        .to_string();
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&name).monospace());
                        if ui.small_button("Open").clicked() {
                            open_file(p);
                        }
                        if sarina
                            && ui
                                .add_enabled(
                                    !self.sarina_busy,
                                    egui::Button::new("Ask Sarina").small(),
                                )
                                .clicked()
                        {
                            ask = Some(p.clone());
                        }
                    });
                }
            });
            if let Some(p) = ask {
                self.ask_sarina(ui.ctx(), p);
            }
        }
        if let Some((name, answer)) = self.sarina_answer.as_ref().filter(|_| sarina) {
            card(ui, pal, &format!("Sarina on {name}"), |ui| {
                if self.sarina_busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Reading the session...");
                    });
                } else {
                    match answer {
                        Ok(t) => {
                            ui.add(egui::Label::new(t.as_str()).selectable(true));
                        }
                        Err(e) => {
                            ui.colored_label(pal.red, e);
                        }
                    }
                }
            });
        }
    }

    fn page_garage(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        use icarus_obd::garage;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "Vehicle folders in {}",
                    garage::library().display()
                ))
                .weak(),
            );
            if ui.button("Refresh").clicked() {
                self.garage = garage::vehicles();
                self.read_only = icarus_obd::lock::read_only();
                self.garage_details.clear();
                self.garage_edit = None;
                self.maintenance = Default::default();
            }
        });
        for (vin, _, _) in &self.garage {
            if !self.garage_details.contains_key(vin) {
                self.garage_details
                    .insert(vin.clone(), garage::details(vin));
            }
        }
        if self.garage.is_empty() {
            ui.label("No vehicles yet: each vehicle connected gets a folder here (OEM tunes, Custom tunes, Definitions, Reports, Logs).");
            return;
        }
        if self.garage_sel.is_none_or(|i| i >= self.garage.len()) {
            self.garage_sel = Some(0);
        }
        let mut action: Option<(&'static str, std::path::PathBuf, std::path::PathBuf)> = None;
        let mut save: Option<GarageEdit> = None;
        ui.columns(2, |cols| {
            for (i, (vin, name, _)) in self.garage.iter().enumerate() {
                let details = self.garage_details.get(vin).cloned().unwrap_or_default();
                let shown = garage::label(vin, name.as_deref().map(Described::parse).as_ref(), &details);
                if cols[0].selectable_label(self.garage_sel == Some(i), shown).clicked() {
                    self.garage_sel = Some(i);
                }
            }
            let ui = &mut cols[1];
            let Some((vin, name, dir)) = self.garage_sel.and_then(|i| self.garage.get(i)).cloned() else {
                ui.label("Choose a vehicle.");
                return;
            };
            let described = name.as_deref().map(Described::parse);
            let saved = GarageEdit::of(&vin, described.as_ref(), &self.garage_details.get(&vin).cloned().unwrap_or_default());
            if self.garage_edit.as_ref().is_none_or(|e| e.vin != vin) {
                self.garage_edit = Some(saved.clone());
            }
            let edit = self.garage_edit.as_mut().expect("just set");
            // its own name at the top, edited where it is shown
            let title = ui.add(
                egui::TextEdit::singleline(&mut edit.nickname)
                    .font(egui::FontId::proportional(19.0))
                    .hint_text("Give it a name")
                    .desired_width(f32::INFINITY),
            );
            let enter = title.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.add_space(4.0);
            egui::Grid::new(("garage-details", &vin)).num_columns(2).spacing(vec2(12.0, 6.0)).show(ui, |ui| {
                let field = |ui: &mut egui::Ui, label: &str, value: &mut String, hint: &str| {
                    ui.label(RichText::new(label).weak());
                    ui.add(egui::TextEdit::singleline(value).hint_text(hint).desired_width(220.0));
                    ui.end_row();
                };
                field(ui, "Year", &mut edit.year, "not set");
                field(ui, "Make", &mut edit.make, "not set");
                field(ui, "Model", &mut edit.model, "not set");
                field(ui, "Sub-model", &mut edit.sub_model, "not set");
                field(ui, "Engine size", &mut edit.engine_size, "not set (3.5L)");
                field(ui, "Engine", &mut edit.engine, "not set (V6)");
                field(ui, "Drivetrain", &mut edit.drivetrain, "not set");
                field(ui, "Transmission", &mut edit.transmission, "not set");
                field(ui, "Miles", &mut edit.miles, "not set");
                ui.label(RichText::new("VIN").weak());
                ui.label(&vin);
                ui.end_row();
                ui.label(RichText::new("Read-Only").weak());
                let mut locked = self.read_only.contains(&vin);
                if switch(ui, pal, &mut locked)
                    .on_hover_text("On: Icarus clears, tests and changes nothing on this vehicle. Codes, live data, module values, reports and recordings still work.")
                    .changed()
                {
                    action = Some((if locked { "lock" } else { "unlock" }, dir.clone(), std::path::PathBuf::from(&vin)));
                }
                ui.end_row();
            });
            let changed = *edit != saved;
            ui.horizontal(|ui| {
                if ui.add_enabled(changed, egui::Button::new("Save")).clicked() || (enter && changed) {
                    save = Some(edit.clone());
                }
                if changed && ui.button("Undo changes").clicked() {
                    *edit = saved.clone();
                }
            });
            ui.add_space(6.0);
            if ui.button("Open the folder").clicked() {
                action = Some(("open", dir.clone(), dir.clone()));
            }
            let oem = garage::files(&dir, "OEM tunes").first().map(|f| dir.join("OEM tunes").join(&f.0));
            for sub in garage::FOLDERS {
                let files = garage::files(&dir, sub);
                card(ui, pal, &format!("{sub} ({})", files.len()), |ui| {
                    if sub == "OEM tunes" {
                        ui.label(RichText::new("Stock images, read-only: the way back. Never replaced, never edited.").small().weak());
                    }
                    for (f, size) in &files {
                        let path = dir.join(sub).join(f);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(f);
                            ui.label(RichText::new(format!("{} KB", size / 1024)).small().weak());
                            match sub {
                                "OEM tunes" | "Custom tunes" => {
                                    // a version is changes, not an image: it is seen against the OEM image it was made from
                                    if !icarus_core::version::is_version_file(&path) && ui.small_button("Open in Maps").clicked() {
                                        action = Some(("maps", path.clone(), dir.clone()));
                                    }
                                    if sub == "Custom tunes" {
                                        if let Some(o) = &oem {
                                            if ui.small_button("Compare with OEM").clicked() {
                                                action = Some(("compare", path.clone(), o.clone()));
                                            }
                                        }
                                    }
                                }
                                "Definitions" => {
                                    if ui.small_button("Use in Maps").clicked() {
                                        action = Some(("definition", path.clone(), dir.clone()));
                                    }
                                }
                                _ => {
                                    if ui.small_button("Open").clicked() {
                                        action = Some(("open", path.clone(), dir.clone()));
                                    }
                                }
                            }
                        });
                    }
                });
            }
            // the maintenance log: an odometer the window read live is offered only when it is this vehicle's
            let live = (self.info.as_ref().and_then(|i| i.vin.as_deref()) == Some(vin.as_str()))
                .then(|| {
                    maintenance::live_offer(
                        self.history.get(&0xA6).and_then(|h| h.back()).map(|x| x.1),
                        self.module_data.as_ref().and_then(|r| r.as_ref().ok()),
                    )
                })
                .flatten();
            self.maintenance.show(ui, pal, &dir, live);
            card(ui, pal, "Add a file", |ui| {
                ui.add(egui::TextEdit::singleline(&mut self.import_path).hint_text("/path/to/file.bin, .xdf or .a2l").desired_width(f32::INFINITY));
                ui.horizontal(|ui| {
                    if ui.button("As OEM tune (read-only)").clicked() {
                        action = Some(("oem", std::path::PathBuf::from(self.import_path.trim()), dir.clone()));
                    }
                    if ui.button("As custom tune").clicked() {
                        action = Some(("custom", std::path::PathBuf::from(self.import_path.trim()), dir.clone()));
                    }
                    if ui.button("As definition").clicked() {
                        action = Some(("def", std::path::PathBuf::from(self.import_path.trim()), dir.clone()));
                    }
                });
            });
            self.fuel_card.show(ui, pal, &vin, &dir, described.as_ref());
        });
        let first_def = |dir: &std::path::Path| {
            garage::files(dir, "Definitions")
                .into_iter()
                .find(|f| {
                    let n = f.0.to_lowercase();
                    n.ends_with(".xdf") || n.ends_with(".a2l")
                })
                .map(|f| dir.join("Definitions").join(f.0))
        };
        if let Some(e) = save {
            match e.parts() {
                Ok((name, details)) => {
                    let was = self
                        .garage
                        .iter()
                        .find(|(v, _, _)| *v == e.vin)
                        .and_then(|(_, n, _)| n.clone())
                        .unwrap_or_default();
                    // the description only when it changed (the vehicle's folder follows it)
                    let r = if Described::parse(&was).name() != name {
                        garage::set(&e.vin, &name)
                    } else {
                        Ok(())
                    };
                    match r.and_then(|_| garage::set_details(&e.vin, &details)) {
                        Ok(()) => {
                            self.garage = garage::vehicles();
                            self.garage_details.remove(&e.vin);
                            self.garage_edit = None;
                            self.status = "Saved.".into();
                        }
                        Err(err) => self.error = Some(err),
                    }
                }
                Err(err) => self.error = Some(err),
            }
        }
        match action {
            Some(("open", p, _)) => {
                open_file(&p);
            }
            Some((kind @ ("lock" | "unlock"), _, vin)) => {
                let vin = vin.display().to_string();
                match icarus_obd::lock::set(&vin, kind == "lock") {
                    Ok(()) => {
                        self.read_only = icarus_obd::lock::read_only();
                        self.status = if kind == "lock" {
                            "Read-Only on: nothing on this vehicle is cleared, tested or changed."
                                .into()
                        } else {
                            "Read-Only off.".into()
                        };
                    }
                    Err(e) => self.error = Some(e),
                }
            }
            Some(("maps", p, dir)) => {
                if let Some(d) = first_def(&dir) {
                    self.maps.def_path = d.display().to_string();
                }
                self.maps.bin_path = p.display().to_string();
                self.maps.cmp_path.clear();
                self.page = Page::Maps;
                if !self.maps.def_path.is_empty() {
                    self.maps.load();
                }
            }
            Some(("compare", custom, oem)) => {
                if let Some(d) = oem.parent().and_then(|p| p.parent()).and_then(first_def) {
                    self.maps.def_path = d.display().to_string();
                }
                self.maps.bin_path = oem.display().to_string();
                self.maps.cmp_path = custom.display().to_string();
                self.page = Page::Maps;
                if !self.maps.def_path.is_empty() {
                    self.maps.load();
                }
            }
            Some(("definition", p, _)) => {
                self.maps.def_path = p.display().to_string();
                self.page = Page::Maps;
            }
            Some((kind @ ("oem" | "custom" | "def"), src, dir)) => {
                let r = if kind == "def" {
                    // (nothing is added to a vehicle's folder in a guest session: ICA-172, as `garage::import` asks)
                    icarus_obd::guest::writes_io("a definition in a vehicle's folder")
                        .and_then(|()| std::fs::create_dir_all(dir.join("Definitions")))
                        .and_then(|_| {
                            let to = dir
                                .join("Definitions")
                                .join(src.file_name().unwrap_or_default());
                            std::fs::copy(&src, &to).map(|_| to)
                        })
                } else {
                    garage::import(&dir, &src, kind == "oem")
                };
                match r {
                    Ok(p) => {
                        self.status = format!("Added {}", p.display());
                        self.import_path.clear();
                    }
                    Err(e) => self.error = Some(format!("{}: {e}", src.display())),
                }
            }
            _ => {}
        }
    }

    /// The connected vehicle's transmission ratios (ICA-119), typed in from its service manual and kept in its folder's
    /// `gearing.toml`: with the axle ratio and tire saved above, the gear by ratio is worked out from them (Live data, the
    /// Logs page). Never filled in by Icarus.
    fn ratios_row(&mut self, ui: &mut egui::Ui, vin: &str) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("Transmission ratios");
            ui.add(
                egui::TextEdit::singleline(&mut self.t_ratios)
                    .hint_text("first gear first, from the service manual: 3.54 2.06 1.40 1.00 0.71")
                    .desired_width(330.0),
            );
            if ui
                .add_enabled(
                    !self.t_ratios.trim().is_empty(),
                    egui::Button::new("Save ratios"),
                )
                .on_hover_text(
                    "Live data and the Logs page then work out the gear by ratio from engine speed and the corrected \
                     speed, with the axle ratio and tire saved above",
                )
                .clicked()
            {
                let saved = icarus_obd::derived::parse_ratios(&self.t_ratios).and_then(|r| {
                    let dir = icarus_obd::garage::ensure(vin).map_err(|e| e.to_string())?;
                    icarus_obd::derived::update(&dir, |g| {
                        g.transmission = r;
                        Ok(())
                    })
                });
                match saved {
                    Ok((g, _)) => self.status = format!("Gearing saved: {}.", g.words()),
                    Err(e) => self.error = Some(e),
                }
                self.refresh_gearing();
            }
        });
        if let Some(g) = &self.gearing {
            ui.label(RichText::new(format!("saved: {g}")).weak());
        }
        match &self.drivetrain {
            Some(Err(why)) => {
                ui.label(
                    RichText::new(format!("The gear by ratio is not worked out yet: {why}."))
                        .small()
                        .weak(),
                );
            }
            // the speed reading taken as it is, said plainly
            Some(Ok(d)) => {
                if let Some(c) = d.caution() {
                    ui.label(RichText::new(format!("Note: {c}.")).small().weak());
                }
            }
            None => {}
        }
    }

    /// The calibration IDs the connected vehicle's modules reported, as the connection kept them in its folder
    /// (`calibration::read_and_keep`): the ECU a recipe is checked against (ICA-259). Empty when nothing is connected or
    /// the vehicle gave no VIN or no ID.
    fn ecu_ids(&mut self) -> Vec<String> {
        if self.link != Link::On {
            self.ecu_ids_kept = None;
            return vec![];
        }
        if let Some(ids) = &self.ecu_ids_kept {
            return ids.clone();
        }
        let Some(vin) = self.info.as_ref().and_then(|i| i.vin.as_deref()) else {
            return vec![];
        };
        let history = icarus_obd::calibration::folder(vin)
            .and_then(|d| icarus_obd::calibration::load(&d))
            .unwrap_or_default();
        let ids: Vec<String> = history
            .latest()
            .map(|s| s.modules.iter().flat_map(|m| m.ids.clone()).collect())
            .unwrap_or_default();
        self.ecu_ids_kept = Some(ids.clone());
        ids
    }

    /// The Tasks page's verified recipe (ICA-259): looked for beside the definition open on the Maps page, for the
    /// connected ECU, again only when the files or the ECU change (or "Check again" is pressed). With none, the page says
    /// why. Reads files only.
    fn look_for_recipe(&mut self) {
        let ids = self.ecu_ids();
        let files = self
            .maps
            .task_key()
            .unwrap_or_else(|| "no files".to_string());
        let key = format!("{files}|{}", ids.join(","));
        // only the cheap key is looked at each frame (the IDs are read once per connection); the files are cloned and read when it changes
        if self.tasks.key.as_deref() != Some(key.as_str()) {
            let config = icarus_obd::vehicles::user_dir()
                .and_then(|d| d.parent().map(std::path::Path::to_path_buf));
            self.tasks
                .reload(key, self.maps.task_inputs(), &ids, config.as_deref());
        }
    }

    /// The Tasks home (ICA-144): the task pressed either points to the page that does it or reads the vehicle.
    fn page_tasks(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        self.look_for_recipe();
        let connected = self.link == Link::On;
        if let Some(kind) = self.tasks.page(ui, pal, connected) {
            use icarus_core::tasks::TaskKind;
            match kind {
                TaskKind::CheckSpeedometer => self.page = Page::Tools,
                TaskKind::FuelTrimsByAirflow => self.page = Page::Logs,
                k => {
                    self.tasks.running = Some(k);
                    self.tasks.said = None;
                    let _ = self.tx.send(Cmd::Task(k));
                }
            }
        }
    }

    fn page_tools(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        card(ui, pal, "Tires and gears", |ui| {
            egui::Grid::new("tires")
                .num_columns(2)
                .spacing(vec2(12.0, 6.0))
                .show(ui, |ui| {
                    for (label, v, hint) in [
                        ("Stock tire", &mut self.t_stock, "265/70R16"),
                        ("New tire", &mut self.t_new, "285/75R16"),
                        ("Stock axle ratio", &mut self.t_gear, "3.91 (optional)"),
                        (
                            "Installed axle ratio",
                            &mut self.t_installed,
                            "after a regear (optional)",
                        ),
                        ("Speed", &mut self.t_speed, "65"),
                    ] {
                        ui.label(label);
                        ui.add(
                            egui::TextEdit::singleline(v)
                                .hint_text(hint)
                                .desired_width(160.0),
                        );
                        ui.end_row();
                    }
                });
            let num = |s: &str| s.trim().parse::<f64>().ok();
            match (
                icarus_core::tires::Tire::parse(&self.t_stock),
                icarus_core::tires::Tire::parse(&self.t_new),
            ) {
                (Ok(a), Ok(b)) => {
                    let (gear, installed, speed) = (
                        num(&self.t_gear),
                        num(&self.t_installed),
                        num(&self.t_speed).unwrap_or(65.0),
                    );
                    let installed = installed.filter(|_| gear.is_some());
                    let c = icarus_core::tires::change(a, b, speed, gear, installed);
                    ui.add_space(6.0);
                    for line in icarus_core::tires::explain(&c, speed, gear, installed) {
                        ui.label(line);
                    }
                    if let Some(vin) = self.info.as_ref().and_then(|i| i.vin.clone()) {
                        ui.add_space(6.0);
                        ui.checkbox(
                            &mut self.t_at_transmission,
                            "This vehicle measures speed at the transmission output (a regear counts too)",
                        );
                        ui.horizontal(|ui| {
                            if ui
                                .button("Save for this vehicle")
                                .on_hover_text(
                                    "Live data then shows its speed corrected for these tires",
                                )
                                .clicked()
                            {
                                let t = icarus_obd::garage::TireSetting {
                                    stock: self.t_stock.trim().to_string(),
                                    installed: self.t_new.trim().to_string(),
                                    at_transmission: self.t_at_transmission,
                                    stock_ratio: gear,
                                    installed_ratio: installed,
                                    measured: None,
                                };
                                match icarus_obd::garage::set_tires(&vin, Some(t)) {
                                    Ok(()) => {
                                        self.status =
                                            "Tires saved: Live data shows the corrected speed."
                                                .into()
                                    }
                                    Err(e) => self.error = Some(e),
                                }
                                self.refresh_tires();
                            }
                            if self.tires.is_some() && ui.button("Forget").clicked() {
                                let _ = icarus_obd::garage::set_tires(&vin, None);
                                self.refresh_tires();
                            }
                            if let Some((t, f)) = &self.tires {
                                ui.label(
                                    RichText::new(format!(
                                        "saved: {} on stock {}, speed x{f:.3}",
                                        t.installed, t.stock
                                    ))
                                    .weak(),
                                );
                            }
                        });
                        self.ratios_row(ui, &vin);
                    }
                }
                (Err(e), _) | (_, Err(e)) => {
                    ui.colored_label(pal.amber, e);
                }
            }
        });
        self.gps_card(ui, pal);
        if let Some(vin) = self.info.as_ref().and_then(|i| i.vin.clone()) {
            if !icarus_obd::garage::no_vehicle(&vin) {
                let dir = icarus_obd::fuel::folder(&vin);
                card(ui, pal, "Rough dyno", |ui| {
                    self.dyno_card.show(ui, pal, &dir)
                });
            }
        }
        card(ui, pal, "Speedometer check", |ui| {
            ui.label(RichText::new("At a steady speed, note what the gauge shows, what the engine computer reports (Live data: vehicle speed) and a phone's GPS. Two different errors mean the gauge and the engine computer take speed from different places.").weak());
            egui::Grid::new("speedcheck")
                .num_columns(2)
                .spacing(vec2(12.0, 6.0))
                .show(ui, |ui| {
                    for (label, v) in [
                        ("GPS", &mut self.s_gps),
                        ("Gauge", &mut self.s_gauge),
                        ("Engine computer (OBD)", &mut self.s_obd),
                    ] {
                        ui.label(label);
                        ui.add(egui::TextEdit::singleline(v).desired_width(100.0));
                        ui.end_row();
                    }
                });
            if let Some(gps) = self.s_gps.trim().parse::<f64>().ok().filter(|g| *g > 0.0) {
                for (what, v) in [("Gauge", &self.s_gauge), ("Engine computer", &self.s_obd)] {
                    if let Ok(x) = v.trim().parse::<f64>() {
                        let e = (x - gps) / gps * 100.0;
                        ui.label(format!(
                            "{what}: reads {:.1} % {} (shows {x:.0} at a real {gps:.0})",
                            e.abs(),
                            if e < 0.0 { "low" } else { "high" }
                        ));
                    }
                }
            }
        });
    }

    /// A GPS receiver: listen for a while, show the fix, each satellite's signal and what that says about the receiver
    /// and its antenna, and hand its speed to the speedometer check. Positions are not shown.
    fn gps_card(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        let mut listen = std::mem::take(&mut self.gps_now);
        let mut changed = false;
        card(ui, pal, "GPS", |ui| {
            ui.label(RichText::new(format!("A GPS receiver (USB /dev/ttyACM0, Bluetooth bt:MAC, a phone sharing its GPS at tcp:HOST:PORT, phone for a phone on the USB tether, on port {} unless phone:PORT, listen for a phone on the tether that connects or sends to this laptop over TCP or UDP, or sim): its fix, every satellite's signal, and what that says about the receiver and its antenna. Its speed goes into the speedometer check below. The source is kept; with \"with GPS positions\" ticked on Live data, every recording follows it (icarus record too). Positions stay on this computer and are not shown here.", icarus_obd::gps::PHONE_PORT)).weak());
            ui.horizontal(|ui| {
                changed |= ui
                    .add(
                        egui::TextEdit::singleline(&mut self.gps_src)
                            .hint_text("/dev/ttyACM0")
                            .desired_width(220.0),
                    )
                    .changed();
                if ui
                    .button("Phone on the tether")
                    .on_hover_text("A phone tethered over USB, sharing its GPS as NMEA over the network: Icarus finds its address in the routing table")
                    .clicked()
                {
                    self.gps_src = "phone".into();
                    changed = true;
                }
                if ui
                    .button("Phone connects to this laptop (USB tether)")
                    .on_hover_text("For a phone app that only connects out (client mode, TCP) or sends UDP datagrams: Icarus waits for it on this laptop's tether address, port 10110, over TCP and UDP at once, and lets in only the phone itself (the tether's gateway), no one else on its network")
                    .clicked()
                {
                    self.gps_src = "listen".into();
                    changed = true;
                }
                if ui
                    .add_enabled(
                        !self.gps_busy && !self.gps_src.trim().is_empty(),
                        egui::Button::new("Listen 10 s"),
                    )
                    .clicked()
                {
                    listen = true;
                }
                if self.gps_busy {
                    ui.spinner();
                }
            });
            self.gps_listen_help(ui, pal);
            if let Some(st) = &self.gps_status {
                ui.label(RichText::new(format!("Source: {st}")).small());
            }
            let Some((fx, secs)) = &self.gps_fix else {
                return;
            };
            ui.add_space(4.0);
            ui.label(RichText::new(fx.summary()).strong());
            let us = icarus_core::moddata::units::us_customary();
            let speed = fx
                .speed_kmh
                .filter(|_| fx.valid)
                .map(|k| if us { k / 1.609_344 } else { k });
            if let Some(v) = speed {
                ui.horizontal(|ui| {
                    ui.label(format!("Speed {v:.1} {}", if us { "mph" } else { "km/h" }));
                    if ui.small_button("Use in the speedometer check").clicked() {
                        self.s_gps = format!("{v:.1}");
                    }
                });
            }
            let (heard, _) = fx.heard();
            ui.label(format!(
                "Satellites in view: {} ({heard} with a signal)",
                fx.sats.len()
            ));
            let mut sats: Vec<_> = fx.sats.values().collect();
            sats.sort_by(|a, b| b.snr.cmp(&a.snr).then(a.prn.cmp(&b.prn)));
            egui::Grid::new("gps-sats")
                .num_columns(3)
                .spacing(vec2(10.0, 2.0))
                .show(ui, |ui| {
                    for s in sats {
                        ui.label(RichText::new(format!("{} {}", s.system, s.prn)).small());
                        let snr = s.snr.unwrap_or(0);
                        let col = match snr {
                            0 => pal.dim,
                            1..=24 => pal.amber,
                            _ => pal.accent,
                        };
                        ui.add(
                            egui::ProgressBar::new(snr as f32 / 50.0)
                                .desired_width(160.0)
                                .fill(col),
                        );
                        ui.label(
                            RichText::new(s.snr.map_or("none".into(), |n| format!("{n} dB-Hz")))
                                .small(),
                        );
                        ui.end_row();
                    }
                });
            for d in fx.diagnose(*secs) {
                ui.label(d);
            }
        });
        if changed {
            self.gps_run = false;
            self.gps_status = None;
            self.save_gps();
        }
        if listen {
            self.gps_busy = true;
            let src = self.gps_src.trim().to_string();
            let (tx, c) = (self.bg_tx.clone(), ui.ctx().clone());
            std::thread::spawn(move || {
                let secs = 10.0;
                let (r, status) = match icarus_obd::gps::Source::open(&src) {
                    Ok(mut s) => {
                        let r = icarus_obd::gps::listen(&mut s, secs);
                        let fixed = r
                            .as_ref()
                            .is_ok_and(|f| f.valid || f.quality.is_some_and(|q| q > 0));
                        let status = s.status().map(|st| {
                            format!("{st}, {}", if fixed { "with a fix" } else { "no fix" })
                        });
                        (r, status)
                    }
                    Err(e) => (Err(e), None),
                };
                let _ = tx.send(Bg::Gps(Box::new(r), secs, status));
                c.request_repaint();
            });
        }
    }

    /// ICA-242: with the source `listen[:PORT]`, this laptop's address on the USB tether (looked up every 2 s), and how
    /// to set the phone's app to reach it; nothing for any other source.
    fn gps_listen_help(&mut self, ui: &mut egui::Ui, pal: &theme::Palette) {
        let Some(Ok(port)) = icarus_obd::gps::listen_port(&self.gps_src) else {
            self.gps_here = None;
            return;
        };
        let stale = self
            .gps_here
            .as_ref()
            .is_none_or(|(at, _)| at.elapsed() >= std::time::Duration::from_secs(2));
        if stale {
            self.gps_here = Some((std::time::Instant::now(), icarus_obd::gps::tether_here()));
        }
        let Some((_, here)) = &self.gps_here else {
            return;
        };
        match here {
            Ok(h) => {
                ui.label(
                    RichText::new(format!(
                        "This laptop on the USB tether: {} ({}, network {}).",
                        h.addr,
                        h.iface,
                        h.subnet()
                    ))
                    .strong(),
                );
                ui.label(format!(
                    "Only the phone itself ({}) is let in; anyone else on its network (its hotspot's clients) is refused.",
                    h.phone
                ));
                ui.label(format!(
                    "In the phone's GPS app: client mode (TCP) or UDP output, either one, to the laptop's tether address {}, port {port}.",
                    h.addr
                ));
            }
            Err(why) => {
                ui.label(RichText::new(format!("No USB tether yet: {why}.")).color(pal.amber));
                ui.label(
                    "Only the iPhone's USB tether is listened on, and only the phone itself is let in.",
                );
                ui.label(format!(
                    "In the phone's GPS app: client mode (TCP) or UDP output, either one, to the laptop's tether address (shown here once tethered), port {port}."
                ));
            }
        }
        ui.label(
            RichText::new(
                "The firewall must let the phone in on this port from the tether's network, over TCP and over UDP (a rule for each): those rules are my own step (Icarus never changes the firewall).",
            )
            .weak()
            .small(),
        );
    }
}

/// A signal's line on the Bus page, stretched to its own lowest and highest: what range it has is not known.
fn graph(ui: &mut egui::Ui, pal: &theme::Palette, h: &VecDeque<(f64, f64)>) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 60.0), Sense::hover());
    ui.painter()
        .rect_filled(rect, CornerRadius::same(4), pal.field);
    if h.len() < 2 {
        return;
    }
    let (t0, t1) = (h.front().unwrap().0, h.back().unwrap().0);
    let (lo, hi) = h
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), x| {
            (a.min(x.1), b.max(x.1))
        });
    let span = if hi > lo { hi - lo } else { 1.0 };
    let pts: Vec<egui::Pos2> = h
        .iter()
        .map(|(t, v)| {
            let x = rect.left() + ((t - t0) / (t1 - t0).max(1e-9)) as f32 * rect.width();
            let y = rect.bottom() - 4.0 - ((v - lo) / span) as f32 * (rect.height() - 8.0);
            egui::pos2(x, y)
        })
        .collect();
    ui.painter()
        .add(egui::Shape::line(pts, Stroke::new(1.5, pal.accent)));
}

/// One trouble code: the code, what it means, where to start, and buttons to look it up and to find the parts usually
/// involved (the links clicked are collected in `links` and opened by the page).
#[allow(clippy::too_many_arguments)]
fn code_row(
    ui: &mut egui::Ui,
    pal: &theme::Palette,
    code: &str,
    extra: &str,
    col: Color32,
    profile: Option<&Profile>,
    vehicle: Option<&Described>,
    vin: Option<&str>,
    links: &mut Vec<String>,
) {
    // a maker's code by its meaning for this vehicle (ICA-177)
    let fit = icarus_obd::vehicles::VehicleFit::with(vin, vehicle);
    let info = dtc::explain_for(code, profile, &fit).ok();
    let text = info.as_ref().and_then(|i| i.text.clone());
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(code).strong().color(col));
        ui.label(text.clone().unwrap_or_else(|| match &info {
            Some(i) if !i.standard => "the maker's own code".into(),
            _ => "(no description yet)".into(),
        }));
        if !extra.is_empty() {
            ui.label(RichText::new(format!("({extra})")).weak());
        }
        if ui
            .add(egui::Button::new(RichText::new("Look up").small().color(pal.accent)).small())
            .on_hover_text("Search the web for this code on this vehicle")
            .clicked()
        {
            links.push(lookup::code_search(code, text.as_deref(), vehicle));
        }
    });
    if let Some(i) = &info {
        ui.label(RichText::new(dtc::anatomy(i)).small().color(pal.dim));
        if let Some(r) = &i.reference {
            ui.label(RichText::new(format!("Source: {r}")).small().color(pal.dim));
        }
    }
    if let Some(h) = info.as_ref().and_then(|i| i.hint) {
        ui.label(RichText::new(format!("Where to start: {h}")).small());
    }
    if let Some(i) = info.as_ref().filter(|i| i.detail.is_some()) {
        egui::CollapsingHeader::new(RichText::new("In depth").small())
            .id_salt(("code-depth", code, extra))
            .show(ui, |ui| {
                for (label, t) in dtc::depth(i) {
                    ui.label(RichText::new(format!("{label}: {t}")).small());
                }
            });
    }
    let parts = dtc::parts(code);
    if !parts.is_empty() {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Parts:").small().weak());
            for p in parts {
                if ui
                    .add(egui::Button::new(RichText::new(*p).small().color(pal.accent)).small())
                    .on_hover_text("Search for this part for this vehicle")
                    .clicked()
                {
                    links.push(lookup::part_search(p, vehicle));
                }
            }
        });
    }
    ui.add_space(6.0);
}

/// A small status dot (the fonts have no filled circle).
fn dot(ui: &mut egui::Ui, col: Color32, filled: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
    if filled {
        ui.painter().circle_filled(rect.center(), 4.5, col);
    } else {
        ui.painter()
            .circle_stroke(rect.center(), 4.0, Stroke::new(1.5, col));
    }
}

/// Which VIN the scanned modules keep (ICA-178, `vincheck`): each module's 09 02 answer as the connection read it and each
/// module's stored VIN as the scan read it.
fn modules_vin_check(info: Option<&Info>, modules: &[ModuleView]) -> icarus_obd::vincheck::Check {
    let rows: Vec<_> = modules
        .iter()
        .map(|m| (m.addr.rx(), m.addr.ext, m.identity.as_slice()))
        .collect();
    icarus_obd::vincheck::of_scan(
        info.map(|i| i.vins.as_slice()).unwrap_or_default(),
        &rows,
        info.and_then(|i| i.profile.as_ref()),
    )
}

/// "Added to FILE: ..." for a learned entry added to my vehicles file, with why its source was not kept beside it where it
/// was not (ICA-177: the entry is in all the same).
fn added_status(a: &icarus_obd::vehicles::Added, then: &str) -> String {
    match &a.warning {
        Some(w) => format!("Added to {}{then}; {w}.", a.path.display()),
        None => format!("Added to {}{then}.", a.path.display()),
    }
}

/// " · from SOURCE" after an entry's checked state on the Tests and Module settings pages (ICA-177); nothing for an entry
/// that names no source.
fn from_source(source: &str) -> String {
    if source.trim().is_empty() {
        String::new()
    } else {
        format!(" · from {}", source.trim())
    }
}

/// Where a module's address came from and whether it was checked on a vehicle, as the Modules page says it (ICA-177).
fn module_provenance(checked: bool, source: &str) -> String {
    let checked = if checked {
        "checked on a vehicle"
    } else {
        "not yet checked on a vehicle"
    };
    match source.trim() {
        "" => format!("address {checked}"),
        s => format!("address from {s}, {checked}"),
    }
}

/// The Module data card's modules with several files in the set none of which was picked (ICA-184): why, and a button
/// for each file. The command for the file clicked, if one was.
fn variant_choices(
    ui: &mut egui::Ui,
    pal: &theme::Palette,
    asks: &[icarus_obd::moddata::VariantAsk],
) -> Option<Cmd> {
    let mut chose = None;
    for a in asks {
        ui.colored_label(
            pal.amber,
            format!(
                "{} {}: several files for this module and {}. None is read until you choose one (kept for this \
                 vehicle):",
                a.label, a.name, a.why
            ),
        );
        for (file, prints) in &a.files {
            ui.horizontal(|ui| {
                if ui.button(format!("Use {file}")).clicked() {
                    chose = Some(Cmd::ChooseVariant {
                        at: a.place,
                        file: file.clone(),
                    });
                }
                if !prints.is_empty() {
                    ui.label(RichText::new(prints).small().weak());
                }
            });
        }
    }
    chose
}

fn row(ui: &mut egui::Ui, k: &str, v: &str) {
    ui.label(RichText::new(k).weak());
    ui.label(v);
    ui.end_row();
}

/// The Garage page's fields for the vehicle shown, as typed (saved with Save, or Enter in its name).
#[derive(Clone, Debug, Default, PartialEq)]
struct GarageEdit {
    vin: String,
    nickname: String,
    year: String,
    make: String,
    model: String,
    sub_model: String,
    engine_size: String,
    engine: String,
    drivetrain: String,
    transmission: String,
    miles: String,
}

impl GarageEdit {
    fn of(vin: &str, described: Option<&Described>, d: &garage::Details) -> GarageEdit {
        let dd = described.cloned().unwrap_or_default();
        GarageEdit {
            vin: vin.to_string(),
            nickname: d.nickname.clone(),
            year: dd.year.map(|y| y.to_string()).unwrap_or_default(),
            make: dd.make.clone(),
            model: dd.model.clone(),
            sub_model: d.sub_model.clone(),
            engine_size: dd.engine_size(),
            engine: dd.engine(),
            drivetrain: d.drivetrain.clone(),
            transmission: d.transmission.clone(),
            miles: d.miles.map(|m| m.to_string()).unwrap_or_default(),
        }
    }

    /// The description (garage.toml) and the details (details.toml) these fields make, or what is wrong with them.
    fn parts(&self) -> Result<(String, garage::Details), String> {
        let year = match self.year.trim() {
            "" => None,
            y => Some(
                y.parse::<u16>()
                    .ok()
                    .filter(|y| (1950..=2100).contains(y))
                    .ok_or(format!("{y}: a year, like 2017"))?,
            ),
        };
        let miles = match self.miles.trim().replace([',', ' '], "") {
            m if m.is_empty() => None,
            m => Some(
                m.parse::<u32>()
                    .map_err(|_| format!("{}: the miles, a whole number", self.miles.trim()))?,
            ),
        };
        let name = Described::from_parts(
            year,
            &self.make,
            &self.model,
            &self.engine_size,
            &self.engine,
        )
        .name();
        let details = garage::Details {
            nickname: self.nickname.clone(),
            sub_model: self.sub_model.clone(),
            drivetrain: self.drivetrain.clone(),
            transmission: self.transmission.clone(),
            miles,
        };
        Ok((name, details))
    }
}

/// An on/off switch, drawn as Settings draws its switches (the accent colour when on).
fn switch(ui: &mut egui::Ui, pal: &theme::Palette, on: &mut bool) -> egui::Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(44.0, 24.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool(resp.id, *on);
    let track = if *on { pal.accent } else { pal.hover };
    ui.painter()
        .rect_filled(rect, CornerRadius::same(12), track);
    let x = egui::lerp(rect.left() + 12.0..=rect.right() - 12.0, t);
    ui.painter().circle_filled(
        egui::pos2(x, rect.center().y),
        9.0,
        if *on { pal.on_accent() } else { Color32::WHITE },
    );
    resp
}

/// How large a live value's card is: Live data's, or the trail gauges' to be read while driving.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CardSize {
    /// Tuning's, two beside each other in its narrow column.
    Narrow,
    Small,
    Large,
}

fn card(ui: &mut egui::Ui, pal: &theme::Palette, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::new()
        .fill(pal.field)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // fields and buttons on a card get the page colour, so they stand out from the card
            ui.visuals_mut().widgets.inactive.bg_fill = pal.bg;
            ui.visuals_mut().widgets.inactive.weak_bg_fill = pal.bg;
            ui.label(RichText::new(title).strong());
            ui.add_space(4.0);
            body(ui);
        });
    ui.add_space(8.0);
}

/// One of the other values in an answer, in the units chosen: "Boost pressure A target: 14.5 psi".
fn other_line(v: &icarus_obd::j1979_parts::Value) -> String {
    format!("{}: {}", v.name, logs::value_text(v.unit, v.value, 2))
}

/// The readings a second over the last `PACE_S` of the live values, every value's together (ICA-118). None until they
/// have come for a second.
fn readings_a_second(history: &HashMap<u8, VecDeque<(f64, f64)>>) -> Option<f64> {
    const PACE_S: f64 = 5.0;
    let at = || history.values().flatten().map(|r| r.0);
    let last = at().fold(f64::MIN, f64::max);
    let within = || at().filter(|t| *t > last - PACE_S);
    let first = within().fold(f64::MAX, f64::min);
    // the first round of values marks the beginning: what came after it is counted
    let n = within().filter(|t| *t > first).count();
    (last - first >= 1.0).then_some(n as f64 / (last - first))
}

#[cfg(test)]
mod pace_tests {
    use super::*;

    #[test]
    fn live_readings_are_counted_over_the_last_five_seconds() {
        let mut h: HashMap<u8, VecDeque<(f64, f64)>> = HashMap::new();
        assert_eq!(readings_a_second(&h), None);
        // two values, four times a second for ten seconds; an older, slower stretch before it does not count
        for i in 0..40 {
            let t = 100.0 + f64::from(i) * 0.25;
            h.entry(0x0C).or_default().push_back((t, 800.0));
            h.entry(0x0D).or_default().push_back((t, 0.0));
        }
        h.entry(0x05).or_default().push_back((3.0, 80.0));
        let r = readings_a_second(&h).unwrap();
        assert!((r - 8.0).abs() < 1e-9, "{r}");
        h.values_mut().for_each(|v| v.truncate(2));
        assert_eq!(readings_a_second(&h), None, "not for a second yet");
    }
}

/// A CAN ID as written: three digits for 11-bit, eight for 29-bit.
fn id_text(id: u32) -> String {
    if id > 0x7FF {
        format!("{id:08X}")
    } else {
        format!("{id:03X}")
    }
}

/// A module's title on the Modules page (ICA-76): its name, and in Advanced its request and answer IDs.
fn module_title(a: &icarus_obd::vehicles::ModuleAddr, advanced: bool) -> String {
    if advanced {
        format!("{}/{}  {}", id_text(a.tx), id_text(a.rx()), a.name)
    } else {
        a.name.clone()
    }
}

/// The line under a trouble code (ICA-76): its state in words, and in Advanced the failure-type byte and the protocol.
fn code_extra(states: &[&str], failure_type: Option<u8>, lang: &str, advanced: bool) -> String {
    let words = states.join(", ");
    if !advanced {
        return words;
    }
    let ftb = failure_type
        .map(|f| format!(" -{f:02X}"))
        .unwrap_or_default();
    format!("{words}{ftb}, {lang}")
}

/// The Modules page's line for a module with no code to show (ICA-207): "No trouble codes (93 it can set, none failed)
/// (UDS)" for one that lists every code it can set with none failed, "No trouble codes (UDS)" for one that lists none.
/// The snapshot records a module keeps for one of its codes, as the Modules page shows them beside it (ICA-176): each
/// record's values decoded where the vehicle's module-data set knows the identifiers, the rest raw with why. None read:
/// no lines.
fn snapshot_lines(
    kept: &icarus_obd::snapshot::ModuleSnapshots,
    code: &str,
    failure_type: Option<u8>,
) -> Vec<String> {
    kept.of(code, failure_type)
        .map(|s| s.lines())
        .unwrap_or_default()
}

/// The Vehicle page's "Codes recently cleared?" card (ICA-174): the verdict's line and what goes with it.
fn cleared_text(c: &icarus_obd::cleared::Cleared) -> (String, Vec<String>) {
    (
        format!("{}.", icarus_obd::report::capital(&c.headline())),
        c.notes()
            .iter()
            .map(|n| format!("{}.", icarus_obd::report::capital(n)))
            .collect(),
    )
}

/// Scan my vehicle's misfire summary (ICA-175): its headline and the lines under it.
fn misfire_text(m: &icarus_obd::misfire::Summary) -> (String, Vec<String>) {
    (
        format!("Misfire check: {}.", m.headline()),
        m.details()
            .iter()
            .map(|d| format!("{}.", icarus_obd::report::capital(d)))
            .collect(),
    )
}

fn clean_codes_label(read: &icarus_obd::uds::ModuleCodes, lang: &str) -> Option<String> {
    let clean = read.none_failed()?;
    let mut c = clean.chars();
    let first = c.next().map(|f| f.to_uppercase().collect::<String>());
    Some(format!(
        "{}{} ({lang})",
        first.unwrap_or_default(),
        c.as_str()
    ))
}

/// A live value's name (ICA-76): in Advanced with its PID number first.
fn pid_label(pid: u8, name: &str, advanced: bool) -> String {
    if advanced {
        format!("{pid:02X}  {name}")
    } else {
        name.to_string()
    }
}

/// One line of the guided scan: how urgent, the code, what it means, why that urgency, what to check first, the modules.
type GuidedRow = (
    dtc::Urgency,
    String,
    String,
    &'static str,
    Option<String>,
    String,
);

/// The guided scan's lines from (code, module) pairs: each code once with every module that has it, in plain words, most
/// urgent first (then by code).
fn guided_rows(
    found: &[(String, String)],
    profile: Option<&Profile>,
    fit: &icarus_obd::vehicles::VehicleFit,
) -> Vec<GuidedRow> {
    let mut codes: Vec<(String, Vec<String>)> = Vec::new();
    for (c, m) in found {
        match codes.iter_mut().find(|(x, _)| x == c) {
            Some((_, ms)) if !ms.contains(m) => ms.push(m.clone()),
            Some(_) => {}
            None => codes.push((c.clone(), vec![m.clone()])),
        }
    }
    let mut rows: Vec<GuidedRow> = codes
        .iter()
        .map(|(c, ms)| {
            let info = dtc::explain_for(c, profile, fit);
            let (u, why) = info
                .as_ref()
                .map(dtc::urgency)
                .unwrap_or((dtc::Urgency::Soon, "Check it soon."));
            let text = info
                .as_ref()
                .ok()
                .and_then(|i| i.text.clone())
                .unwrap_or_else(|| {
                    "a maker's own code (its meaning is in the maker's service information)".into()
                });
            let first = info.as_ref().ok().and_then(dtc::first_check);
            (u, c.clone(), text, why, first, ms.join(", "))
        })
        .collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    rows
}

/// Basic's guided scan (ICA-75).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Guided {
    Off,
    Connecting,
    Scanning,
    Done,
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        theme::apply_accessibility(ui.ctx());
        let ctx = ui.ctx().clone();
        chrome::resize_edges(&ctx);
        let accent = theme::system_accent();
        let dark = match self.levels.theme {
            levels::Theme::System => theme::system_dark(),
            levels::Theme::Dark => true,
            levels::Theme::Light => false,
        };
        logs::set_units(self.levels.units);
        theme::apply(&ctx, dark, accent);
        let pal = theme::palette_for(dark, accent);
        self.events();
        self.sights();
        self.take_handed(&ctx);
        self.keep_trying(&ctx);
        if let Some(at) = self.learn_stop_at {
            if std::time::Instant::now() >= at {
                self.learn_stop_at = None;
                let _ = self.tx.send(Cmd::BusStop);
            } else {
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
            }
        }
        self.background();

        egui::Panel::left("pages")
            .default_size(190.0)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(pal.sidebar)
                    .inner_margin(Margin::symmetric(10, 12)),
            )
            .show(ui, |ui| {
                // the window's buttons, where the desktop has them on the left
                chrome::sidebar_start(ui, &pal);
                ui.label(RichText::new("Icarus").size(20.0).strong());
                ui.label(RichText::new("vehicle electronics").small().weak());
                ui.add_space(14.0);
                // the list keeps clear of what stands at the bottom (its height as last drawn): its rows close up in a low
                // window, and it scrolls when they still do not fit
                let foot_id = egui::Id::unique("pages-foot");
                let foot = ui.data(|d| d.get_temp::<f32>(foot_id)).unwrap_or(90.0);
                let shown = PAGES
                    .iter()
                    .filter(|p| self.levels.allows(need(p.0)))
                    .count();
                let room = ui.available_height() - foot;
                let row = page_row(room, shown, ui.spacing().item_spacing.y);
                egui::ScrollArea::vertical()
                    .max_height(room.max(row))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        for (p, name) in PAGES {
                            if !self.levels.allows(need(p)) {
                                continue;
                            }
                            let sel = self.page == p;
                            let (rect, resp) = ui.allocate_exact_size(
                                vec2(ui.available_width(), row),
                                Sense::click(),
                            );
                            if sel {
                                ui.painter()
                                    .rect_filled(rect, CornerRadius::same(8), pal.select);
                            } else if resp.hovered() {
                                ui.painter()
                                    .rect_filled(rect, CornerRadius::same(8), pal.hover);
                            }
                            ui.painter().text(
                                rect.left_center() + vec2(12.0, 0.0),
                                egui::Align2::LEFT_CENTER,
                                name,
                                egui::FontId::proportional(14.0),
                                pal.text,
                            );
                            if resp.clicked() {
                                self.page = p;
                            }
                        }
                    });
                let foot = ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    // the window's own settings: the levels (and later the units, the look and the devices)
                    let gear = ui
                        .selectable_label(
                            self.page == Page::App,
                            RichText::new("\u{2699} Settings").size(14.0),
                        )
                        .on_hover_text("Icarus's own settings: Basic, Advanced and Tuning");
                    if gear.clicked() {
                        self.page = Page::App;
                    }
                    ui.add_space(6.0);
                    // ICA-233: the adapters seen, to pick from
                    self.adapter_list(ui);
                    ui.add_space(4.0);
                    let (text, col) = match self.link {
                        Link::On => ("connected", pal.green),
                        Link::Busy => ("connecting", pal.amber),
                        Link::Off => ("not connected", pal.dim),
                    };
                    ui.horizontal(|ui| {
                        dot(ui, col, true);
                        ui.label(RichText::new(text).color(col).small());
                    });
                    ui.min_rect().height() + ui.spacing().item_spacing.y
                });
                ui.data_mut(|d| d.insert_temp(foot_id, foot.inner));
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(pal.bg).inner_margin(Margin {
                left: 24,
                right: 12,
                top: 6,
                bottom: 12,
            }))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let title = PAGES.iter().find(|p| p.0 == self.page).map_or("", |p| p.1);
                    ui.label(RichText::new(title).size(18.0).strong());
                    chrome::strip_end(ui, &pal);
                });
                ui.label(RichText::new(&self.status).weak());
                if let Some(words) = &self.low_battery {
                    ui.colored_label(pal.amber, words);
                }
                for n in &self.dropped {
                    ui.colored_label(pal.amber, n);
                }
                if let Some(e) = &self.error {
                    ui.colored_label(pal.red, e);
                }
                ui.add_space(6.0);
                self.follow_map();
                match self.page {
                    Page::Maps => {
                        self.feed_maps();
                        self.maps.page(ui, &pal);
                        if self.maps.expert != self.levels.expert {
                            self.levels.expert = self.maps.expert;
                            self.save_levels();
                        }
                    }
                    Page::Tuning => {
                        self.feed_maps();
                        self.page_tuning(ui, &pal);
                    }
                    page => {
                        egui::ScrollArea::vertical()
                            .auto_shrink([false, false])
                            .show(ui, |ui| match page {
                                Page::Vehicle => self.page_vehicle(ui, &pal),
                                Page::Modules => self.page_modules(ui, &pal),
                                Page::Tests => self.page_tests(ui, &pal),
                                Page::Settings => self.page_settings(ui, &pal),
                                Page::Learn => self.page_learn(ui, &pal),
                                Page::Bus => self.page_bus(ui, &pal),
                                Page::Garage => self.page_garage(ui, &pal),
                                Page::Tools => self.page_tools(ui, &pal),
                                Page::Tasks => self.page_tasks(ui, &pal),
                                Page::Logs => self.logs.page(ui, &pal),
                                Page::App => self.page_app(ui, &pal),
                                Page::Gauges => self.page_gauges(ui, &pal),
                                _ => self.page_live(ui, &pal),
                            });
                    }
                }
            });
        if self.welcome {
            let mut done = false;
            egui::Modal::new(egui::Id::unique("welcome")).show(&ctx, |ui| {
                ui.set_max_width(480.0);
                ui.label(RichText::new("Welcome to Icarus").size(19.0).strong());
                ui.add_space(6.0);
                ui.label("Icarus reads what your vehicle's computers know: trouble codes, live values, and how each module is doing. Three steps:");
                ui.add_space(6.0);
                for (n, step) in [
                    "Plug the adapter into the OBD port, under the dashboard on the driver's side.",
                    "Switch the ignition on (the engine can stay off).",
                    "Press Scan my vehicle on the Vehicle page: every code comes back in plain words, the most urgent first, with what to check.",
                ]
                .iter()
                .enumerate()
                {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(format!("{}.", n + 1)).strong());
                        ui.label(*step);
                    });
                }
                ui.add_space(6.0);
                ui.label(RichText::new("Nothing is changed in the vehicle by reading. The gear (Settings) has more: units, the theme, and Advanced for more detail and control.").weak());
                ui.add_space(10.0);
                if ui.button(RichText::new("Start").strong()).clicked() {
                    done = true;
                }
            });
            if done {
                self.welcome = false;
                self.page = Page::Vehicle;
                self.levels.welcomed = true;
                self.save_levels();
            }
        }
        if self.tuning_ask {
            let mut answer = None;
            egui::Modal::new(egui::Id::unique("confirm-tuning")).show(&ctx, |ui| {
                ui.set_max_width(460.0);
                ui.label(RichText::new("Turn on tuning?").size(17.0).strong());
                ui.add_space(6.0);
                ui.label("Tuning changes the software in a vehicle's computers. A wrong change can stop a vehicle from starting. Icarus keeps the original first and checks the conditions before it writes anything, but the decision to write is yours.");
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("Turn on tuning").clicked() {
                        answer = Some(true);
                    }
                    if ui.button("Cancel").clicked() {
                        answer = Some(false);
                    }
                });
            });
            if let Some(yes) = answer {
                self.tuning_ask = false;
                if yes {
                    self.levels.tuning = true;
                    self.save_levels();
                }
            }
        }
        if let Some(confirm::Asked { what: def, on }) = self.confirms.service.clone() {
            let mut go = false;
            let mut cancel = false;
            let resp = egui::Modal::new(egui::Id::unique("confirm-service")).show(&ctx, |ui| {
                ui.set_max_width(460.0);
                ui.label(
                    RichText::new(format!("Run {}?", def.name))
                        .size(17.0)
                        .strong(),
                );
                ui.add_space(6.0);
                ui.label(format!(
                    "Routine {:04X} in module {}{}.",
                    def.routine,
                    def.at(),
                    if def.checked {
                        ""
                    } else {
                        ", not yet checked on a vehicle"
                    }
                ));
                if !def.warning.is_empty() {
                    ui.label(&def.warning);
                }
                // ICA-111: a battery that passes but is low for a write, said before the yes
                if let Some(advice) = self.battery_advice() {
                    ui.colored_label(pal.amber, format!("Battery: {advice}."));
                }
                ui.label(RichText::new(format!("Make: {}.", self.make_words())).weak());
                if !def.conditions.is_empty() {
                    ui.label(
                        RichText::new(format!(
                            "Needs: {}.",
                            def.conditions
                                .iter()
                                .map(|c| c.describe())
                                .collect::<Vec<_>>()
                                .join(", ")
                        ))
                        .weak(),
                    );
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("Run").color(pal.on(pal.red_fill)))
                                .fill(pal.red_fill),
                        )
                        .clicked()
                    {
                        go = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            });
            if go {
                self.live_on = false;
                let _ = self.tx.send(Cmd::Service { def, on });
                self.confirms.service = None;
            } else if cancel || resp.should_close() {
                self.confirms.service = None;
            }
        }
        if let Some(confirm::Asked {
            what: (target, label),
            on,
        }) = self.confirms.clear.clone()
        {
            let mut go = false;
            let mut cancel = false;
            let resp = egui::Modal::new(egui::Id::unique("confirm-clear")).show(&ctx, |ui| {
                ui.set_max_width(460.0);
                ui.label(
                    RichText::new(format!("Clear the codes of {label}?"))
                        .size(17.0)
                        .strong(),
                );
                ui.add_space(6.0);
                ui.label(icarus_obd::clear::WARNING);
                ui.label(RichText::new("The engine must be off, ignition on.").weak());
                ui.label(RichText::new(format!("Make: {}.", self.make_words())).weak());
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Save a report and clear")
                                    .color(pal.on(pal.red_fill)),
                            )
                            .fill(pal.red_fill),
                        )
                        .clicked()
                    {
                        go = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            });
            if go {
                self.clear_yes(target, on);
            } else if cancel || resp.should_close() {
                self.confirms.clear = None;
            }
        }
        if let Some(confirm::Asked {
            what: (def, value),
            on,
        }) = self.confirms.setting.clone()
        {
            let mut go = false;
            let mut cancel = false;
            let now = self
                .setting_views
                .iter()
                .find(|v| v.name == def.name)
                .map(|v| v.now.clone())
                .unwrap_or_else(|| "not read".into());
            let to = match &value {
                // a number typed for a numeric setting, as it will be written ("45mph": "44.74 mph (72 km/h)")
                Some(v) if def.number.is_some() => match def.parse_value(v) {
                    Ok(b) => def.show(&b),
                    Err(why) => format!("{v} ({why})"),
                },
                Some(v) => v.clone(),
                None => self
                    .setting_views
                    .iter()
                    .find(|v| v.name == def.name)
                    .and_then(|v| v.undo_to.clone())
                    .unwrap_or_default(),
            };
            let resp = egui::Modal::new(egui::Id::unique("confirm-setting")).show(&ctx, |ui| {
                ui.set_max_width(480.0);
                ui.label(
                    RichText::new(format!("{}: {now} -> {to}?", def.name))
                        .size(17.0)
                        .strong(),
                );
                ui.add_space(6.0);
                ui.label(format!(
                    "This writes module {}'s memory. The value there now is read and kept in the vehicle's Logs folder first; the new one is read back afterwards, and if the module did not take it the old one is written back.",
                    def.at()
                ));
                let conds: Vec<&str> = def.conditions.iter().map(|c| c.describe()).collect();
                if !conds.is_empty() {
                    ui.label(format!("Needs: {}. Battery at 12 V or more (a charger on it helps).", conds.join(", ")));
                }
                // ICA-111: a battery that passes but is low for a write, said before the yes
                if let Some(advice) = self.battery_advice() {
                    ui.colored_label(pal.amber, format!("Battery: {advice}."));
                }
                ui.label(RichText::new(format!("Make: {}.", self.make_words())).weak());
                if !def.checked {
                    ui.colored_label(
                        pal.amber,
                        format!("Not yet checked on a vehicle. {}", def.note),
                    );
                }
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("Change it").color(pal.on_accent()))
                                .fill(pal.accent),
                        )
                        .clicked()
                    {
                        go = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            });
            if go {
                self.live_on = false;
                // a name, or a numeric setting's number (ICA-186), refused outside its range before anything is sent
                match value.as_ref().map(|v| def.parse_value(v)).transpose() {
                    Err(why) => self.error = Some(format!("{} was not changed: {why}", def.name)),
                    Ok(bytes) => {
                        let _ = self.tx.send(Cmd::SettingChange {
                            def,
                            value: bytes,
                            on,
                        });
                        self.status = "Changing the setting...".into();
                    }
                }
                self.confirms.setting = None;
            } else if cancel || resp.should_close() {
                self.confirms.setting = None;
            }
        }
        chrome::outline(&ctx, &pal);
    }
}

/// The status line and the error a setting's change (or undo) leaves: what was done, or "not changed" with why. A
/// change made and read back whose module did not go back to its default session (`settings::done_but`) is said as
/// changed, with its warning, never as "not changed" (ICA-186 review).
fn setting_done(r: Result<String, String>) -> (String, Option<String>) {
    match r {
        Ok(m) => (m, None),
        Err(m) if icarus_obd::settings::done_but(&m) => (
            "The setting was changed, but its module did not go back to its default session."
                .into(),
            Some(m),
        ),
        Err(m) => ("The setting was not changed.".into(), Some(m)),
    }
}

/// A learned routine on the Learning page, in a line: "module 7E0 (answers 7E8), routine 0203, parameters 01".
fn service_detail(s: &icarus_obd::service::ServiceDef) -> String {
    let params = if s.params.is_empty() {
        "no parameters".to_string()
    } else {
        format!(
            "parameters {}",
            s.params
                .iter()
                .map(|b| format!("{b:02X}"))
                .collect::<Vec<_>>()
                .join(" ")
        )
    };
    format!(
        "module {} (answers {:03X}), routine {:04X}, {params}",
        s.at(),
        s.rx(),
        s.routine
    )
}

/// A learned setting being named on the Learning page: its values' names as learned and as typed, and whether it is in
/// the vehicle's file now.
struct LearnSetting {
    def: icarus_obd::settings::SettingDef,
    names: Vec<(String, String)>,
    added: bool,
}

impl LearnSetting {
    fn new(d: &icarus_obd::settings::SettingDef) -> LearnSetting {
        LearnSetting {
            def: d.clone(),
            names: d.values.keys().map(|k| (k.clone(), k.clone())).collect(),
            added: false,
        }
    }

    /// The setting with the names as typed, checked: every value named, no two the same.
    fn named(&self) -> Result<icarus_obd::settings::SettingDef, String> {
        let mut d = self.def.clone();
        d.name = d.name.trim().to_string();
        if d.name.is_empty() {
            return Err("give the setting a name".into());
        }
        let mut values = std::collections::BTreeMap::new();
        for (old, new) in &self.names {
            let n = new.trim();
            if n.is_empty() {
                return Err(format!("give the value now called {old:?} a name"));
            }
            if values
                .insert(n.to_string(), self.def.values[old].clone())
                .is_some()
            {
                return Err(format!("two values are named {n:?}"));
            }
        }
        d.values = values;
        Ok(d)
    }
}

/// The height of a row in the list of `n` pages with `gap` between them, in `room` high: as large as fits, within what is
/// easy to press and to read.
fn page_row(room: f32, n: usize, gap: f32) -> f32 {
    (room / n.max(1) as f32 - gap).clamp(26.0, 34.0)
}

/// Opens a file or folder of mine with the program this computer has for it.
fn open_file(path: impl AsRef<std::ffi::OsStr>) {
    let with = if cfg!(windows) {
        "explorer.exe"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(with).arg(path).spawn();
}

fn main() -> eframe::Result {
    icarus_obd::backup::install_guard();
    icarus_obd::ifacelock::set_purpose("the Icarus window");
    let args: Vec<String> = std::env::args().skip(1).collect();
    // the session floor (ICA-192) held from the whole line, then the line read, before anything is handed over
    // a guest session (ICA-172) the same way: from the whole line, before it is read
    take_guest(&args);
    let begun = match begin(
        args,
        icarus_obd::lock::env_asks_read_only(),
        &icarus_obd::lock::hold_session_read_only,
    ) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("icarus-app: {e}\nusage: icarus-app [--read-only] [--guest] [--connect] [--adapter A] [--page vehicle|modules|live|trail|logs|tests|settings|learning|bus|tasks|tuning|maps|garage|tools] [--scan] [--live] [--record] [--learn [--mark TEXT] [--learn-seconds N]] [--maps DEF.xdf|.a2l IMAGE.bin [SECOND.bin|VERSION.version.toml]] [--map NAME [--cell R,C]] [--view cells|2d|3d]");
            std::process::exit(2);
        }
    };
    // one Icarus at a time: an open one takes these arguments and comes to the front
    match single::hand_over(&begun.hand, begun.read_only) {
        single::Handed::NoWindow => {}
        single::Handed::Taken => return Ok(()),
        single::Handed::NotReadOnly => {
            eprintln!(
                "icarus-app: the window already open took this start but did not say it is read-only now (or, for \
                 --guest, a guest session: an Icarus from before either, maybe), so it may still change a vehicle or keep \
                 its files: close it and start again with the same options"
            );
            std::process::exit(1);
        }
    }
    let start = begun.start;
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1180.0, 760.0])
        .with_min_inner_size([760.0, 480.0])
        .with_title("Icarus")
        .with_app_id("icarus")
        .with_decorations(false);
    // the window's own icon (where the desktop takes it from the window rather than from icarus.desktop)
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!(
        "../../../packaging/icons/256x256/icarus.png"
    )) {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    let r = eframe::run_native(
        "Icarus",
        options,
        Box::new(|cc| Ok(Box::new(App::new(&cc.egui_ctx, start)))),
    );
    wind_down(std::time::Duration::from_secs(5));
    r
}

/// The worker of the window that is open, kept so the window's end waits for it (`wind_down`).
type WorkerSlot = Option<(std::sync::mpsc::Sender<Cmd>, std::thread::JoinHandle<()>)>;
static WORKER: std::sync::Mutex<WorkerSlot> = std::sync::Mutex::new(None);

/// The window has closed: the worker is told to end (`Cmd::Quit`: a running test handed back, a recording stopped, its
/// file flushed and synced, the stopped notice given, the computer let sleep again) and waited for, up to `most` (a sweep
/// in progress ends first).
fn wind_down(most: std::time::Duration) {
    let Some((tx, handle)) = WORKER.lock().ok().and_then(|mut w| w.take()) else {
        return;
    };
    let _ = tx.send(Cmd::Quit);
    drop(tx);
    let end = std::time::Instant::now() + most;
    while !handle.is_finished() && std::time::Instant::now() < end {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    if handle.is_finished() {
        let _ = handle.join();
    }
}

/// What the Live data page shows of a recording the worker writes.
pub(crate) struct Recording {
    pub(crate) path: std::path::PathBuf,
    pub(crate) values: usize,
    pub(crate) rows: usize,
    /// What it said of its module values: the watched ones, then its rows a second (ICA-218).
    pub(crate) said: Vec<String>,
}

/// A home of a test's own for the tests that run the worker (it reads the config folder and writes the vehicle's record,
/// code history and folder): HOME and the XDG folders point into a temp folder, one such test at a time, and the folder
/// is removed after and the variables put back. No worker outlives it: every test worker is a `TestWorker`, stopped and
/// joined when it goes (a failed test included), and the drop checks none is left running. And with the `test-home`
/// feature, `icarus_obd::env` takes a home only inside the temporary folder, so whatever is put back, the real home is
/// never written.
#[cfg(test)]
pub(crate) struct TestHome {
    pub(crate) dir: std::path::PathBuf,
    /// Removes the folder when the test ends, a failed one included.
    _folder: icarus_obd::TestDir,
    /// The variables as they were before, put back when it ends (the next test, or a test not using it, sees them).
    before: Vec<(&'static str, Option<std::ffi::OsString>)>,
    _one_at_a_time: std::sync::MutexGuard<'static, ()>,
}

/// The environment a `TestHome` sets, and puts back.
#[cfg(test)]
const TEST_HOME_VARS: [&str; 5] = [
    "HOME",
    "XDG_CONFIG_HOME",
    "XDG_STATE_HOME",
    "XDG_DATA_HOME",
    icarus_obd::lock::SESSION_ENV,
];

#[cfg(test)]
impl TestHome {
    pub(crate) fn new(tag: &str) -> TestHome {
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let guard = icarus_obd::TestDir::new(&format!("app-{tag}"));
        let dir = guard.to_path_buf();
        let before = TEST_HOME_VARS
            .iter()
            .map(|v| (*v, std::env::var_os(v)))
            .collect();
        std::env::set_var("HOME", &dir);
        std::env::set_var("XDG_CONFIG_HOME", dir.join("config"));
        std::env::set_var("XDG_STATE_HOME", dir.join("state"));
        std::env::set_var("XDG_DATA_HOME", dir.join("data"));
        // a session floor asked for in the shell that runs the tests is not this test's
        std::env::remove_var(icarus_obd::lock::SESSION_ENV);
        TestHome {
            dir,
            _folder: guard,
            before,
            _one_at_a_time: one,
        }
    }
}

/// A window test's adapter, as one remembered from before is chosen: a real one, connected to by itself (ICA-233).
#[cfg(test)]
fn remembered_adapter(spec: &str) -> autoconn::Chosen {
    autoconn::Chosen {
        spec: spec.into(),
        auto: true,
        named: false,
    }
}

/// A window test's scout, looking at the made-up computer `desk` (ICA-233): no test looks at this computer's adapters.
#[cfg(test)]
fn scout_on(desk: &scout::made_up::Desk) -> scout::Scout {
    scout::Scout::start(desk.clone(), std::time::Duration::from_millis(20), || {})
}

/// A window test's gate that lets every port be opened (the tests whose adapters are simulated vehicles by name).
#[cfg(test)]
fn no_gate(_: &str) -> Result<(), String> {
    Ok(())
}

/// A window test's gate on the made-up computer `desk`, as `devices::may_open_by_itself` judges this one: a port with a
/// device on it that does not name itself an OBD adapter is not opened by itself; any other is.
#[cfg(test)]
fn gate_on(desk: &scout::made_up::Desk) -> Gate {
    let usb = desk.usb.clone();
    Box::new(move |spec: &str| {
        // a CAN interface (ICA-67): as the real gate judges it, which needs nothing of the computer to refuse one
        if matches!(
            icarus_obd::port::Target::parse(spec.trim()),
            Ok(icarus_obd::port::Target::Can(_))
        ) {
            return icarus_obd::devices::may_open_by_itself_in(
                &icarus_obd::systree::MadeUp::new(),
                std::path::Path::new("/sys/bus/usb/devices"),
                spec,
            );
        }
        match usb
            .lock()
            .unwrap()
            .iter()
            .find(|c| autoconn::same_port(&c.spec, spec))
        {
            Some(c) if !c.sure => Err(format!(
                "{spec} is now {}, which does not name itself an OBD adapter",
                c.label
            )),
            _ => Ok(()),
        }
    })
}

/// The window tests' workers still running (`TestWorker`): none may outlive the home it writes into (`TestHome`).
#[cfg(test)]
static LIVE_TEST_WORKERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A window test's worker thread, stopped and joined when it goes (dropped at the end of the test, or when the test
/// fails): it is sent `Cmd::Quit` and waited for, so it can make no connection, and write no code history or record,
/// after its test's `TestHome` has put HOME back (into the real home, or another test's). `TestHome`'s drop checks that
/// none is left running.
#[cfg(test)]
pub(crate) struct TestWorker {
    quit: Sender<Cmd>,
    handle: Option<std::thread::JoinHandle<()>>,
}

#[cfg(test)]
impl TestWorker {
    /// Runs `worker` (the worker's loop on `quit`'s receiver) on a thread of its own, counted while it runs.
    pub(crate) fn start(quit: Sender<Cmd>, worker: impl FnOnce() + Send + 'static) -> TestWorker {
        /// Counts the thread out however it ends.
        struct Running;
        impl Drop for Running {
            fn drop(&mut self) {
                LIVE_TEST_WORKERS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
            }
        }
        LIVE_TEST_WORKERS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let handle = std::thread::spawn(move || {
            let _running = Running;
            worker()
        });
        TestWorker {
            quit,
            handle: Some(handle),
        }
    }

    /// Whether the worker has ended by itself.
    pub(crate) fn is_finished(&self) -> bool {
        self.handle
            .as_ref()
            .is_none_or(std::thread::JoinHandle::is_finished)
    }

    /// Stops the worker and waits for it.
    pub(crate) fn join(mut self) -> std::thread::Result<()> {
        let _ = self.quit.send(Cmd::Quit);
        self.handle.take().map_or(Ok(()), |h| h.join())
    }
}

#[cfg(test)]
impl Drop for TestWorker {
    fn drop(&mut self) {
        if let Some(h) = self.handle.take() {
            let _ = self.quit.send(Cmd::Quit);
            let _ = h.join();
        }
    }
}

#[cfg(test)]
impl Drop for TestHome {
    fn drop(&mut self) {
        // no window test's worker outlives its home: it would write into whatever HOME is put back next
        if !std::thread::panicking() {
            assert_eq!(
                LIVE_TEST_WORKERS.load(std::sync::atomic::Ordering::SeqCst),
                0,
                "a window test's worker is still running as its home goes"
            );
        }
        // put back while still holding the lock (the guard is dropped after this)
        for (v, was) in &self.before {
            match was {
                Some(x) => std::env::set_var(v, x),
                None => std::env::remove_var(v),
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[cfg(test)]
mod advanced_detail {
    use super::*;

    /// ICA-76: Basic speaks in words; Advanced adds the IDs, the fault byte and the protocol, and the PID numbers.
    #[test]
    fn advanced_adds_the_raw_detail_and_basic_keeps_to_words() {
        let a = icarus_obd::vehicles::ModuleAddr {
            tx: 0x7E0,
            rx: None,
            name: "engine (ECM)".into(),
            ext: None,
            bus: None,
            kind: String::new(),
            checked: true,
            source: String::new(),
            same_as: None,
        };
        assert_eq!(module_title(&a, false), "engine (ECM)");
        assert_eq!(module_title(&a, true), "7E0/7E8  engine (ECM)");
        let w = ["confirmed", "warning light requested"];
        assert_eq!(
            code_extra(&w, Some(0x1C), "UDS", false),
            "confirmed, warning light requested"
        );
        assert_eq!(
            code_extra(&w, Some(0x1C), "UDS", true),
            "confirmed, warning light requested -1C, UDS"
        );
        assert_eq!(pid_label(0x0C, "Engine speed", false), "Engine speed");
        assert_eq!(pid_label(0x0C, "Engine speed", true), "0C  Engine speed");
        assert_eq!(id_text(0x18DA10F1), "18DA10F1");
    }
}

#[cfg(test)]
mod guided {
    #[test]
    fn the_guided_scan_lists_each_code_once_most_urgent_first() {
        let found: Vec<(String, String)> = [
            ("P0456", "engine"),
            ("U0100", "body"),
            ("P0301", "engine"),
            ("U0100", "meter"),
            ("U0100", "body"),
        ]
        .iter()
        .map(|(c, m)| (c.to_string(), m.to_string()))
        .collect();
        let rows = super::guided_rows(&found, None, &Default::default());
        let order: Vec<(&str, &str)> = rows.iter().map(|r| (r.1.as_str(), r.5.as_str())).collect();
        assert_eq!(
            order,
            vec![
                ("P0301", "engine"),
                ("U0100", "body, meter"),
                ("P0456", "engine")
            ],
            "serious, soon, can wait; once each"
        );
        assert!(
            rows[0].4.as_deref().unwrap_or("").contains("coil"),
            "what to check first"
        );
        assert!(super::guided_rows(&[], None, &Default::default()).is_empty());
    }
}

#[cfg(test)]
mod level_pages {
    use super::*;

    fn shown(l: levels::Levels) -> Vec<&'static str> {
        PAGES
            .iter()
            .filter(|(p, _)| l.allows(need(*p)))
            .map(|(_, n)| *n)
            .collect()
    }

    #[test]
    fn each_level_shows_its_pages() {
        let basic = levels::Levels::default();
        assert_eq!(
            shown(basic),
            [
                "Vehicle",
                "Modules",
                "Live data",
                "Trail gauges",
                "Logs",
                "Garage",
                "Tools"
            ]
        );
        let adv = levels::Levels {
            advanced: true,
            tuning: false,
            ..Default::default()
        };
        assert_eq!(
            shown(adv),
            [
                "Vehicle",
                "Modules",
                "Live data",
                "Trail gauges",
                "Logs",
                "Tests",
                "Module settings",
                "Learning",
                "Bus",
                "Garage",
                "Tools"
            ]
        );
        let all = levels::Levels {
            advanced: true,
            tuning: true,
            ..Default::default()
        };
        assert_eq!(
            shown(all).len(),
            PAGES.len(),
            "Tuning adds Maps: every page"
        );
        assert!(shown(all).contains(&"Maps") && !shown(adv).contains(&"Maps"));
        // the gear's page is there at every level
        assert!(basic.allows(need(Page::App)));
    }
}

#[cfg(test)]
mod bus_dbc {
    use super::*;
    use std::time::{Duration, Instant};

    /// ICA-251: an extended-ID frame and a standard-ID frame of the same number are two rows, each with its own DBC
    /// lookup, and the profile's names are not given to the extended one.
    #[test]
    fn standard_and_extended_ids_of_one_number_are_separate_rows() {
        let dbc = icarus_core::dbc::parse(
            "BO_ 708 Std: 8 ECM\n SG_ A : 7|8@0+ (1,0) [0|255] \"\" Vector__XXX\n\nBO_ 2147484356 Ext: 8 ECM\n SG_ B : 7|8@0+ (1,0) [0|255] \"\" Vector__XXX\n",
        );
        let mut a = icarus_obd::bus::Analyzer::default();
        for (ext, byte) in [(false, 1u8), (true, 2), (false, 1), (true, 2)] {
            a.add(&icarus_obd::bus::Frame {
                id: 0x2C4,
                ext,
                data: vec![byte; 8],
                at: 0.0,
            });
        }
        let v = worker::view(&a, 1.0, false, None);
        assert_eq!(v.rows.len(), 2, "{:?}", v.rows);
        let rows: Vec<_> = v.rows.iter().map(|r| (r.0, r.1, r.3[0], r.5)).collect();
        assert_eq!(rows, [(0x2C4, 2, 1, false), (0x2C4, 2, 2, true)]);
        let cell = |r: &worker::BusRow| dbc_cell(&dbc, r.0, r.5, &r.3);
        assert!(cell(&v.rows[0]).contains("A"), "{}", cell(&v.rows[0]));
        assert!(cell(&v.rows[1]).contains("B"), "{}", cell(&v.rows[1]));
        let mut names = std::collections::BTreeMap::new();
        names.insert(0x2C4, "engine".to_string());
        assert_eq!(bus_name(&names, 0x2C4, false), "engine");
        assert_eq!(bus_name(&names, 0x2C4, true), "");
    }

    /// ICA-88: the Bus page's signals column on the simulated bus: the worker watches it as the page does, and the DBC
    /// names engine speed in 2C4's last bytes; an ID the DBC does not name has an empty cell.
    #[test]
    fn the_bus_page_names_the_signals() {
        // the simulated vehicle's record and the config folder: a home of the test's own
        let home = TestHome::new("busdbc");
        let dbc = icarus_core::dbc::parse(
            "BO_ 708 Engine: 8 ECM\n SG_ EngineSpeed : 7|16@0+ (1,0) [0|8000] \"rpm\" Vector__XXX\n",
        );
        let (ctx, crx) = std::sync::mpsc::channel();
        let (etx, erx) = std::sync::mpsc::channel();
        // an empty fence: the test reads no profile or module-data set from the home folder for its bus watch
        let worker = TestWorker::start(ctx.clone(), move || {
            worker::run_with_links(
                crx,
                etx,
                icarus_obd::fence::Fence::default,
                || {},
                &worker::open,
                &|| Ok(()),
                worker::no_devices(),
            )
        });
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        let end = Instant::now() + Duration::from_secs(30);
        let mut connected = false;
        let mut cell = None;
        let mut other = None;
        while Instant::now() < end && cell.is_none() {
            let Ok(e) = erx.recv_timeout(Duration::from_millis(200)) else {
                continue;
            };
            match e {
                Event::Connected(_) if !connected => {
                    connected = true;
                    ctx.send(Cmd::BusStart(None, false)).unwrap();
                }
                Event::Bus(v) => {
                    for (id, _, _, data, _, ext) in &v.rows {
                        if *id == 0x2C4 {
                            cell = Some(dbc_cell(&dbc, *id, *ext, data));
                        } else {
                            other = Some(dbc_cell(&dbc, *id, *ext, data));
                        }
                    }
                }
                _ => {}
            }
        }
        let _ = ctx.send(Cmd::BusStop);
        // the worker ends once the watch has stopped and the window's side is gone
        drop(ctx);
        worker.join().unwrap();
        drop(home);
        let cell = cell.expect("2C4 seen on the bus page");
        let rpm: f64 = cell
            .strip_prefix("Engine: EngineSpeed ")
            .and_then(|r| r.strip_suffix(" rpm"))
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("{cell}"));
        assert!((750.0..=830.0).contains(&rpm), "{cell}");
        assert_eq!(other.as_deref(), Some(""), "an ID the DBC does not name");
    }
}

#[cfg(test)]
mod read_only_start {
    use super::*;
    use std::cell::Cell;

    fn line(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    /// ICA-192: the floor is asked for by `--read-only` anywhere on the line (beside an option the window does not know,
    /// and where `--mark` took it as its text) or by ICARUS_READ_ONLY, and held at once; a line without either holds
    /// nothing.
    #[test]
    fn the_floor_is_taken_from_the_whole_line() {
        let held = Cell::new(0);
        let hold = || held.set(held.get() + 1);
        for (a, env) in [
            (&["--read-only"][..], false),
            (&["--page", "live"], true),
            (&["--read-only", "--page", "modules", "--sacn"], false),
            (&["--learn", "--mark"], true),
            (&["--learn", "--mark", "--read-only"], false),
        ] {
            held.set(0);
            assert!(take_floor(&line(a), env, &hold), "{a:?}");
            assert_eq!(held.get(), 1, "{a:?}: held");
        }
        held.set(0);
        assert!(!take_floor(
            &line(&["--page", "live", "--mark", "read-only"]),
            false,
            &hold
        ));
        assert_eq!(held.get(), 0);
    }

    /// ICA-192 at start: `icarus-app --read-only` and ICARUS_READ_ONLY=1 each hold the floor before the window opens, and
    /// the line a window already open is handed carries `--read-only` once; a line that does not parse is this start's
    /// error (it exits 2), not handed over; without either, nothing is held and the line goes as given.
    #[test]
    fn a_start_holds_the_floor_and_hands_it_on() {
        let held = Cell::new(0);
        let hold = || held.set(held.get() + 1);
        let b = begin(line(&["--read-only", "--connect"]), false, &hold).unwrap();
        assert!(b.read_only && b.start.connect);
        assert_eq!(held.get(), 1);
        assert_eq!(b.hand, line(&["--read-only", "--connect"]));
        let b = begin(line(&["--page", "live"]), true, &hold).unwrap();
        assert!(b.read_only);
        assert_eq!(held.get(), 2, "ICARUS_READ_ONLY held it");
        assert_eq!(b.hand, line(&["--page", "live", "--read-only"]));
        let b = begin(line(&["--read-only"]), true, &hold).unwrap();
        assert_eq!(b.hand, line(&["--read-only"]), "said once");
        let e = begin(
            line(&["--read-only", "--page", "modules", "--sacn"]),
            false,
            &hold,
        )
        .err()
        .expect("a line that does not parse");
        assert_eq!(e, "unknown option --sacn");
        held.set(0);
        let b = begin(line(&["--page", "live"]), false, &hold).unwrap();
        assert!(!b.read_only);
        assert_eq!(held.get(), 0);
        assert_eq!(b.hand, line(&["--page", "live"]));
    }

    /// ICA-172, `--guest` handed to a window already open: the window is a guest from then on, and the action log
    /// gets the session's line at the hand-over (no connection may follow to write it), once.
    #[test]
    fn a_window_handed_guest_says_so_in_the_action_log() {
        let home = TestHome::new("handed-guest");
        let log = home.dir.join("state/icarus/actions.log");
        assert!(!handed_guest(&line(&["--page", "live"])));
        assert!(!log.exists() && !icarus_obd::guest::on());
        assert!(handed_guest(&line(&["--guest", "--read-only"])));
        assert!(icarus_obd::guest::held());
        let text = std::fs::read_to_string(&log).unwrap();
        assert_eq!(text.lines().count(), 1, "{text}");
        assert!(
            text.contains(
                "guest session: the open window was handed --guest: nothing of the vehicle is kept"
            ),
            "{text}"
        );
        // a second start with --guest: it is one already
        assert!(handed_guest(&line(&["--guest"])));
        assert_eq!(std::fs::read_to_string(&log).unwrap(), text);
        // and a write refused from here on leaves its fixed line
        assert!(icarus_obd::lock::session_allows_changes().is_err());
        let text = std::fs::read_to_string(&log).unwrap();
        assert_eq!(text.lines().count(), 2, "{text}");
        assert!(text
            .lines()
            .last()
            .unwrap()
            .ends_with("write refused: guest session"));
        drop(home);
    }

    /// ICA-172 at start: `icarus-app --guest` is a guest session for the whole run, taken from the whole line like the
    /// floor (which it holds too: a guest session is read-only), and the line a window already open is handed carries
    /// both, so that window becomes a guest and says it is read-only. A line without it starts no guest session.
    #[test]
    fn a_start_as_a_guest_holds_the_floor_and_stays_a_guest() {
        let held = Cell::new(0);
        let hold = || held.set(held.get() + 1);
        assert!(!take_guest(&line(&["--page", "live", "--mark", "guest"])));
        assert!(!icarus_obd::guest::on());
        let b = begin(line(&["--page", "live"]), false, &hold).unwrap();
        assert!(!b.read_only && !icarus_obd::guest::asked(&b.hand));
        // the line read: --guest is an option of the window's, and asks for the floor
        let b = begin(line(&["--guest", "--connect"]), false, &hold).unwrap();
        assert!(b.read_only && b.start.connect);
        assert_eq!(held.get(), 1, "the floor held");
        assert_eq!(b.hand, line(&["--guest", "--connect", "--read-only"]));
        // as the window already open takes that line (single::listen): a guest from then on
        assert!(take_floor(&b.hand, false, &hold));
        assert!(take_guest(&b.hand));
        assert!(icarus_obd::guest::held() && icarus_obd::guest::on());
        assert!(
            icarus_obd::guest::switch(false),
            "the switch does not end a guest session started with --guest"
        );
        assert!(icarus_obd::lock::session_read_only());
        // beside an option the window does not know, it is still taken (the line itself is this start's error)
        held.set(0);
        assert!(take_floor(&line(&["--sacn", "--guest"]), false, &hold));
        assert_eq!(held.get(), 1);
        assert!(begin(line(&["--sacn", "--guest"]), false, &hold).is_err());
    }
}

/// The window itself (`App::events`) on a worker of the test's own, as the window runs it: what reaches its dialogs and
/// what it says.
#[cfg(test)]
mod window_writes {
    use super::*;
    use std::time::{Duration, Instant};

    /// The window on a worker of the test's own: the simulated vehicles (`worker::tests::two_vehicles`), `floor` as the
    /// session floor, and the adapter `other` (the simulated vehicle giving another VIN) chosen as a real adapter is, so
    /// the window connects by itself and `auto` is on.
    fn window(floor: fn() -> Result<(), String>) -> (App, TestWorker) {
        let (tx, wrx) = channel();
        let (wtx, rx) = channel();
        let worker = TestWorker::start(tx.clone(), move || {
            worker::run_with(
                wrx,
                wtx,
                icarus_obd::fence::Fence::default,
                || {},
                &worker::tests::two_vehicles,
                &floor,
            )
        });
        let (_later, handed) = channel();
        let app = App::wired(
            &egui::Context::default(),
            Start::default(),
            Wires {
                tx,
                rx,
                handed,
                chosen: remembered_adapter("other"),
                scout: scout_on(&scout::made_up::Desk::default()),
                gate: Box::new(no_gate),
            },
        );
        (app, worker)
    }

    /// The worker's events taken as the window takes them each frame, until `ok`; panics after 30 s.
    fn until(app: &mut App, what: &str, ok: impl Fn(&App) -> bool) {
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            app.events();
            if ok(app) {
                return;
            }
            assert!(Instant::now() < end, "no {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// ICA-279: Tuning on the simulated vehicle. Start reads the values chosen and, of itself, those the open map's axes
    /// follow; the cell in use is marked on the map beside the cards, both charts draw, and leaving the page reads only
    /// the values chosen again.
    #[test]
    fn tuning_shows_live_cards_beside_the_map_with_its_cell_in_use() {
        use egui_kittest::{kittest::Queryable, Harness};
        const DEF: &str = r#"<XDFFORMAT version="1.70">
  <XDFHEADER><deftitle>Fictional ECU</deftitle><CATEGORY index="0x0" name="Ignition" />
    <DEFAULTS datasizeinbits="8" sigdigits="2" outputtype="1" signed="0" lsbfirst="0" float="0" /></XDFHEADER>
  <XDFTABLE uniqueid="0x7"><title>Spark by load</title><CATEGORYMEM index="0" category="1" />
    <XDFAXIS id="x"><EMBEDDEDDATA mmedaddress="0x00" mmedelementsizebits="8" mmedcolcount="3" /><indexcount>3</indexcount>
      <units>rpm</units><decimalpl>0</decimalpl><MATH equation="X*100"><VAR id="X" /></MATH></XDFAXIS>
    <XDFAXIS id="y"><EMBEDDEDDATA mmedaddress="0x03" mmedelementsizebits="8" mmedrowcount="2" /><indexcount>2</indexcount>
      <units>%</units><decimalpl>0</decimalpl><MATH equation="X"><VAR id="X" /></MATH></XDFAXIS>
    <XDFAXIS id="z"><EMBEDDEDDATA mmedaddress="0x05" mmedelementsizebits="8" mmedrowcount="2" mmedcolcount="3" />
      <decimalpl>0</decimalpl></XDFAXIS></XDFTABLE>
</XDFFORMAT>"#;
        let home = TestHome::new("app-ica279-tuning");
        let (def, image) = (home.dir.join("t.xdf"), home.dir.join("t.bin"));
        std::fs::write(&def, DEF).unwrap();
        std::fs::write(&image, [8, 30, 60, 20, 80, 1, 2, 3, 4, 5, 6, 0, 0, 0, 0, 0]).unwrap();
        let (mut app, worker) = window(|| Ok(()));
        until(&mut app, "connection", |a| a.info.is_some());
        app.maps
            .open_paths(&def.display().to_string(), &image.display().to_string());
        app.page = Page::Tuning;
        let mut h = Harness::builder()
            .with_size(vec2(1400.0, 900.0))
            .build_ui_state(
                |ui, app: &mut App| {
                    let pal = theme::palette_for(true, None);
                    app.events();
                    app.follow_map();
                    app.feed_maps();
                    app.page_tuning(ui, &pal);
                },
                app,
            );
        h.step();
        // the one map of the list
        h.get_by_label("Map").click();
        h.run_steps(3);
        h.get_by_label("Spark by load").click();
        h.run_steps(3);
        assert!(!h.state().chosen.contains(&0x04), "load is not one I chose");
        h.get_by_label("Start").click();
        let end = Instant::now() + Duration::from_secs(30);
        while h
            .query_by_label_contains("Following engine speed across, engine load down")
            .is_none()
        {
            assert!(
                Instant::now() < end,
                "no cell in use: {:?}",
                h.state().map_needs
            );
            h.step();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(h.state().map_needs, [0x0C, 0x04]);
        // idling: the first column and row
        assert_eq!(h.query_all_by_label_contains("\u{2022} live").count(), 1);
        for chart in ["Engine", "Fuel"] {
            assert!(h.query_by_label(chart).is_some(), "{chart}");
        }
        // files and saving stay on the Maps page
        assert!(h.query_by_label("Save as").is_none());
        let app = h.state_mut();
        app.page = Page::Live;
        app.follow_map();
        assert!(app.map_needs.is_empty());
        drop(h);
        worker.join().unwrap();
        drop(home);
    }

    /// ICA-279: the cards on Live data keep what I picked and their order for the vehicle, after a restart too; a guest's
    /// are not kept. The gauges' lowest and highest are of the whole time, not of the line's last minutes.
    #[test]
    fn the_cards_picked_and_their_order_are_kept_for_the_vehicle() {
        use egui_kittest::{kittest::Queryable, Harness};
        let page = |app: App| {
            Harness::builder()
                .with_size(vec2(1100.0, 900.0))
                .build_ui_state(
                    |ui, app: &mut App| {
                        app.page_live(ui, &theme::palette_for(true, None));
                    },
                    app,
                )
        };
        let home = TestHome::new("app-ica279");
        let (mut app, worker) = window(|| Ok(()));
        until(&mut app, "connection", |a| a.info.is_some());
        assert_eq!(app.chosen[..2], [0x0C, 0x05]);
        let mut h = page(app);
        h.step();
        // the second card's menu
        h.get_all_by_label("…").nth(1).unwrap().click();
        h.run_steps(3);
        h.get_by_label("Move earlier").click();
        h.run_steps(3);
        assert_eq!(h.state().chosen[..2], [0x05, 0x0C]);
        h.get_by_label("Choose values").click();
        h.run_steps(3);
        h.get_by_label_contains("Vehicle speed").click();
        h.run_steps(3);
        let picked = h.state().chosen.clone();
        assert_eq!(picked.last(), Some(&0x0D), "a new one comes last");
        // read for longer than the line keeps: the extremes stay
        for (at, v) in [(0.0, 20.0), (1.0, 90.0), (500.0, 50.0)] {
            let app = h.state_mut();
            let e = app.extremes.entry(0x05).or_insert((v, v));
            *e = (e.0.min(v), e.1.max(v));
            cards::keep(app.history.entry(0x05).or_default(), at, v);
        }
        let gauge = h.state().live_card(0x05, CardSize::Large).unwrap();
        assert_eq!(gauge.history.unwrap().len(), 1);
        assert!(!gauge.lines[0].0.contains('-'), "{:?}", gauge.lines);
        drop(h);
        worker.join().unwrap();
        // started again
        let (mut app, worker) = window(|| Ok(()));
        until(&mut app, "connection", |a| a.info.is_some());
        assert_eq!(app.chosen, picked);
        // a guest's picks are not kept
        app.guest = true;
        app.chosen = vec![0x0C];
        app.keep_cards();
        assert_eq!(
            icarus_obd::garage::cards(app.info.as_ref().unwrap().vin.as_deref().unwrap()),
            Some(picked)
        );
        drop(app);
        worker.join().unwrap();
        drop(home);
    }

    fn number(app: &App) -> u64 {
        app.info.as_ref().map_or(0, |i| i.connection.number)
    }

    /// The clear, routine and setting dialogs, opened on the connection open now as their buttons open them.
    fn open_all(app: &mut App) {
        app.confirms.clear =
            app.ask((None, "every engine and transmission module (OBD-II)".into()));
        app.confirms.service = app.ask(icarus_obd::sim::services().remove(0));
        app.confirms.setting = app.ask((icarus_obd::sim::settings().remove(0), Some("off".into())));
        assert!(!none_open(app), "the dialogs opened");
    }

    fn none_open(app: &App) -> bool {
        app.confirms.clear.is_none()
            && app.confirms.service.is_none()
            && app.confirms.setting.is_none()
    }

    /// ICA-259 through the window: connected, the Tasks page finds the vehicle's calibration IDs (read once per
    /// connection, not each frame), the open definition's verified recipe for them, and the wizard's inputs.
    #[test]
    fn the_tasks_page_finds_its_recipe_for_the_connected_vehicle() {
        let home = TestHome::new("app-ica259");
        let (mut app, worker) = window(icarus_obd::lock::session_allows_changes);
        until(&mut app, "the connection", |a| a.link == Link::On);
        let ids = app.ecu_ids();
        assert!(
            !ids.is_empty(),
            "the simulated vehicle reports a calibration ID"
        );
        assert_eq!(
            app.ecu_ids_kept.as_ref(),
            Some(&ids),
            "kept for the connection"
        );
        // the files, made up: a one-value definition and a small image, with a recipe for this vehicle's ECU
        const DEF: &str = r#"<XDFFORMAT version="1.70">
  <XDFHEADER><deftitle>Fictional ECU</deftitle>
    <DEFAULTS datasizeinbits="8" sigdigits="2" outputtype="1" signed="0" lsbfirst="0" float="0" /></XDFHEADER>
  <XDFCONSTANT uniqueid="0x1"><title>Rev limit</title>
    <EMBEDDEDDATA mmedaddress="0x00" mmedelementsizebits="16" /><units>rpm</units>
    <MATH equation="X"><VAR id="X" /></MATH></XDFCONSTANT>
</XDFFORMAT>"#;
        let def = home.dir.join("test.xdf");
        std::fs::write(&def, DEF).unwrap();
        let image = home.dir.join("stock.bin");
        let mut img = vec![0u8; 0x20];
        img[0..2].copy_from_slice(&5000u16.to_be_bytes());
        std::fs::write(&image, &img).unwrap();
        let recipe = tasks::recipe_path(&def);
        let list = ids
            .iter()
            .map(|i| format!("\"{i}\""))
            .collect::<Vec<_>>()
            .join(", ");
        std::fs::write(
            &recipe,
            format!(
                "format_version = 1\nkind = \"task-recipe\"\ndefinition_sha256 = \"{}\"\necu_ids = [{list}]\n\
                 [[task]]\nkind = \"rev-limiter\"\ntable = \"Rev limit\"\nmin = 1000\nmax = 7000\nredline = 6000\n",
                icarus_core::moddata::sha256_hex(DEF.as_bytes())
            ),
        )
        .unwrap();
        app.maps
            .open_paths(&def.display().to_string(), &image.display().to_string());
        // not verified yet: no recipe, and the page says why
        app.look_for_recipe();
        assert!(app.tasks.recipe.is_none(), "{}", app.tasks.recipe_note);
        let config = icarus_obd::vehicles::user_dir()
            .and_then(|d| d.parent().map(std::path::Path::to_path_buf))
            .unwrap();
        for p in [&def, &recipe] {
            let sha = icarus_core::moddata::sha256_hex(&std::fs::read(p).unwrap());
            icarus_core::guard::verify(&config, &sha).unwrap();
        }
        // the key is the same, so the page is not looked at again until "Check again" clears it
        app.look_for_recipe();
        assert!(app.tasks.recipe.is_none());
        app.tasks.key = None;
        app.look_for_recipe();
        assert!(app.tasks.recipe.is_some(), "{}", app.tasks.recipe_note);
        let i = app.tasks.inputs.as_ref().expect("the wizard's inputs");
        assert_eq!(i.original, img);
        // a drop empties the IDs
        app.link = Link::Off;
        assert!(app.ecu_ids().is_empty() && app.ecu_ids_kept.is_none());
        drop(app);
        worker.join().unwrap();
    }

    /// ICA-105 in the window: its clear, routine and setting dialogs, open on one connection, are gone once the worker
    /// says the adapter disconnected, once it connected again (the window's events, as each frame takes them), and once a
    /// connection did not come up.
    #[test]
    fn the_windows_dialogs_close_when_their_connection_ends() {
        let home = TestHome::new("app-ica105");
        let (mut app, worker) = window(icarus_obd::lock::session_allows_changes);
        until(&mut app, "the connection", |a| a.link == Link::On);
        assert_eq!(number(&app), 1);
        open_all(&mut app);
        let _ = app.tx.send(Cmd::Disconnect);
        until(&mut app, "the disconnect", |a| a.link == Link::Off);
        assert!(none_open(&app), "gone after Disconnected");
        let _ = app.tx.send(Cmd::Connect("other".into()));
        until(&mut app, "the second connection", |a| number(a) == 2);
        open_all(&mut app);
        // the adapter connects again, to the simulated vehicle's own VIN
        let _ = app.tx.send(Cmd::Connect("sim".into()));
        until(&mut app, "the third connection", |a| number(a) == 3);
        assert!(none_open(&app), "gone after Connected");
        assert_eq!(
            app.info.as_ref().and_then(|i| i.vin.as_deref()),
            Some(icarus_obd::sim::VIN)
        );
        open_all(&mut app);
        let _ = app.tx.send(Cmd::Connect("nowhere".into()));
        until(&mut app, "the failure", |a| {
            a.status.starts_with("Waiting for the adapter")
        });
        assert!(none_open(&app), "gone after Failed");
        drop(app);
        worker.join().unwrap();
        drop(home);
    }

    /// Every file under `dir` with its length, for a before and after.
    fn files(dir: &std::path::Path) -> Vec<(std::path::PathBuf, u64)> {
        let mut out = Vec::new();
        let mut todo = vec![dir.to_path_buf()];
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                match e.metadata() {
                    Ok(m) if m.is_dir() => todo.push(p),
                    Ok(m) => out.push((p, m.len())),
                    Err(_) => {}
                }
            }
        }
        out.sort();
        out
    }

    /// Bug (test isolation): a window's worker never outlives its test. The window connects by itself as it starts (the
    /// simulated vehicle, which writes its code history at every connection); dropped at once, in the middle of that
    /// connection, its worker is stopped and waited for, so none is left running and nothing more is written into the
    /// home (it would otherwise write into whatever HOME was put back next: another test's, or the real one).
    #[test]
    fn a_windows_worker_ends_with_it() {
        let home = TestHome::new("worker-ends");
        let (app, worker) = window(icarus_obd::lock::session_allows_changes);
        drop(app);
        drop(worker);
        assert_eq!(
            LIVE_TEST_WORKERS.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "no window worker left running"
        );
        let after = files(&home.dir);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(
            files(&home.dir),
            after,
            "nothing written after the window went"
        );
        drop(home);
    }

    /// ICA-222 review: the window's Bench make is emptied when the connection ends, and shows only what the connection
    /// kept: named for a vehicle whose VIN names its make, it is not kept, and the field says so (empty).
    #[test]
    fn the_bench_make_field_goes_with_the_connection() {
        let home = TestHome::new("app-ica222");
        let (mut app, worker) = window(icarus_obd::lock::session_allows_changes);
        until(&mut app, "the connection", |a| a.link == Link::On);
        app.bench_make = "toyota".into();
        // as the Disconnect button does: no automatic connection after it
        app.user_off = true;
        let _ = app.tx.send(Cmd::Disconnect);
        until(&mut app, "the disconnect", |a| a.link == Link::Off);
        assert_eq!(app.bench_make, "", "forgotten with the connection");
        app.bench_make = "toyota".into();
        app.adapter = "other".into();
        app.connect_with_bench_make();
        until(&mut app, "the second connection", |a| number(a) == 2);
        assert_eq!(
            app.bench_make, "",
            "a VIN that names its make keeps no bench make"
        );
        let made = app.info.as_ref().unwrap().make.as_ref().unwrap();
        assert_eq!((made.make.as_deref(), made.chosen), (Some("toyota"), false));
        assert_eq!(app.make_words(), "make from the VIN: toyota");
        drop(app);
        worker.join().unwrap();
        drop(home);
    }

    /// A session floor of the test's own that refuses, as `lock::session_allows_changes` does in a read-only run (the floor
    /// for the whole run would be every test's in this process).
    fn read_only_floor() -> Result<(), String> {
        Err("session read-only: this test's own floor".into())
    }

    /// ICA-192 in the window: on a read-only session with a real adapter (`auto` on), "Save a report and clear" is refused
    /// with nothing sent, and the window says why ("session read-only"), not that the adapter is asleep; the link stays up.
    #[test]
    fn a_refused_clear_is_said_as_it_is() {
        let home = TestHome::new("app-ica192");
        let (mut app, worker) = window(read_only_floor);
        until(&mut app, "the connection", |a| a.link == Link::On);
        until(&mut app, "the connection's requests", |a| {
            !a.sent_log.is_empty()
        });
        assert!(app.auto, "connected as to a real adapter");
        app.sent_log.clear();
        app.confirms.clear =
            app.ask((None, "every engine and transmission module (OBD-II)".into()));
        let Some(confirm::Asked {
            what: (target, _),
            on,
        }) = app.confirms.clear.clone()
        else {
            panic!("the clear's dialog did not open")
        };
        app.clear_yes(target, on);
        assert!(app.confirms.clear.is_none(), "the yes closed it");
        until(&mut app, "the refusal", |a| a.error.is_some());
        let e = app.error.clone().unwrap_or_default();
        assert!(
            e.starts_with("not cleared") && e.contains("session read-only"),
            "{e}"
        );
        assert_eq!(app.status, "The clear did not run to the end.");
        assert!(app.link == Link::On, "the link is still up");
        let _ = app.tx.send(Cmd::Disconnect);
        until(&mut app, "the disconnect", |a| a.link == Link::Off);
        assert!(app.sent_log.is_empty(), "nothing went onto the bus");
        drop(app);
        worker.join().unwrap();
        drop(home);
    }

    /// ICA-220 in the window: a routine the learner took from the bus, named on the Learning page, is added to the
    /// vehicle's file in the test's own home (never the real one) as an unchecked `[[service]]` entry with the learner's
    /// cautious conditions, and the Tests page offers it; one on an airbag module, or on a module of unknown kind where the
    /// make's profile names no airbag module (GM), is refused with nothing written.
    #[test]
    fn a_learned_routine_is_named_and_added_from_the_learning_page() {
        use icarus_obd::actuator::Condition;
        let home = TestHome::new("app-ica220");
        let (mut app, worker) = window(icarus_obd::lock::session_allows_changes);
        let mut an = icarus_obd::bus::Analyzer::watching(icarus_obd::fence::Fence::default());
        let frame = |id: u32, data: &[u8], at: f64| icarus_obd::bus::Frame {
            id,
            ext: false,
            data: data.to_vec(),
            at,
        };
        an.add(&frame(0x7E0, &[0x05, 0x31, 0x01, 0x02, 0x03, 0x01], 1.0));
        an.add(&frame(0x7E8, &[0x04, 0x71, 0x01, 0x02, 0x03], 1.1));
        an.finish();
        assert_eq!(an.services.len(), 1, "{:?}", an.notes);
        let learned = an.services[0].clone();
        assert_eq!(
            service_detail(&learned),
            "module 7E0 (answers 7E8), routine 0203, parameters 01"
        );
        app.learn_services = vec![
            (learned.clone(), false),
            (
                icarus_obd::service::ServiceDef {
                    module: 0x780,
                    ..learned.clone()
                },
                false,
            ),
            (
                icarus_obd::service::ServiceDef {
                    module: 0x7A4,
                    ..learned.clone()
                },
                false,
            ),
        ];
        // named on the page, then added
        app.learn_services[0].0.name = " Oil life reset ".into();
        app.add_learned_service("toyota", 0);
        assert_eq!(app.error, None);
        assert!(app.learn_services[0].1, "marked as added");
        assert!(app.status.contains("Tests page"), "{}", app.status);
        let vehicles = home.dir.join("config/icarus/vehicles");
        let file = vehicles.join("toyota.toml");
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(
            text.contains("[[service]]\nname = \"Oil life reset\""),
            "{text}"
        );
        let (all, problems) = icarus_obd::vehicles::load(Some(&vehicles));
        assert!(problems.is_empty(), "{problems:?}");
        let s = icarus_obd::vehicles::find(&all, "toyota")
            .unwrap()
            .services
            .iter()
            .find(|s| s.name == "Oil life reset")
            .unwrap()
            .clone();
        assert_eq!(
            (s.module, s.routine, s.params.clone(), s.checked),
            (0x7E0, 0x0203, vec![0x01], false)
        );
        assert_eq!(
            (s.conditions.clone(), s.max_seconds, s.extended, s.wired),
            (
                vec![Condition::EngineOff, Condition::Stationary],
                30,
                true,
                true
            )
        );
        // refused: nothing written, not marked as added
        for (make, i, want) in [
            ("toyota", 1, "airbag"),
            ("gm", 2, "could be the airbag module"),
        ] {
            app.error = None;
            app.add_learned_service(make, i);
            let e = app.error.clone().unwrap_or_default();
            assert!(e.contains(want), "{want}: {e}");
            assert!(!app.learn_services[i].1);
        }
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        assert!(!vehicles.join("gm.toml").exists());
        drop(app);
        worker.join().unwrap();
        drop(home);
    }
}

/// ICA-172 in the window itself: its own writers (the remembered adapter, a vehicle's folder, a listening device's
/// capture) under the worker's Guest switch, and what turning the switch on says and stops.
#[cfg(test)]
mod guest_window {
    use super::*;
    use std::time::{Duration, Instant};
    use worker::tests::{a_friends_vehicle, FRIEND, SECOND};

    /// The window on a worker of the test's own that is part of the window's guest session (as `App::new` wires it),
    /// with the adapter `parked` (a friend's vehicle, engine off) chosen as a real adapter is: the window connects to
    /// it by itself at start, before the Guest switch can be reached.
    fn window() -> (App, TestWorker) {
        let (tx, wrx) = channel();
        let (wtx, rx) = channel();
        let session = icarus_obd::guest::session();
        let worker = TestWorker::start(tx.clone(), move || {
            session.enter();
            worker::run_with(
                wrx,
                wtx,
                icarus_obd::fence::Fence::default,
                || {},
                &a_friends_vehicle,
                &icarus_obd::lock::session_allows_changes,
            )
        });
        let (_later, handed) = channel();
        let app = App::wired(
            &egui::Context::default(),
            Start::default(),
            Wires {
                tx,
                rx,
                handed,
                chosen: remembered_adapter("parked"),
                scout: scout_on(&scout::made_up::Desk::default()),
                gate: Box::new(no_gate),
            },
        );
        (app, worker)
    }

    /// The worker's and the listener's events taken as the window takes them each frame, until `ok`; panics after 30 s.
    fn until(app: &mut App, what: &str, ok: impl Fn(&App) -> bool) {
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            app.events();
            if ok(app) {
                return;
            }
            assert!(Instant::now() < end, "no {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn disconnect(app: &mut App) {
        app.user_off = true;
        let _ = app.tx.send(Cmd::Disconnect);
        until(app, "the disconnect", |a| a.link == Link::Off);
    }

    /// The window connects by itself at start and keeps that vehicle like any other: its folder, the adapter to start
    /// with next time. Guest ticked afterwards says so, with the folder (it is not undone, and not hidden). From then
    /// on the window's own writers keep nothing: the next vehicle gets no folder, the adapter is not remembered, a
    /// vehicle's folder cannot be made by hand, and a listening device's capture is not started. Guest off again, the
    /// writers write.
    #[test]
    fn the_windows_own_writers_keep_nothing_under_the_guest_switch() {
        let home = TestHome::new("guest-window");
        let vehicles = icarus_obd::folders::documents_in(&home.dir).join("Vehicles");
        let (mut app, worker) = window();
        until(&mut app, "the connection at start", |a| a.link == Link::On);
        assert!(!app.guest && !icarus_obd::guest::on());
        assert!(vehicles.join(FRIEND).is_dir(), "kept: no guest yet");
        assert_eq!(autoconn::remembered().as_deref(), Some("parked"));
        disconnect(&mut app);
        // Guest ticked: the worker throws the switch, and it is this thread's too
        app.set_guest(true);
        until(&mut app, "the Guest switch", |_| icarus_obd::guest::on());
        assert!(app.guest);
        let folder = vehicles.join(FRIEND).display().to_string();
        assert!(
            app.guest_note.contains(&folder)
                && app.guest_note.contains("was kept like any other")
                && app.guest_note.contains("icarus-app --guest"),
            "{}",
            app.guest_note
        );
        // another vehicle, as a guest: no folder, and the adapter it came through is not the one for next time
        app.adapter = "second".into();
        let _ = app.tx.send(Cmd::Connect("second".into()));
        until(&mut app, "the guest connection", |a| {
            a.link == Link::On
                && a.info
                    .as_ref()
                    .is_some_and(|i| i.vin.as_deref() == Some(SECOND))
        });
        assert!(!vehicles.join(SECOND).exists(), "no folder for the guest");
        assert_eq!(
            autoconn::remembered().as_deref(),
            Some("parked"),
            "the guest's adapter is not remembered"
        );
        autoconn::remember("bt:AA:BB:CC:DD:EE:FF");
        assert_eq!(autoconn::remembered().as_deref(), Some("parked"));
        assert!(icarus_obd::garage::ensure(SECOND).is_err());
        assert!(!vehicles.join(SECOND).exists());
        // a listening device started now writes no capture
        let logs = home.dir.join("Documents/Icarus/logs");
        let l = listen::start("sim:listen", 6, Some(logs.clone()), || {});
        assert!(l.file.is_none(), "no capture file in a guest session");
        l.stop();
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            match l.rx.recv_timeout(Duration::from_millis(100)) {
                Ok(listen::Event::Ended(_)) => break,
                _ => assert!(Instant::now() < end, "the listener did not end"),
            }
        }
        assert!(!logs.exists(), "nor its folder");
        // the switch does not go off while connected; after the disconnect it does, and the writers write again
        app.set_guest(false);
        until(&mut app, "the switch refused", |a| a.guest);
        assert!(icarus_obd::guest::on());
        disconnect(&mut app);
        app.set_guest(false);
        until(&mut app, "the switch off", |a| {
            !a.guest && !icarus_obd::guest::on()
        });
        assert!(app.guest_note.is_empty());
        autoconn::remember("second");
        assert_eq!(autoconn::remembered().as_deref(), Some("second"));
        assert!(icarus_obd::garage::ensure(SECOND).is_ok());
        drop(app);
        worker.join().unwrap();
        drop(home);
    }

    /// A listening device's capture running when Guest goes on (the review's finding): the window stops the listener
    /// and says so, with where the capture written before is; nothing asked on the bus after that is in the file.
    #[test]
    fn turning_guest_on_stops_a_listening_capture() {
        let home = TestHome::new("guest-listen");
        let logs = home.dir.join("Documents/Icarus/logs");
        let (mut app, worker) = window();
        until(&mut app, "the connection at start", |a| a.link == Link::On);
        disconnect(&mut app);
        let l = listen::start("sim:listen", 6, Some(logs.clone()), || {});
        let file = l.file.clone().expect("a capture outside a guest session");
        app.listen_file = l.file.clone();
        app.listener = Some(l);
        let mut talker =
            icarus_obd::elm::connect_target(&icarus_obd::port::Target::parse("sim").unwrap())
                .unwrap()
                .0;
        // the capture is being written: the talker's request for engine speed gets into it
        let end = Instant::now() + Duration::from_secs(30);
        while !std::fs::read_to_string(&file).is_ok_and(|t| t.contains("7DF  02 01 0C")) {
            let _ = icarus_obd::j1979::read(&mut talker, 0x0C);
            app.events();
            assert!(Instant::now() < end, "nothing captured");
            std::thread::sleep(Duration::from_millis(30));
        }
        app.set_guest(true);
        assert!(
            app.guest_note.contains("capture was stopped")
                && app.guest_note.contains(&file.display().to_string()),
            "{}",
            app.guest_note
        );
        until(&mut app, "the listener's end", |a| a.listener.is_none());
        until(&mut app, "the Guest switch", |_| icarus_obd::guest::on());
        // the capture as the stop left it; then the guest's vehicle is asked for its road speed, and the file does not
        // change (compared whole: the simulated bus is every test's, so what was heard before the stop is not this
        // test's to say)
        let stopped = std::fs::read_to_string(&file).unwrap();
        assert!(stopped.contains("7DF  02 01 0C"), "{stopped}");
        for _ in 0..5 {
            let _ = icarus_obd::j1979::read(&mut talker, 0x0D);
            std::thread::sleep(Duration::from_millis(30));
        }
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            stopped,
            "nothing more was written"
        );
        drop(app);
        worker.join().unwrap();
        drop(home);
    }

    /// ICA-111 in the window: the advice a confirmation shows comes from the battery measured when it was asked, and
    /// is there before the yes; none at 12.4 V or more, none when not measured, none in place of a refusal.
    #[test]
    fn a_confirmation_says_the_batterys_advice_before_the_yes() {
        let home = TestHome::new("guest-battery");
        let (mut app, worker) = window();
        until(&mut app, "the connection at start", |a| a.link == Link::On);
        assert_eq!(app.battery_advice(), None, "not measured yet");
        // a confirmation is asked: the worker measures (the simulated adapter reads 12.6 V)
        app.ask_battery();
        assert_eq!(app.battery_now, None);
        until(&mut app, "the battery", |a| a.battery_now.is_some());
        assert_eq!(app.battery_now, Some(12.6));
        assert_eq!(app.battery_advice(), None, "nothing to say at 12.6 V");
        app.battery_now = Some(12.2);
        let said = app.battery_advice().expect("advice at 12.2 V");
        assert!(
            said.contains("12.2 V") && said.contains("a charger on the battery is safer"),
            "{said}"
        );
        app.battery_now = Some(11.9);
        assert_eq!(
            app.battery_advice(),
            None,
            "the refusal is the write's to say"
        );
        drop(app);
        worker.join().unwrap();
        drop(home);
    }

    /// ICA-144 in the window, on the simulated vehicle: the Tasks page is a Tuning page; Read my ECU's identity and Before
    /// and after a flash run through the worker (reads only) and say what they found.
    #[test]
    fn the_definition_free_tasks_run_against_the_simulator() {
        let home = TestHome::new("tasks-home");
        let (mut app, worker) = window();
        until(&mut app, "the connection at start", |a| a.link == Link::On);
        assert!(!levels::Levels::default().allows(need(Page::Tasks)));
        assert!(levels::Levels {
            advanced: true,
            tuning: true,
            ..Default::default()
        }
        .allows(need(Page::Tasks)));
        let _ = app
            .tx
            .send(Cmd::Task(icarus_core::tasks::TaskKind::ReadIdentity));
        until(&mut app, "the identity", |a| a.tasks.said.is_some());
        let (kind, lines) = app.tasks.said.take().unwrap();
        assert_eq!(kind, icarus_core::tasks::TaskKind::ReadIdentity);
        assert!(
            lines.iter().any(|l| l.contains("ICARUS-SIM-CAL01")),
            "{lines:?}"
        );
        let _ = app
            .tx
            .send(Cmd::Task(icarus_core::tasks::TaskKind::BeforeAfterFlash));
        until(&mut app, "the flash report", |a| a.tasks.said.is_some());
        let (_, lines) = app.tasks.said.take().unwrap();
        let said = lines.join(
            "
",
        );
        assert!(said.contains("battery level and steadiness"), "{said}");
        assert!(said.contains("pass    calibration ID and CVN"), "{said}");
        assert!(said.contains("permits nothing"), "{said}");
        drop(app);
        worker.join().unwrap();
        drop(home);
    }
}

/// ICA-233 in the window: which adapter it connects to when the one it starts with is not there, the adapter list, an
/// adapter plugged in and out, the recording lock, and the connection log. On a made-up computer (`scout::made_up::Desk`)
/// and a worker whose adapters are simulated vehicles: no test looks at this computer's USB or Bluetooth.
#[cfg(test)]
mod adapter_choice {
    use super::*;
    use autoconn::Candidate;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant};

    /// The remembered Bluetooth adapter, powered off (it answers once `OFF_BT_ON` is set).
    const OFF_BT: &str = "bt:AA:BB:CC:DD:EE:01";
    /// Another paired Bluetooth adapter, which answers.
    const ON_BT: &str = "bt:AA:BB:CC:DD:EE:02";
    const EX: &str = "/dev/ttyUSB0@115200";
    const SECOND_USB: &str = "/dev/ttyUSB1@115200";
    /// A USB adapter another program holds.
    const HELD: &str = "/dev/ttyUSB2@115200";
    /// Two USB adapters that name themselves OBD adapters and never answer.
    const DEAD_A: &str = "/dev/ttyUSB3@115200";
    const DEAD_B: &str = "/dev/ttyUSB4@115200";
    /// A remembered USB adapter, unplugged until `REM_ON` is set.
    const REM: &str = "/dev/ttyUSB5@115200";
    /// A bare USB-serial chip (a made-up microcontroller board): it must never be opened by itself.
    const CHIP: &str = "/dev/ttyUSB6@38400";
    /// A Linux CAN interface (ICA-67): opened only when picked.
    const CAN: &str = "can:vcan0";

    /// Whether the remembered Bluetooth adapter answers now (the window tests run one at a time, `TestHome`).
    static OFF_BT_ON: AtomicBool = AtomicBool::new(false);
    /// Whether the remembered USB adapter is plugged in.
    static REM_ON: AtomicBool = AtomicBool::new(false);
    /// Whether the bare chip was ever opened.
    static CHIP_OPENED: AtomicBool = AtomicBool::new(false);
    /// More adapters that answer, by device (a test's own ports in its temporary folder), and every adapter tried.
    static ANSWERING: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    static TRIED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

    /// The made-up adapters: the USB ones and the Bluetooth one that answers are simulated vehicles (the second USB one
    /// another vehicle), the one held is refused as `port::open_serial` refuses one in use, the dead ones and the
    /// remembered Bluetooth one (until it is switched on) do not answer.
    fn adapters(spec: &str) -> Result<icarus_obd::elm::Elm, String> {
        TRIED.lock().unwrap().push(spec.to_string());
        if ANSWERING
            .lock()
            .unwrap()
            .iter()
            .any(|a| autoconn::same_device(a, spec))
        {
            return icarus_obd::elm::Elm::connect(Box::new(icarus_obd::sim::SimCar::engine_off()))
                .map_err(|e| e.to_string());
        }
        let car = match spec {
            EX | ON_BT | CAN | "sim" => icarus_obd::sim::SimCar::engine_off(),
            OFF_BT if OFF_BT_ON.load(Ordering::SeqCst) => icarus_obd::sim::SimCar::engine_off(),
            REM if REM_ON.load(Ordering::SeqCst) => icarus_obd::sim::SimCar::engine_off(),
            SECOND_USB => icarus_obd::sim::SimCar::engine_off().with_vin(worker::tests::OTHER),
            HELD => {
                return Err(format!(
                    "{spec}: another program has /dev/ttyUSB2 open (icarus, process 4242): one program at a time \
                     speaks to an adapter, so close that one first"
                ))
            }
            CHIP => {
                CHIP_OPENED.store(true, Ordering::SeqCst);
                return Err(format!("{spec}: no answer"));
            }
            s => return Err(format!("{s}: Bluetooth connect failed (Host is down)")),
        };
        icarus_obd::elm::Elm::connect(Box::new(car)).map_err(|e| e.to_string())
    }

    fn usb(spec: &str, name: &str) -> Candidate {
        let port = spec.split('@').next().unwrap_or(spec);
        Candidate {
            spec: spec.into(),
            label: format!("{name} on {}", port.rsplit('/').next().unwrap_or(port)),
            sure: autoconn::obd_name(name),
            port: Some(port.into()),
        }
    }

    fn bt(spec: &str) -> Candidate {
        Candidate {
            spec: spec.into(),
            label: format!("OBDLink MX+ {} (Bluetooth)", &spec[18..]),
            sure: true,
            port: None,
        }
    }

    /// The window starting with `remembered` as the adapter remembered, on the made-up computer `desk`.
    fn window(remembered: &str, desk: &scout::made_up::Desk) -> (App, TestWorker) {
        window_answering(remembered, desk, &[])
    }

    /// `window`, with `answering` (a test's own ports) answering as well.
    fn window_answering(
        remembered: &str,
        desk: &scout::made_up::Desk,
        answering: &[String],
    ) -> (App, TestWorker) {
        window_chosen(remembered, remembered_adapter(remembered), desk, answering)
    }

    /// `window_answering`, started on `chosen` (an adapter named with --adapter, say), `remembered` the file's.
    fn window_chosen(
        remembered: &str,
        chosen: autoconn::Chosen,
        desk: &scout::made_up::Desk,
        answering: &[String],
    ) -> (App, TestWorker) {
        OFF_BT_ON.store(false, Ordering::SeqCst);
        REM_ON.store(false, Ordering::SeqCst);
        CHIP_OPENED.store(false, Ordering::SeqCst);
        *ANSWERING.lock().unwrap() = answering.to_vec();
        TRIED.lock().unwrap().clear();
        autoconn::remember(remembered);
        let (tx, wrx) = channel();
        let (wtx, rx) = channel();
        let worker = TestWorker::start(tx.clone(), move || {
            worker::run_with(
                wrx,
                wtx,
                icarus_obd::fence::Fence::default,
                || {},
                &adapters,
                &icarus_obd::lock::session_allows_changes,
            )
        });
        let (_later, handed) = channel();
        let app = App::wired(
            &egui::Context::default(),
            Start::default(),
            Wires {
                tx,
                rx,
                handed,
                chosen,
                scout: scout_on(desk),
                gate: gate_on(desk),
            },
        );
        (app, worker)
    }

    /// The worker's events, the scout's sights and what is due taken as the window takes them each frame, until `ok`;
    /// panics after 30 s. A switch waiting out `SWITCH_WAIT` is moved on rather than waited for (the window's timers run
    /// on the computer's clock, as the rest of the window does; moving the deadline keeps the tests from waiting on it,
    /// and none asserts a duration).
    fn until(app: &mut App, what: &str, ok: impl Fn(&App) -> bool) {
        let end = Instant::now() + Duration::from_secs(30);
        loop {
            app.events();
            app.sights();
            if let Some(p) = app.pending_switch.as_mut() {
                p.2 = Instant::now() - autoconn::SWITCH_WAIT;
            }
            app.tick();
            if ok(app) {
                return;
            }
            assert!(Instant::now() < end, "no {what}: {}", app.status);
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn connected_to(app: &App, spec: &str) -> bool {
        app.link == Link::On && app.adapter == spec
    }

    fn log(home: &TestHome) -> String {
        std::fs::read_to_string(home.dir.join("state/icarus/connections.log")).unwrap_or_default()
    }

    fn end(app: App, worker: TestWorker, home: TestHome) {
        drop(app);
        worker.join().unwrap();
        drop(home);
    }

    /// The owner's case: the remembered Bluetooth adapter is off and an OBDLink EX is plugged in. The window connects to
    /// the EX by itself after a moment and says which and why; the EX is for this session only (the remembered adapter,
    /// which the icarus-record service reads, stays the MX+), and the connection log holds both attempts.
    #[test]
    fn a_remembered_adapter_that_is_off_gives_way_to_the_one_plugged_in() {
        let home = TestHome::new("ica233-fallback");
        let desk = scout::made_up::Desk::default();
        desk.usb.lock().unwrap().push(usb(EX, "OBDLink EX"));
        let (mut app, worker) = window(OFF_BT, &desk);
        until(&mut app, "the EX", |a| connected_to(a, EX));
        assert_eq!(
            autoconn::remembered().as_deref(),
            Some(OFF_BT),
            "the one taken in its place is not remembered"
        );
        let log = log(&home);
        let lines: Vec<&str> = log.lines().collect();
        assert!(
            lines[0].ends_with(&format!("try {OFF_BT}: at start")),
            "{log}"
        );
        assert!(
            lines[1].contains(&format!("failed {OFF_BT}: ")) && lines[1].contains("Host is down"),
            "{log}"
        );
        assert!(
            lines[2].contains(&format!("try {EX}: {OFF_BT} did not answer"))
                && lines[2]
                    .contains("One adapter is plugged in: connecting to OBDLink EX on ttyUSB0"),
            "{log}"
        );
        assert!(lines[3].contains(&format!("connected {EX}: ")), "{log}");
        assert_eq!(lines.len(), 4, "{log}");
        end(app, worker, home);
    }

    /// The review's blocker: a bare USB-serial chip (no OBD adapter in its name) is listed but never opened by itself,
    /// neither in place of the remembered adapter nor when it is plugged in; picked, it is opened.
    #[test]
    fn a_bare_chip_is_opened_only_when_picked() {
        let home = TestHome::new("ica233-chip");
        let desk = scout::made_up::Desk::default();
        desk.usb
            .lock()
            .unwrap()
            .push(usb(CHIP, "CP2102 USB to UART Bridge Controller"));
        let (mut app, worker) = window(OFF_BT, &desk);
        until(&mut app, "the words for nothing to take", |a| {
            a.usb_looked && a.status.starts_with("Waiting for the adapter: ")
        });
        assert!(
            app.status
                .contains("does not name itself an OBD adapter is plugged in"),
            "{}",
            app.status
        );
        // plugged in while waiting: said, not opened
        desk.usb
            .lock()
            .unwrap()
            .push(usb("/dev/ttyUSB7@38400", "FT232R USB UART"));
        until(&mut app, "the plug noticed", |a| {
            a.status
                .starts_with("Plugged in: FT232R USB UART on ttyUSB7")
        });
        assert!(
            !CHIP_OPENED.load(Ordering::SeqCst),
            "never opened by itself"
        );
        assert!(app
            .adapter_entries()
            .iter()
            .any(|e| e.0 == CHIP && e.1.contains("opened only when picked")));
        app.pick_adapter(CHIP.into());
        until(&mut app, "the pick tried", |a| {
            CHIP_OPENED.load(Ordering::SeqCst) && a.trying.is_none()
        });
        end(app, worker, home);
    }

    /// The review: an adapter I named or picked is never replaced by one plugged in; the window says it is there.
    #[test]
    fn an_adapter_picked_is_not_replaced_by_one_plugged_in() {
        let home = TestHome::new("ica233-picked");
        let desk = scout::made_up::Desk::default();
        let (mut app, worker) = window(OFF_BT, &desk);
        until(&mut app, "the first look", |a| {
            a.usb_looked && a.trying.is_none()
        });
        app.pick_adapter(OFF_BT.into());
        until(&mut app, "the pick's failure", |a| {
            a.trying.is_none() && a.status.starts_with("Waiting for the adapter (")
        });
        desk.usb.lock().unwrap().push(usb(EX, "OBDLink EX"));
        until(&mut app, "the plug said", |a| {
            a.status
                .starts_with("OBDLink EX on ttyUSB0 was plugged in: pick it in the adapter list")
        });
        assert_eq!(app.adapter, OFF_BT);
        assert!(app.pending_switch.is_none() && !log(&home).contains(&format!("try {EX}")));
        end(app, worker, home);
    }

    /// The review: two adapters that do not answer never take turns. The one the round starts with is tried, the other
    /// once after a moment, then only the first again (after RETRY, here moved on by the test), never the other.
    #[test]
    fn two_adapters_that_do_not_answer_do_not_take_turns() {
        let home = TestHome::new("ica233-dead");
        let desk = scout::made_up::Desk::default();
        desk.usb
            .lock()
            .unwrap()
            .extend([usb(DEAD_A, "OBDLink EX"), usb(DEAD_B, "OBDLink SX")]);
        let (mut app, worker) = window(DEAD_A, &desk);
        until(&mut app, "the other tried and given up", |a| {
            a.tried.iter().any(|t| t == DEAD_B) && a.trying.is_none()
        });
        assert_eq!(app.adapter, DEAD_A, "back to the one the round starts with");
        assert!(
            app.status.contains("did not answer either"),
            "{}",
            app.status
        );
        // RETRY later: the first again, and not the other
        for _ in 0..2 {
            app.last_try = Instant::now() - autoconn::RETRY;
            until(&mut app, "the try again", |a| a.trying.is_some());
            until(&mut app, "its failure", |a| {
                a.trying.is_none() && a.pending_switch.is_none()
            });
            assert_eq!(app.adapter, DEAD_A);
        }
        let log = log(&home);
        assert_eq!(
            log.lines()
                .filter(|l| l.contains(&format!("try {DEAD_B}")))
                .count(),
            1,
            "{log}"
        );
        assert!(
            log.contains(" times)"),
            "the same failure again is counted: {log}"
        );
        end(app, worker, home);
    }

    /// The review: when the remembered adapter is plugged in again, the window goes back to it from the one taken in
    /// its place; a Bluetooth one that answers again likewise.
    #[test]
    fn the_window_goes_back_to_the_remembered_adapter() {
        let home = TestHome::new("ica233-back");
        let desk = scout::made_up::Desk::default();
        desk.usb.lock().unwrap().push(usb(SECOND_USB, "OBDLink SX"));
        let (mut app, worker) = window(REM, &desk);
        until(&mut app, "the one taken in place", |a| {
            connected_to(a, SECOND_USB)
        });
        assert_eq!(autoconn::remembered().as_deref(), Some(REM));
        REM_ON.store(true, Ordering::SeqCst);
        desk.usb.lock().unwrap().push(usb(REM, "OBDLink EX"));
        until(&mut app, "back on the remembered one", |a| {
            connected_to(a, REM)
                && a.info
                    .as_ref()
                    .and_then(|i| i.vin.as_deref())
                    .is_some_and(|v| v == icarus_obd::sim::VIN)
        });
        assert!(log(&home).contains(&format!(
            "the remembered adapter is plugged in again: going back to {REM}"
        )));
        end(app, worker, home);
        // Bluetooth: the remembered one answers again
        let home = TestHome::new("ica233-back-bt");
        let desk = scout::made_up::Desk::default();
        desk.usb.lock().unwrap().push(usb(EX, "OBDLink EX"));
        let (mut app, worker) = window(OFF_BT, &desk);
        until(&mut app, "the EX", |a| connected_to(a, EX));
        OFF_BT_ON.store(true, Ordering::SeqCst);
        desk.answering.lock().unwrap().push(OFF_BT.into());
        app.back_probed_at = None;
        until(&mut app, "back on the MX+", |a| connected_to(a, OFF_BT));
        assert_eq!(autoconn::remembered().as_deref(), Some(OFF_BT));
        end(app, worker, home);
    }

    /// Two plugged in: offered, not picked. One picked in the adapter list connects and is kept; another picked while
    /// connected ends that connection first.
    #[test]
    fn several_plugged_in_are_offered_and_the_one_picked_connects() {
        let home = TestHome::new("ica233-choose");
        let desk = scout::made_up::Desk::default();
        desk.usb
            .lock()
            .unwrap()
            .extend([usb(EX, "OBDLink EX"), usb(SECOND_USB, "OBDLink SX")]);
        let (mut app, worker) = window(OFF_BT, &desk);
        until(&mut app, "the choice", |a| {
            a.link == Link::Off && a.status.contains("2 adapters are plugged in")
        });
        assert!(
            app.status.contains("choose one in the adapter list"),
            "{}",
            app.status
        );
        assert_eq!(app.adapter, OFF_BT, "none picked for me");
        let entries = app.adapter_entries();
        let specs: Vec<&str> = entries.iter().map(|e| e.0.as_str()).collect();
        assert_eq!(specs, [EX, SECOND_USB, OFF_BT], "{entries:?}");
        assert!(entries[2].1.ends_with("(remembered)"));
        app.pick_adapter(SECOND_USB.into());
        until(&mut app, "the one picked", |a| connected_to(a, SECOND_USB));
        assert_eq!(
            app.info.as_ref().and_then(|i| i.vin.as_deref()),
            Some(worker::tests::OTHER)
        );
        assert_eq!(autoconn::remembered().as_deref(), Some(SECOND_USB));
        let first = app.info.as_ref().unwrap().connection.number;
        app.pick_adapter(EX.into());
        until(&mut app, "the other one picked", |a| {
            connected_to(a, EX) && a.info.as_ref().is_some_and(|i| i.connection.number > first)
        });
        assert_eq!(autoconn::remembered().as_deref(), Some(EX));
        end(app, worker, home);
    }

    /// Nothing there: said with what was tried. An adapter plugged in then is connected to; unplugged, its connection
    /// ends and that is said.
    #[test]
    fn plugging_in_and_out_is_noticed() {
        let home = TestHome::new("ica233-plug");
        let desk = scout::made_up::Desk::default();
        let (mut app, worker) = window(OFF_BT, &desk);
        until(&mut app, "the words for nothing there", |a| {
            a.usb_looked && a.status.starts_with("Waiting for the adapter: ")
        });
        assert!(
            app.status
                .contains("no other Bluetooth OBD adapter is paired"),
            "{}",
            app.status
        );
        desk.usb.lock().unwrap().push(usb(EX, "OBDLink EX"));
        until(&mut app, "the EX plugged in", |a| connected_to(a, EX));
        desk.usb.lock().unwrap().clear();
        until(&mut app, "the EX unplugged", |a| {
            a.link == Link::Off && a.status.contains("was unplugged")
        });
        assert!(log(&home).contains(&format!("unplugged {EX}")));
        assert_eq!(
            app.adapter, OFF_BT,
            "the round starts with the remembered one again"
        );
        end(app, worker, home);
    }

    /// A paired Bluetooth adapter counts only once it answers: the remembered one off, the other paired one asked and
    /// taken; the answers are in the log.
    #[test]
    fn a_paired_adapter_that_answers_is_taken() {
        let home = TestHome::new("ica233-probe");
        let desk = scout::made_up::Desk::default();
        desk.paired.lock().unwrap().extend([bt(OFF_BT), bt(ON_BT)]);
        desk.answering.lock().unwrap().push(ON_BT.into());
        let (mut app, worker) = window(OFF_BT, &desk);
        // the probe needs the paired list, which comes after the scout's first look; when the remembered adapter failed
        // before that, it is tried again (as the window does every 10 s) once the list is in
        until(&mut app, "the first look", |a| {
            a.usb_looked && !a.seen_paired.is_empty() && a.trying.is_none()
        });
        if app.link == Link::Off && app.probing.is_none() && app.pending_switch.is_none() {
            app.connect_to(AGAIN, false);
        }
        until(&mut app, "the paired one that answers", |a| {
            connected_to(a, ON_BT)
        });
        let log = log(&home);
        assert!(log.contains(&format!("asked {ON_BT}: it answers")), "{log}");
        assert!(log.contains("answered: connecting to it instead"), "{log}");
        end(app, worker, home);
    }

    /// The review: an adapter picked while the paired adapters are being asked waits for the answer, then connects,
    /// rather than meet the question on the adapter.
    #[test]
    fn a_pick_waits_for_a_probe_in_flight() {
        let home = TestHome::new("ica233-pick-probe");
        let desk = scout::made_up::Desk::default();
        desk.paired.lock().unwrap().extend([bt(OFF_BT), bt(ON_BT)]);
        desk.usb
            .lock()
            .unwrap()
            .push(usb(CHIP, "CP2102 USB to UART"));
        let gate = desk.slow_reach.lock().unwrap();
        let (mut app, worker) = window(OFF_BT, &desk);
        until(&mut app, "the first look", |a| {
            a.usb_looked && !a.seen_paired.is_empty() && a.trying.is_none()
        });
        if app.probing.is_none() {
            app.connect_to(AGAIN, false);
        }
        until(&mut app, "the probe out", |a| a.probing.is_some());
        app.pick_adapter(ON_BT.into());
        assert!(
            app.status
                .contains("once the Bluetooth adapters being asked have answered")
                && app.trying.is_none(),
            "{}",
            app.status
        );
        drop(gate);
        until(&mut app, "the pick connected", |a| connected_to(a, ON_BT));
        end(app, worker, home);
    }

    /// One program per adapter: the remembered adapter held by another program is said to be in use, and the window
    /// takes no other adapter in its place.
    #[test]
    fn an_adapter_in_use_is_said_and_not_replaced() {
        let home = TestHome::new("ica233-held");
        let desk = scout::made_up::Desk::default();
        desk.usb
            .lock()
            .unwrap()
            .extend([usb(HELD, "OBDLink EX"), usb(EX, "OBDLink SX")]);
        let (mut app, worker) = window(HELD, &desk);
        until(&mut app, "the in-use words after the first look", |a| {
            a.usb_looked && a.trying.is_none() && a.status.starts_with("The adapter is in use")
        });
        app.events();
        app.sights();
        assert_eq!(app.adapter, HELD, "no other adapter taken in its place");
        assert!(app.link == Link::Off && app.trying.is_none() && app.pending_switch.is_none());
        assert!(!log(&home).contains(&format!("try {EX}")));
        end(app, worker, home);
    }

    /// The second review's lock: the window never takes the recording lock, so connected to the simulated vehicle it does
    /// not keep `icarus record` from recording; while a recording holds it, the window connects to no real adapter by
    /// itself (it says why) and refuses one picked (before the connection open now is ended, and without remembering
    /// it), a stand-in still connects; once the recording ends the window connects.
    #[test]
    fn a_recording_in_the_background_keeps_the_window_off_real_adapters() {
        let home = TestHome::new("ica233-reclock");
        let lock = icarus_obd::reclock::path().unwrap();
        assert!(lock.starts_with(&home.dir), "the test's own state folder");
        let desk = scout::made_up::Desk::default();
        desk.usb.lock().unwrap().push(usb(EX, "OBDLink EX"));
        // on the simulator: a recording takes the lock all the same
        let (mut app, worker) = window(OFF_BT, &desk);
        until(&mut app, "the first try over", |a| {
            a.usb_looked && a.trying.is_none() && a.pending_switch.is_none()
        });
        app.pick_adapter("sim".into());
        until(&mut app, "the simulator", |a| connected_to(a, "sim"));
        let recording = icarus_obd::reclock::take_in(&lock).expect("the window holds no lock");
        // a real adapter picked: refused, the simulator kept, nothing remembered
        app.pick_adapter(EX.into());
        assert!(
            app.error.as_deref().is_some_and(|e| e.starts_with(&format!(
                "Not connected to {EX}: A drive is being recorded in the background (icarus record)"
            ))),
            "{:?}",
            app.error
        );
        assert!(connected_to(&app, "sim"));
        assert_eq!(autoconn::remembered().as_deref(), Some(OFF_BT));
        end(app, worker, home);
        // starting while it is held: no real adapter by itself, said once in plain words
        let home = TestHome::new("ica233-reclock-start");
        let recording_here =
            icarus_obd::reclock::take_in(&icarus_obd::reclock::path().unwrap()).unwrap();
        drop(recording);
        let (mut app, worker) = window(EX, &desk);
        assert_eq!(
            app.status,
            "A drive is being recorded in the background (icarus record): the window connects when it ends."
        );
        assert!(app.link == Link::Off && app.trying.is_none());
        drop(recording_here);
        app.last_try = Instant::now() - autoconn::RETRY;
        until(&mut app, "the connection once it ended", |a| {
            connected_to(a, EX)
        });
        end(app, worker, home);
    }

    /// The second review: a port the remembered adapter was on, with a bare USB-serial chip there now (a made-up
    /// microcontroller board took it while the adapter was unplugged), is not opened by itself: not at start, not on the
    /// tries again, and not as "the remembered adapter is back" while the window is on another one.
    #[test]
    fn a_remembered_port_with_a_bare_chip_now_is_not_opened() {
        let home = TestHome::new("ica233-port-chip");
        let desk = scout::made_up::Desk::default();
        desk.usb
            .lock()
            .unwrap()
            .push(usb(CHIP, "CP2102 USB to UART Bridge Controller"));
        let (mut app, worker) = window(CHIP, &desk);
        assert!(
            app.status
                .starts_with("Not opened by itself: /dev/ttyUSB6@38400 is now CP2102"),
            "{}",
            app.status
        );
        app.last_try = Instant::now() - autoconn::RETRY;
        until(&mut app, "the try again refused", |a| {
            a.last_try.elapsed() < autoconn::RETRY && a.usb_looked
        });
        assert!(
            !CHIP_OPENED.load(Ordering::SeqCst),
            "never opened by itself"
        );
        end(app, worker, home);
        // on another adapter, a bare chip at the remembered port is no "remembered adapter back"
        let home = TestHome::new("ica233-port-chip-back");
        let desk = scout::made_up::Desk::default();
        desk.usb.lock().unwrap().push(usb(SECOND_USB, "OBDLink SX"));
        let (mut app, worker) = window(REM, &desk);
        until(&mut app, "the one taken in place", |a| {
            connected_to(a, SECOND_USB)
        });
        desk.usb
            .lock()
            .unwrap()
            .push(usb(REM, "CP2102 USB to UART Bridge Controller"));
        until(&mut app, "the chip seen", |a| a.seen_usb.len() == 2);
        app.events();
        app.sights();
        app.tick();
        assert!(connected_to(&app, SECOND_USB), "the working adapter kept");
        assert!(!log(&home).contains("going back"));
        end(app, worker, home);
    }

    /// ICA-67: a Linux CAN interface the scout sees (under /sys/class/net, made up here) is offered in the adapter list,
    /// marked as opened only when picked, and never opened by itself: not at start though it is the remembered adapter
    /// (written by hand, say), and not on the tries again. Picking it connects, and it is not kept for next time.
    #[test]
    fn a_can_interface_is_opened_only_when_picked() {
        let home = TestHome::new("ica67-can-pick");
        let desk = scout::made_up::Desk::default();
        desk.can.lock().unwrap().extend(autoconn::can_candidates(&[
            icarus_obd::devices::CanInterface {
                name: "vcan0".into(),
                up: true,
                device: false,
            },
        ]));
        let (mut app, worker) = window(CAN, &desk);
        assert!(
            app.status
                .starts_with("Not opened by itself: can:vcan0 is a CAN interface"),
            "{}",
            app.status
        );
        until(&mut app, "the CAN interface seen", |a| {
            a.usb_looked && !a.seen_can.is_empty()
        });
        app.last_try = Instant::now() - autoconn::RETRY;
        until(&mut app, "the try again refused", |a| {
            a.last_try.elapsed() < autoconn::RETRY
        });
        assert_eq!(tried(CAN), 0, "never opened by itself");
        let entry = app
            .adapter_entries()
            .into_iter()
            .find(|e| e.0 == CAN)
            .expect("offered");
        assert!(
            entry.1.contains("CAN interface vcan0") && entry.1.contains("opened only when picked"),
            "{entry:?}"
        );
        app.pick_adapter(CAN.into());
        until(&mut app, "the CAN interface connected", |a| {
            connected_to(a, CAN)
        });
        assert_eq!(tried(CAN), 1);
        assert_eq!(app.to_remember(CAN), None, "this session's only");
        end(app, worker, home);
    }

    /// ICA-234: the GPS source and "with GPS positions" are kept and a window opened later starts with them; the GPS
    /// source's port is never offered or taken as an OBD adapter, also when it is named through a symlink.
    #[test]
    #[cfg(unix)]
    fn the_gps_setting_is_kept_and_its_port_is_no_adapter() {
        let home = TestHome::new("ica234-gps");
        let port = home.dir.join("ttyUSB9");
        std::fs::write(&port, "").unwrap();
        let by_id = home.dir.join("usb-made-up-gps-if00-port0");
        std::os::unix::fs::symlink(&port, &by_id).unwrap();
        let gps_cable = format!("{}@38400", port.display());
        let desk = scout::made_up::Desk::default();
        desk.usb.lock().unwrap().extend([
            usb(EX, "OBDLink EX"),
            usb(SECOND_USB, "OBDLink SX"),
            Candidate {
                spec: gps_cable.clone(),
                label: "a made-up GPS".into(),
                sure: false,
                port: Some(gps_cable.clone()),
            },
        ]);
        let (mut app, worker) = window(HELD, &desk);
        until(&mut app, "the first look", |a| a.usb_looked);
        app.gps_src = "/dev/ttyUSB1".into();
        app.record_gps = true;
        app.save_gps();
        assert!(app.error.is_none(), "{:?}", app.error);
        let kept = icarus_obd::recsettings::RecSettings::load().unwrap();
        assert_eq!(kept.recording_gps().as_deref(), Some("/dev/ttyUSB1"));
        let specs: Vec<String> = app.adapter_entries().into_iter().map(|e| e.0).collect();
        assert!(
            specs.contains(&EX.to_string()) && !specs.contains(&SECOND_USB.to_string()),
            "{specs:?}"
        );
        // the GPS named by a symlink: its port, as the scout sees it, is no adapter either
        app.gps_src = by_id.display().to_string();
        let specs: Vec<String> = app.adapter_entries().into_iter().map(|e| e.0).collect();
        assert!(!specs.contains(&gps_cable), "{specs:?}");
        drop(app);
        worker.join().unwrap();
        let (again, worker) = window(HELD, &desk);
        assert_eq!(
            (again.gps_src.as_str(), again.record_gps),
            ("/dev/ttyUSB1", true)
        );
        end(again, worker, home);
    }

    /// The review: a GPS given for one run (`--gps`) is used and never kept, ticking "with GPS positions" included; in
    /// a guest session nothing of the GPS choice is kept.
    #[test]
    fn a_gps_for_this_run_or_a_guests_is_not_kept() {
        let home = TestHome::new("ica234-gps-run");
        let desk = scout::made_up::Desk::default();
        let (mut app, worker) = window(HELD, &desk);
        app.gps_src = "/dev/ttyACM9".into();
        app.gps_run = true;
        app.record_gps = true;
        app.save_gps();
        let kept = icarus_obd::recsettings::RecSettings::load().unwrap();
        assert_eq!((kept.gps.source.as_str(), kept.gps.record), ("", true));
        icarus_obd::guest::switch(true);
        app.gps_run = false;
        app.gps_src = "/dev/ttyACM8".into();
        app.save_gps();
        icarus_obd::guest::switch(false);
        assert!(app
            .status
            .starts_with("Guest session: the GPS choice holds for this session only"));
        assert_eq!(
            icarus_obd::recsettings::RecSettings::load()
                .unwrap()
                .gps
                .source,
            ""
        );
        end(app, worker, home);
    }

    /// Watch lists in the window: the list picked on Live data is the one the recording watches (the simulated vehicle's
    /// transmission fluid temperature for "hills", which rides in the request the gear is read with), said in its lines,
    /// and an entry the vehicle's set does not have is named, not dropped; the recording also says it has no GPS.
    #[test]
    fn a_recording_watches_the_list_picked() {
        let home = TestHome::new("watch-lists");
        let desk = scout::made_up::Desk::default();
        desk.usb.lock().unwrap().push(usb(EX, "OBDLink EX"));
        let (mut app, worker) = window(EX, &desk);
        until(&mut app, "the connection", |a| connected_to(a, EX));
        app.record_list = icarus_obd::recsettings::HILLS.into();
        app.start_recording();
        until(&mut app, "the watched values said", |a| {
            a.recording.as_ref().is_some_and(|r| {
                r.said
                    .iter()
                    .any(|l| l.contains("transmission fluid temperature"))
                    && r.said.iter().any(|l| l.starts_with("GPS: "))
            })
        });
        let said = app.recording.as_ref().unwrap().said.clone();
        assert_eq!(said[0], "Watch list: hills.", "{said:?}");
        assert!(
            said.iter()
                .any(|l| l.contains("\"all cylinders misfire count\"")),
            "an entry the set does not have is named: {said:?}"
        );
        assert!(
            said.iter().any(|l| l.starts_with("GPS: none chosen")),
            "{said:?}"
        );
        app.stop_recording();
        until(&mut app, "the recording's end", |a| a.recording.is_none());
        end(app, worker, home);
    }

    #[cfg(unix)]
    /// A port and a link to it (as udev's `/dev/serial/by-id/...` is), both in the test's own home.
    fn port_and_link(home: &TestHome, port: &str, link: &str) -> (String, String) {
        let p = home.dir.join(port);
        std::fs::write(&p, "").unwrap();
        let l = home.dir.join(link);
        std::os::unix::fs::symlink(&p, &l).unwrap();
        (p.display().to_string(), l.display().to_string())
    }

    fn tried(spec: &str) -> usize {
        TRIED.lock().unwrap().iter().filter(|t| *t == spec).count()
    }

    /// ICA-314: the list of pages closes up in a low window, within what can be pressed, and is no larger in a high one.
    #[test]
    fn the_pages_fit_the_window() {
        assert_eq!(page_row(2000.0, 14, 6.0), 34.0);
        let low = page_row(510.0, 14, 6.0);
        assert!(14.0 * (low + 6.0) <= 510.1, "{low}");
        assert_eq!(page_row(100.0, 14, 6.0), 26.0);
        assert_eq!(page_row(-20.0, 0, 6.0), 26.0);
    }

    /// The third review's regression: a listen-only device is never talked through by its link. Its listen entry by
    /// port and its candidate by link: not offered, and the worker refuses a connection to it with nothing opened; the
    /// reverse (an entry by link, an adapter by port) the same.
    #[cfg(unix)]
    #[test]
    fn a_listen_only_device_is_not_talked_through_by_its_link() {
        let home = TestHome::new("ica233-listen-link");
        let (port, link) = port_and_link(&home, "ttyUSB0", "usb-made-up-OBDLink_EX-if00-port0");
        let (by_port, by_id) = (format!("{port}@115200"), format!("{link}@115200"));
        for (listen, adapter) in [(&by_port, &by_id), (&link, &by_port)] {
            let mut roles = devices::Roles::default();
            roles.set_listen(listen, true);
            roles.save().unwrap();
            let desk = scout::made_up::Desk::default();
            desk.usb.lock().unwrap().push(usb(adapter, "OBDLink EX"));
            let (mut app, worker) = window_answering(OFF_BT, &desk, std::slice::from_ref(adapter));
            until(&mut app, "the first look", |a| {
                a.usb_looked && a.trying.is_none() && a.pending_switch.is_none()
            });
            assert!(
                !app.adapter_entries().iter().any(|e| e.0 == *adapter),
                "not offered: {:?}",
                app.adapter_entries()
            );
            assert!(app.talkable(&app.seen_usb).is_empty());
            // asked of the worker directly: refused before the adapter is opened
            app.user_off = true;
            let _ = app.tx.send(Cmd::Connect(adapter.clone()));
            until(&mut app, "the refusal", |a| a.error.is_some());
            assert!(
                app.error.as_deref().unwrap().contains("set to listen only"),
                "{:?}",
                app.error
            );
            assert_eq!(tried(adapter), 0, "never opened");
            drop(app);
            worker.join().unwrap();
        }
        drop(home);
    }

    /// The third review: an adapter held from memory is asked of the gate when a button connects it too ("Scan my
    /// vehicle", Connect with the field as remembered), and told how to open it anyway; one I typed is opened when I
    /// ask, and on the tries again only while the device seen when I typed it is still at the port.
    #[cfg(unix)]
    #[test]
    fn a_remembered_port_is_gated_on_a_button_and_a_typed_one_while_its_device_stays() {
        let home = TestHome::new("ica233-button");
        let desk = scout::made_up::Desk::default();
        desk.usb
            .lock()
            .unwrap()
            .push(usb(CHIP, "CP2102 USB to UART Bridge Controller"));
        let (mut app, worker) = window(CHIP, &desk);
        until(&mut app, "the first look", |a| a.usb_looked);
        app.error = None;
        app.connect_to("Scan my vehicle pressed", true);
        assert!(
            app.error
                .as_deref()
                .is_some_and(|e| e.ends_with("Pick it in the adapter list to open it anyway.")),
            "{:?}",
            app.error
        );
        app.error = None;
        app.connect_with_bench_make();
        assert!(app.error.is_some(), "Connect with the field as remembered");
        assert!(!CHIP_OPENED.load(Ordering::SeqCst));
        end(app, worker, home);
        // typed: opened when asked and on the tries again while the same device is there; not once another is
        let home = TestHome::new("ica233-typed");
        let (port, link_a) = port_and_link(&home, "ttyUSB8", "usb-made-up-board-A-if00-port0");
        let typed = format!("{port}@38400");
        let desk = scout::made_up::Desk::default();
        desk.usb
            .lock()
            .unwrap()
            .push(usb(&format!("{link_a}@38400"), "made-up board A"));
        let (mut app, worker) = window(OFF_BT, &desk);
        until(&mut app, "the first look", |a| {
            a.usb_looked && a.trying.is_none() && a.pending_switch.is_none()
        });
        app.adapter = typed.clone();
        app.field_typed = true;
        app.named = true;
        app.auto = true;
        app.connect_with_bench_make();
        until(&mut app, "the typed one tried", |a| {
            a.trying.is_none() && tried(&typed) == 1
        });
        app.last_try = Instant::now() - autoconn::RETRY;
        until(&mut app, "tried again, the same device there", |a| {
            a.trying.is_none() && tried(&typed) == 2
        });
        let link_b = home.dir.join("usb-made-up-board-B-if00-port0");
        std::os::unix::fs::symlink(&port, &link_b).unwrap();
        *desk.usb.lock().unwrap() = vec![usb(
            &format!("{}@38400", link_b.display()),
            "made-up board B",
        )];
        until(&mut app, "the other device seen", |a| {
            a.seen_usb.iter().any(|c| c.spec.contains("board-B"))
        });
        app.last_try = Instant::now() - autoconn::RETRY;
        // (said in the status: the log masks the test folder's long run of digits as it would a VIN)
        until(&mut app, "the try again refused", |a| {
            a.status.starts_with(&format!(
                "Not opened by itself: {typed} is now made-up board B"
            ))
        });
        assert_eq!(
            tried(&typed),
            2,
            "not opened with another device at the port"
        );
        end(app, worker, home);
    }

    /// The third review: the window's own Record drive holds the recording lock (and is refused while another recording
    /// holds it); a recording started elsewhere while the window is on a real adapter takes the vehicle from it, said
    /// so, and the window connects again once that recording has ended.
    #[test]
    fn a_recording_holds_the_lock_and_one_elsewhere_takes_the_vehicle() {
        let home = TestHome::new("ica233-own-lock");
        let desk = scout::made_up::Desk::default();
        desk.usb.lock().unwrap().push(usb(EX, "OBDLink EX"));
        let (mut app, worker) = window(EX, &desk);
        until(&mut app, "the connection", |a| connected_to(a, EX));
        app.start_recording();
        until(&mut app, "the recording", |a| a.recording.is_some());
        assert!(
            icarus_obd::reclock::held(),
            "the window's recording holds it"
        );
        app.stop_recording();
        until(&mut app, "the recording's end", |a| a.recording.is_none());
        assert!(!icarus_obd::reclock::held(), "let go");
        let elsewhere = icarus_obd::reclock::take().unwrap();
        app.start_recording();
        assert!(
            app.status
                .starts_with("Not recording: another recording holds the recording lock"),
            "{}",
            app.status
        );
        until(&mut app, "the vehicle let go", |a| {
            a.link == Link::Off && a.status == format!("{RECORDING_ELSEWHERE}.")
        });
        assert!(log(&home).contains(&format!("let go of {EX}")));
        drop(elsewhere);
        app.last_try = Instant::now() - autoconn::RETRY;
        until(&mut app, "the connection again", |a| connected_to(a, EX));
        end(app, worker, home);
    }

    /// The third review: the owner's remembered file in its old form (a port path) passes the gate for the adapter on
    /// it, connects, and is rewritten to the adapter's stable name; the list shows that adapter once, marked remembered.
    #[cfg(unix)]
    #[test]
    fn an_old_form_remembered_port_becomes_its_stable_name() {
        let home = TestHome::new("ica233-old-form");
        let (port, link) = port_and_link(&home, "ttyUSB0", "usb-made-up-OBDLink_EX-if00-port0");
        let (old, by_id) = (format!("{port}@115200"), format!("{link}@115200"));
        let desk = scout::made_up::Desk::default();
        desk.usb.lock().unwrap().push(usb(&by_id, "OBDLink EX"));
        let (mut app, worker) = window_answering(&old, &desk, std::slice::from_ref(&old));
        until(&mut app, "the connection", |a| {
            a.link == Link::On && a.usb_looked
        });
        assert_eq!(app.adapter, by_id, "known by its stable name from now on");
        assert_eq!(autoconn::remembered().as_deref(), Some(by_id.as_str()));
        let entries = app.adapter_entries();
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert!(entries[0].1.ends_with("(remembered)"), "{entries:?}");
        end(app, worker, home);
    }

    /// ICA-233's fourth review: an adapter named at start (`icarus-app --adapter PORT@38400`) on a USB-serial chip whose
    /// product string does not name it an OBD adapter is opened as named, and after a drop it is tried again: the
    /// device that answered is the one kept for the tries again (none was seen when it was named).
    #[cfg(unix)]
    #[test]
    fn a_named_adapter_on_a_plain_chip_is_tried_again_after_a_drop() {
        let home = TestHome::new("ica233-named-chip");
        let (port, link) = port_and_link(&home, "ttyUSB9", "usb-made-up-ELM_clone-if00-port0");
        let (named, by_id) = (format!("{port}@38400"), format!("{link}@38400"));
        let desk = scout::made_up::Desk::default();
        desk.usb
            .lock()
            .unwrap()
            .push(usb(&by_id, "USB-Serial Controller"));
        let chosen = autoconn::Chosen {
            spec: named.clone(),
            auto: true,
            named: true,
        };
        let (mut app, worker) =
            window_chosen(OFF_BT, chosen, &desk, &[named.clone(), by_id.clone()]);
        until(&mut app, "the named one", |a| {
            a.link == Link::On && a.usb_looked
        });
        assert_eq!(app.adapter, by_id);
        assert_eq!(
            app.vouched,
            Some((by_id.clone(), Some(by_id.clone()))),
            "the device that answered is kept"
        );
        // the adapter drops (not my Disconnect): tried again by itself, the same device at the port
        let _ = app.tx.send(Cmd::Disconnect);
        until(&mut app, "the drop", |a| a.link == Link::Off);
        app.last_try = Instant::now() - autoconn::RETRY;
        until(&mut app, "the connection again", |a| {
            connected_to(a, &by_id)
        });
        assert_eq!(tried(&by_id), 1, "opened again by its stable name");
        end(app, worker, home);
    }

    /// ICA-233's fourth review: the remembered file in its old form (a port path) is not rewritten while two OBD
    /// adapters are plugged in (after a reboot the one at that port may be the other), and the connection goes on.
    #[cfg(unix)]
    #[test]
    fn an_old_form_remembered_port_is_left_with_two_adapters_plugged_in() {
        let home = TestHome::new("ica233-old-form-two");
        let (port, link) = port_and_link(&home, "ttyUSB0", "usb-made-up-OBDLink_SX-if00-port0");
        let (old, by_id) = (format!("{port}@115200"), format!("{link}@115200"));
        let desk = scout::made_up::Desk::default();
        desk.usb
            .lock()
            .unwrap()
            .extend([usb(&by_id, "OBDLink SX"), usb(SECOND_USB, "OBDLink EX")]);
        let (mut app, worker) = window_answering(&old, &desk, std::slice::from_ref(&old));
        until(&mut app, "the connection", |a| {
            a.link == Link::On && a.usb_looked
        });
        assert_eq!(
            app.adapter, by_id,
            "this session goes on by its stable name"
        );
        assert_eq!(
            autoconn::remembered().as_deref(),
            Some(old.as_str()),
            "the old-form file is left as it was"
        );
        end(app, worker, home);
    }

    /// The package build's failure (2026-12-08): on a busy computer the first connection can come before the scout's
    /// first look at USB. The old-form remembered port connects with nothing seen on USB yet; when the look comes, the
    /// adapter is known by its stable name and the file is rewritten to it, as when the look came first.
    #[cfg(unix)]
    #[test]
    fn a_connection_before_the_first_look_takes_its_stable_name_from_it() {
        let home = TestHome::new("late-look-old-form");
        let (port, link) = port_and_link(&home, "ttyUSB0", "usb-made-up-OBDLink_EX-if00-port0");
        let (old, by_id) = (format!("{port}@115200"), format!("{link}@115200"));
        let desk = scout::made_up::Desk::default();
        desk.usb.lock().unwrap().push(usb(&by_id, "OBDLink EX"));
        let held = desk.slow_usb.lock().unwrap();
        let (mut app, worker) = window_answering(&old, &desk, std::slice::from_ref(&old));
        until(&mut app, "the connection", |a| a.link == Link::On);
        assert!(!app.usb_looked, "the connection came first");
        assert_eq!(app.adapter, old, "nothing seen on USB yet");
        drop(held);
        until(&mut app, "the first look", |a| a.usb_looked);
        assert_eq!(app.adapter, by_id, "known by its stable name from now on");
        assert_eq!(app.origin, by_id, "and the round starts with it");
        assert_eq!(autoconn::remembered().as_deref(), Some(by_id.as_str()));
        end(app, worker, home);
    }

    /// The same order for an adapter named at start on a plain USB-serial chip: the device the first look finds at its
    /// port is the one kept for the tries again after a drop.
    #[cfg(unix)]
    #[test]
    fn a_named_adapter_connected_before_the_first_look_is_tried_again_by_its_stable_name() {
        let home = TestHome::new("late-look-named-chip");
        let (port, link) = port_and_link(&home, "ttyUSB9", "usb-made-up-ELM_clone-if00-port0");
        let (named, by_id) = (format!("{port}@38400"), format!("{link}@38400"));
        let desk = scout::made_up::Desk::default();
        desk.usb
            .lock()
            .unwrap()
            .push(usb(&by_id, "USB-Serial Controller"));
        let chosen = autoconn::Chosen {
            spec: named.clone(),
            auto: true,
            named: true,
        };
        let held = desk.slow_usb.lock().unwrap();
        let (mut app, worker) =
            window_chosen(OFF_BT, chosen, &desk, &[named.clone(), by_id.clone()]);
        until(&mut app, "the named one", |a| a.link == Link::On);
        assert!(!app.usb_looked, "the connection came first");
        drop(held);
        until(&mut app, "the first look", |a| a.usb_looked);
        assert_eq!(app.adapter, by_id);
        assert_eq!(app.vouched, Some((by_id.clone(), Some(by_id.clone()))));
        let _ = app.tx.send(Cmd::Disconnect);
        until(&mut app, "the drop", |a| a.link == Link::Off);
        app.last_try = Instant::now() - autoconn::RETRY;
        until(&mut app, "the connection again", |a| {
            connected_to(a, &by_id)
        });
        assert_eq!(tried(&by_id), 1, "opened again by its stable name");
        end(app, worker, home);
    }

    /// The same order when the remembered adapter does not answer: the words said before the first look are said again
    /// with what it found, so a bare USB-serial chip plugged in is named (and still not opened).
    #[test]
    fn a_failure_before_the_first_look_is_said_again_with_what_it_found() {
        let home = TestHome::new("late-look-chip");
        let desk = scout::made_up::Desk::default();
        desk.usb
            .lock()
            .unwrap()
            .push(usb(CHIP, "CP2102 USB to UART Bridge Controller"));
        let held = desk.slow_usb.lock().unwrap();
        let (mut app, worker) = window(OFF_BT, &desk);
        until(&mut app, "the words for nothing to take", |a| {
            a.status.starts_with("Waiting for the adapter: ")
        });
        assert!(!app.usb_looked, "the failure came first");
        assert!(
            !app.status.contains("does not name itself an OBD adapter"),
            "{}",
            app.status
        );
        drop(held);
        until(&mut app, "the first look", |a| a.usb_looked);
        assert!(
            app.status
                .contains("does not name itself an OBD adapter is plugged in"),
            "{}",
            app.status
        );
        assert!(app.pending_switch.is_none() && app.trying.is_none());
        assert!(
            !CHIP_OPENED.load(Ordering::SeqCst),
            "never opened by itself"
        );
        end(app, worker, home);
    }

    /// ICA-233's fourth review: "Scan my vehicle" takes an adapter I typed as Connect does (mine to open, the device seen
    /// then kept for the tries again), so a typed port on a plain USB-serial chip is opened, not refused by the gate.
    #[cfg(unix)]
    #[test]
    fn scan_my_vehicle_opens_a_typed_adapter() {
        let home = TestHome::new("ica233-scan-typed");
        let (port, link) = port_and_link(&home, "ttyUSB8", "usb-made-up-board-D-if00-port0");
        let typed = format!("{port}@38400");
        let desk = scout::made_up::Desk::default();
        desk.usb
            .lock()
            .unwrap()
            .push(usb(&format!("{link}@38400"), "made-up board D"));
        let (mut app, worker) = window(OFF_BT, &desk);
        until(&mut app, "the first look", |a| {
            a.usb_looked && a.trying.is_none() && a.pending_switch.is_none()
        });
        app.adapter = typed.clone();
        app.field_typed = true;
        app.scan_pressed();
        assert!(app.error.is_none(), "{:?}", app.error);
        assert!(!app.field_typed, "the typed adapter taken");
        assert_eq!(
            app.vouched,
            Some((typed.clone(), Some(format!("{link}@38400"))))
        );
        until(&mut app, "the typed one tried", |a| {
            a.trying.is_none() && tried(&typed) == 1
        });
        end(app, worker, home);
    }

    /// Nothing is written to the connection log in a guest session (the adapter may be a friend's); the window still
    /// shows the line.
    #[test]
    fn a_guest_session_writes_no_connection_log() {
        let home = TestHome::new("ica233-guest");
        connlog::write("try a made-up adapter: before");
        icarus_obd::guest::switch(true);
        let shown = connlog::write("try a made-up adapter: as a guest");
        icarus_obd::guest::switch(false);
        assert!(shown.ends_with("as a guest"), "still shown in the window");
        let log = log(&home);
        assert!(
            log.contains("before") && !log.contains("as a guest"),
            "{log}"
        );
        drop(home);
    }
}

#[cfg(test)]
mod setting_words {
    use super::setting_done;

    /// ICA-186 review: a change made and read back whose module did not go back to its default session is said as
    /// changed, with the warning, never "not changed"; a change done, or one refused, as before.
    #[test]
    fn a_change_made_with_a_warning_is_said_as_made() {
        let made = format!(
            "{}WARNING: module 7C0 did not go back to its default session (10 01: no answer). The change itself was \
             made: on -> off (read back from the module)",
            icarus_obd::settings::CHANGED_BUT
        );
        let (status, error) = setting_done(Err(made.clone()));
        assert_eq!(
            status,
            "The setting was changed, but its module did not go back to its default session."
        );
        assert_eq!(error, Some(made));
        assert!(!status.contains("not changed"));
        let (status, error) = setting_done(Err("the module refused: request out of range".into()));
        assert_eq!(status, "The setting was not changed.");
        assert!(error.is_some());
        let (status, error) = setting_done(Ok("Chime: on -> off".into()));
        assert_eq!((status.as_str(), error), ("Chime: on -> off", None));
    }
}

#[cfg(test)]
mod other_values {
    /// ICA-300: another value of an answer is shown with its name and unit.
    #[test]
    fn a_line_names_the_value_and_its_unit() {
        let v = icarus_obd::j1979_parts::Value {
            name: "Wastegate A target",
            unit: "%",
            value: 50.0,
        };
        assert_eq!(super::other_line(&v), "Wastegate A target: 50.00 %");
    }
}
