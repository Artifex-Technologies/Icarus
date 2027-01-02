//! The vehicle side of the window: one thread owns the adapter (its reads block for up to seconds), takes commands from the
//! window and sends back what it found. The window never waits on the vehicle.

use crate::conn::Conn;
use icarus_obd::connect::Devices;
use icarus_obd::drive::{Stop, SweepError};
#[cfg(test)]
use icarus_obd::elm::Elm;
use icarus_obd::elm::ObdError;
use icarus_obd::garage::{self, Described};
use icarus_obd::j1979::{self, DtcKind, FreezeFrame, Monitors};
use icarus_obd::link::Link;
use icarus_obd::lowbattery::{self, Level, Watch};
use icarus_obd::port::Target;
use icarus_obd::settings::{self, SettingDef};
use icarus_obd::uds::{self, Dialect};
use icarus_obd::vehicles::{self, ModuleAddr, Profile};
use icarus_obd::vin::{self, VinInfo};
use icarus_obd::{actuator, clear, learning, report};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

pub enum Cmd {
    Connect(String),
    /// The make named for a bench ECU (ICA-222; None: none), for the next connection only: it is kept on that connection
    /// when its VIN reads blank (`benchmake::bind`), and goes with it.
    BenchMake(Option<String>),
    /// Measure the battery now (the adapter's reading at the OBD port), for a confirmation that is about to be asked
    /// (ICA-111: the advice under 12.4 V is said before the yes). A read: nothing goes onto the bus, and a running test
    /// is not ended by it. Answered with `Event::Battery`.
    Battery,
    /// The battery fitted, as the Battery and charging card has it: a parked vehicle is read again once the battery
    /// reaches its charging level (ICA-180, `charging::charging_level`). Ends nothing.
    BatteryKind(icarus_obd::charging::Battery),
    /// The Guest switch (ICA-172: `icarus_obd::guest`), on or off: taken only between connections (a connection made
    /// as a guest stays one to its end), and answered with `Event::Guest`. A window started with `--guest` stays a guest
    /// whatever this says.
    Guest(bool),
    Disconnect,
    /// Scan modules: the profile to use (None: from the VIN), and whether to sweep every ID.
    Scan {
        profile: Option<String>,
        sweep: bool,
    },
    /// Poll these live values (empty stops). While a drive is recorded, the recording's sweep reads them besides its own.
    Live(Vec<u8>),
    /// Record a drive (`icarus_obd::drive`, the recorder `icarus record` uses): every value the vehicle offers, the fast ones
    /// every sweep and the rest in turn, and each module's own values; None stops it and closes the file. It goes on through
    /// adapter glitches (ICA-112: the adapter is opened again by the worker).
    Record(Option<RecordStart>),
    /// The recording's sounds and notifications silenced (true) or not (ICA-209).
    RecordQuiet(bool),
    /// Read everything again and save a report (with every module when true).
    Report(bool),
    /// Read each module's own values once (icarus_obd::vehicledata): every module of the set that fits, read only.
    ModuleData,
    /// The file to read a module by, of its several in the set (ICA-184: `vehicledata::choose_variant`), chosen on the
    /// Modules page: kept in the vehicle's state, or for this connection only where that keeps nothing; then the
    /// module data read again.
    ChooseVariant {
        at: icarus_obd::moddata::Place,
        file: String,
    },
    /// Run a service routine (icarus_obd::service: its checks first), confirmed on the connection `on`.
    Service {
        def: icarus_obd::service::ServiceDef,
        on: Connection,
    },
    /// Start an actuator test (value for percent tests); it runs while TestHold keeps coming (at least every 0.5 s).
    TestStart {
        def: actuator::TestDef,
        value: f64,
    },
    /// Read the on-board test results (service 06).
    SelfTests,
    /// A health check (ICA-214: `icarus_obd::health`): codes, monitors, misfires and fuel trims beside this vehicle's
    /// earlier checks, kept in its folder. Reads only.
    Health,
    /// EGR diagnosis (ICA-96: `icarus_obd::egr`): commanded against actual, the temperature, Mode 06's EGR results and
    /// the EGR codes explained. Reads only.
    Egr,
    /// A definition-free task of the Tasks home that reads the connected vehicle (ICA-144: `icarus_obd::taskrun`), answered
    /// with `Event::Task`. Reads only.
    Task(icarus_core::tasks::TaskKind),
    /// Measure battery and charging voltage for some seconds.
    Charging(u64, icarus_obd::charging::Battery),
    /// A cranking test (ICA-182: `icarus_obd::crank`): the engine seen off, then only voltage reads while the person
    /// starts it; the result kept in the vehicle's folder. Answered with `Event::Crank`.
    Crank(icarus_obd::crank::Setup),
    /// Watch the bus: through the connected adapter (None) or a Linux CAN interface (its name). Ends with BusStop or any
    /// other command. A learning watch (true) is saved as a session in the vehicle's Logs folder when it ends.
    BusStart(Option<String>, bool),
    BusStop,
    /// While watching: the person is about to do this in the other tool (names what is learned next).
    BusMark(String),
    /// Read every setting's value now.
    SettingsRead,
    /// Change a setting to these bytes (one of its values), or put back the value before its last change (None); confirmed on
    /// the connection `on`.
    SettingChange {
        def: SettingDef,
        value: Option<Vec<u8>>,
        on: Connection,
    },
    /// Clear codes: every OBD-II module (None) or one module (request ID, answer ID, its dialect), confirmed on the connection
    /// `on`. A report is saved first.
    Clear {
        target: Option<(u16, u16, Dialect)>,
        on: Connection,
    },
    TestHold,
    TestStop,
    /// The window is closing: hand back a running test, stop a recording (its file closed), and end the worker.
    Quit,
}

/// How a recording is started from the window.
#[derive(Clone, Debug, Default)]
pub struct RecordStart {
    /// A GPS followed (the saved GPS setting, ICA-234: the Tools page's source, with "with GPS positions" on), its
    /// columns in the file only.
    pub gps: Option<String>,
    /// Why the recording settings did not read, when no GPS is followed and they did not (said by the recording).
    pub settings_error: Option<String>,
    /// No sound or notification (the window's settings).
    pub quiet: bool,
    /// The module values read every sweep (the watch list's, ICA-218; empty: all in turn), and the slower ones.
    pub watch: Vec<String>,
    pub watch_slow: Vec<String>,
}

/// What the recording is doing, for the Live data page.
#[derive(Clone, Debug, PartialEq)]
pub enum Rec {
    /// Started into this file, with this many values a row.
    Started {
        path: std::path::PathBuf,
        values: usize,
    },
    /// Rows written so far.
    Rows(usize),
    /// What the recording says of its module values: the watched ones when it starts, its rows a second after the first
    /// 10 s (ICA-218).
    Said(String),
    /// Stopped (asked, or the vehicle changed): the rows and every part's file.
    Stopped {
        rows: usize,
        paths: Vec<std::path::PathBuf>,
    },
    /// Could not start, or could not close cleanly: why.
    Failed(String),
}

/// One connection to a vehicle, as a write's confirmation names it (ICA-105): its number (the worker counts one each time it
/// connects, from 1) and the VIN the vehicle gave then. A clear, a setting change or a service routine is carried out only
/// on the connection it was confirmed on; one confirmed before the adapter connected again (another vehicle, maybe) is
/// refused with nothing sent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Connection {
    pub number: u64,
    pub vin: Option<String>,
}

/// The session floor's answer (ICA-192): `lock::session_allows_changes` in use; a test gives one of its own, since the floor
/// for the whole run would be every test's.
type Floor<'a> = &'a dyn Fn() -> Result<(), String>;

/// Whether a write confirmed on `on` may go to the connection open now (`now`), and the session floor (`floor`) allows it
/// (ICA-192); why not otherwise. Nothing is sent to ask.
fn may_write(on: &Connection, now: Option<&Connection>, floor: Floor) -> Result<(), String> {
    match now {
        None => Err("the connection it was confirmed on has ended; nothing was sent".into()),
        Some(n) if n.number != on.number => Err(
            "it was confirmed on an earlier connection (the adapter connected again since, maybe to another vehicle); \
             nothing was sent: ask again"
                .into(),
        ),
        Some(n) if n.vin != on.vin => {
            Err("it was confirmed for another vehicle (its VIN differs); nothing was sent".into())
        }
        Some(_) => floor(),
    }
}

pub struct Info {
    /// The connection this was read on (a confirmation given while it shows carries it).
    pub connection: Connection,
    pub adapter: String,
    /// The connection's port is a cable all the way (`Elm::wired`, judged by the open port): changing a setting needs one.
    pub wired: bool,
    pub voltage: Option<f64>,
    pub protocol: String,
    pub vin: Option<String>,
    /// The VIN each module answering 09 02 gave, by its answer ID (`j1979::vins`; `vin` is the first).
    pub vins: Vec<(String, String)>,
    pub vin_info: Option<VinInfo>,
    pub profile: Option<Profile>,
    /// The make writes follow (ICA-222): the VIN's, or the bench make named for this session where the VIN gives none;
    /// or why the two disagree.
    pub make: Result<icarus_obd::benchmake::WriteMake, String>,
    /// (module, monitors) from service 01 PID 01.
    pub monitors: Vec<(String, Monitors)>,
    /// What goes with the monitors (ICA-173, ICA-174): the OBD standard the vehicle meets, this drive cycle's monitors,
    /// the monitors' in-use counters, and whether the codes were cleared recently.
    pub extras: icarus_obd::report::Extras,
    pub fuel_system: Option<&'static str>,
    /// Live values the engine offers that Icarus can read.
    pub live: Vec<u8>,
    /// (kind, module, codes), each module with any.
    pub codes: Vec<(&'static str, String, Vec<String>)>,
    /// The code read as it came, every module that answered it with its codes, none included (ICA-183: the drive's
    /// code check learns which modules answered).
    pub codes_read: crate::codecheck::Codes,
    pub freeze: Vec<FreezeFrame>,
    /// The name given to this vehicle (garage), for searches and parts links.
    pub vehicle: Option<Described>,
    /// Actuator tests known for this vehicle.
    pub tests: Vec<actuator::TestDef>,
    /// Module settings known for this vehicle.
    pub settings: Vec<SettingDef>,
    /// Service routines known for this vehicle.
    pub services: Vec<icarus_obd::service::ServiceDef>,
    /// The vehicle's code history (its folder), this reading included; or why it could not be kept.
    pub history: Result<Vec<icarus_obd::history::Span>, String>,
}

/// A setting as the Settings page shows it.
pub struct SettingView {
    pub name: String,
    /// Its value now, in words (or why it could not be read).
    pub now: String,
    /// What undo would put back, when its last change is in the vehicle's log.
    pub undo_to: Option<String>,
}

/// One ID in the bus table: (ID, count, Hz, last bytes, seconds since each byte changed, whether its last frame had a
/// 29-bit ID).
pub type BusRow = (u32, u64, f64, Vec<u8>, Vec<f64>, bool);

/// What the bus monitor shows, sent a few times a second.
#[derive(Default)]
pub struct BusView {
    /// How many frames were CAN FD frames (more than eight data bytes, ICA-190), and the IDs whose last frame was one.
    pub fd_frames: u64,
    pub fd_ids: Vec<(u32, bool)>,
    /// (ID, count, Hz, last bytes, seconds since each byte changed).
    pub rows: Vec<BusRow>,
    pub log: Vec<String>,
    pub learned: Vec<actuator::TestDef>,
    pub settings: Vec<icarus_obd::settings::SettingDef>,
    /// Service routines the other tool started and the module took (ICA-220: named and added on the Learning page).
    pub services: Vec<icarus_obd::service::ServiceDef>,
    pub notes: Vec<String>,
    /// Where a finished learning session was saved (or why it was not).
    pub saved: Option<Result<String, String>>,
    pub learning: bool,
    pub frames: u64,
    pub running: bool,
    pub ended: Option<String>,
    /// Seconds into the watch (or the capture) this view is of.
    pub at: f64,
    /// Bus load in percent over the last second, when the bit rate is known (ICA-248), and frames a second.
    pub load: Option<f64>,
    pub fps: f64,
    pub bitrate: Option<u32>,
    /// The CAN interface's state and error counters, where it tells them (SocketCAN).
    pub link: Option<icarus_obd::socketcan::LinkState>,
    /// The frames seen, kept for saving as candump's or Vector's file (ICA-247): sent with the last view only.
    pub capture: Vec<icarus_obd::canlog::Record>,
}

/// The most frames a watch keeps to be saved (the rest are counted and shown, not kept).
pub const CAPTURE_MAX: usize = icarus_obd::canlog::MAX_RECORDS;

pub(crate) fn view(
    a: &icarus_obd::bus::Analyzer,
    now: f64,
    running: bool,
    ended: Option<String>,
) -> BusView {
    BusView {
        fd_frames: a.fd_frames,
        fd_ids: a
            .ids
            .iter()
            .filter(|(_, s)| s.fd)
            .map(|(k, _)| *k)
            .collect(),
        at: now,
        load: a.load.percent(now),
        fps: a.load.frames_per_second(now),
        bitrate: a.load.bitrate,
        link: None,
        capture: Vec::new(),
        rows: a
            .ids
            .iter()
            .map(|((id, _), s)| {
                (
                    *id,
                    s.count,
                    s.hz(now),
                    s.data.clone(),
                    s.changed_at
                        .iter()
                        .map(|t| if s.count > 1 { now - t } else { f64::INFINITY })
                        .collect(),
                    s.ext,
                )
            })
            .collect(),
        log: a.log.iter().rev().take(200).rev().cloned().collect(),
        learned: a.learned.clone(),
        settings: a.settings.clone(),
        services: a.services.clone(),
        notes: a.notes.clone(),
        saved: None,
        learning: false,
        frames: a.frames,
        running,
        ended,
    }
}

pub struct ModuleView {
    pub addr: ModuleAddr,
    pub identity: Vec<(&'static str, String)>,
    /// The identification values it did not give: refused (the request and why) or no answer (Advanced shows them).
    pub notes: Vec<String>,
    pub dtcs: uds::CodesRead,
    /// The snapshot records it keeps with the codes it shows (its own freeze frames, ICA-176), shown beside each code;
    /// and why there are none, where that is worth saying (Advanced shows it).
    pub snapshots: icarus_obd::snapshot::ModuleSnapshots,
}

pub enum Event {
    Status(String),
    /// A module's answer to a request to every module was left out (it did not add up); the others' were kept.
    Dropped(String),
    Connected(Box<Info>),
    Failed(String),
    Disconnected,
    ScanStarted(String, usize),
    Module(ModuleView),
    /// The misfire summary read at the end of a scan (ICA-175): Mode 06's counts per cylinder, the misfire codes and
    /// the long-term trims, put together.
    Misfire(Box<icarus_obd::misfire::Summary>),
    ScanDone {
        found: usize,
        unreachable: Vec<String>,
    },
    ReportSaved(String),
    /// A guest session's report (ICA-172): its text, shown and not saved.
    ReportShown(String),
    /// Whether this is a guest session now (ICA-172), after the Guest switch was asked to change.
    Guest(bool),
    /// The battery as the adapter measures it now (None: it cannot, or nothing is connected), for `Cmd::Battery`.
    Battery(Option<f64>),
    /// Each module's own values, or why they could not be read.
    ModuleData(Result<Box<icarus_obd::vehicledata::VehicleValues>, String>),
    SelfTests(Vec<icarus_obd::mode06::TestResult>),
    /// A health check as kept and compared (ICA-214), or why it could not be read.
    Health(Result<Box<icarus_obd::health::Health>, String>),
    /// The EGR diagnosis (ICA-96), or why it could not be read.
    Egr(Result<Box<icarus_obd::egr::Check>, String>),
    /// What a task read, in lines of words (ICA-144).
    Task(icarus_core::tasks::TaskKind, Vec<String>),
    Charging(icarus_obd::charging::Check),
    /// The vehicle is parked (true: no module answered for `PARKED_AFTER`, so nothing is asked but the battery) or read
    /// again (false: the battery showed the engine running). ICA-180.
    Parked(bool),
    /// The battery is low with the engine off, in words, or no longer is (None): measured when a vehicle is connected and
    /// before each long read (ICA-306).
    LowBattery(Option<String>),
    /// A cranking test's result and where it was kept (or why not), or why it did not run.
    Crank(CrankResult),
    Bus(Box<BusView>),
    /// Codes cleared (what was said), and the Vehicle page's information read again.
    Cleared(String, Box<Info>),
    /// A clear that was refused or did not run to the end (why): shown as it is, never taken for the adapter asleep.
    ClearFailed(String),
    Settings(Vec<SettingView>),
    /// A setting change (or undo) ended: what was done, or why not.
    SettingDone(Result<String, String>),
    /// A service routine ran (what the module answered), or why not.
    ServiceDone(Result<String, String>),
    TestStarted(String),
    /// A test ended: its name and why.
    TestStopped {
        name: String,
        why: String,
    },
    /// The requests the talking adapter sent onto the bus since the last of these (ICA-80): (seconds since the connection,
    /// request ID, bytes).
    Sent(Vec<(f64, u32, Vec<u8>)>),
    /// The watched value while a test runs.
    TestReading(f64),
    Reading {
        pid: u8,
        value: f64,
        at: f64,
    },
    /// The other values that came in the same answer as a live value (ICA-300).
    Others(u8, Vec<icarus_obd::j1979_parts::Value>),
    Recording(Rec),
}

/// How long a recording's values read in turn are watched before one never answered stops being read (ICA-87).
const PRUNE_AFTER_S: f64 = icarus_obd::prune::WATCH_S;

/// Failed sweeps in a row before a recording opens the adapter again (ICA-112), and how often it tries while it is gone.
const GLITCHES: u32 = 3;
const REOPEN: Duration = Duration::from_secs(3);

/// The worker: commands from `rx`, what it found to `tx`. `fence` gives the key modules' fence when a bus watch starts
/// (`icarus_obd::fence::current`; a test gives its own, so no test reads the home folder through it).
pub fn run(
    rx: Receiver<Cmd>,
    tx: Sender<Event>,
    fence: fn() -> icarus_obd::fence::Fence,
    repaint: impl Fn() + Send + 'static,
) {
    run_paced(
        rx,
        tx,
        fence,
        repaint,
        Outside {
            open: &open,
            open_quiet: &open_quiet,
            floor: &icarus_obd::lock::session_allows_changes,
            pace: Pace::real(),
            desktop: Box::new(icarus_obd::notify::System),
            devices: Devices::this(),
        },
    )
}

/// The adapter `spec` names, opened and set up as the command line opens it (ICA-67: `connect::adapter_or_can`): an
/// ELM327/STN adapter, or a Linux CAN interface over SocketCAN.
pub(crate) fn open(spec: &str) -> Result<Conn, String> {
    open_on(spec, &Devices::this())
}

/// `open`, the CAN interface under it opened through `devices` (a test gives its simulated bus).
pub(crate) fn open_on(spec: &str, devices: &Devices) -> Result<Conn, String> {
    icarus_obd::connect::adapter_or_can(spec, icarus_obd::elm::Search::ObdIi, devices)
        .map(|(opened, _)| Conn::from(opened))
}

/// The adapter `spec` names, opened set up on `protocol` with nothing sent onto the bus (ICA-237: `elm::open_quiet`). An
/// ELM327 adapter only: a CAN interface is never held so.
fn open_quiet(spec: &str, protocol: u8) -> Result<Conn, String> {
    let target = Target::parse(spec)?;
    icarus_obd::elm::open_quiet(&target, protocol)
        .map(Conn::from)
        .map_err(|e| format!("{spec}: {e}"))
}

/// After this long with no module answering the window's reads (live values, a recording's sweeps), the worker stops
/// asking and says the vehicle is parked (ICA-180): requests every sweep would keep an adapter such as the MX+ awake.
pub const PARKED_AFTER: f64 = 30.0;
/// While parked, the battery is read (ATRV) this often, and the reads go on once it shows the engine running.
pub const PARKED_LOOK: f64 = 15.0;
/// While parked with a recording waiting, the battery is read this often (an adapter command, nothing on the bus), so
/// the next drive's start is caught within seconds; the engine speed request stays every `PARKED_LOOK`.
pub const RECORDING_LOOK: f64 = 2.0;
/// The 2 s engine speed look on the adapter held for a charger while a recording waits (ICA-237) lasts this long after
/// it was held, or after the battery moved `CHARGER_RISE` (seconds): an engine starting behind a stuck CAN side is caught
/// at once then, and a charger's night is looked at as any parked vehicle is.
const QUICK_LOOKS: f64 = 300.0;

/// How often the device roles file's time and length are looked at (seconds, ICA-80): a device set to listen only by
/// another program is let go within seconds.
const ROLES_LOOK: f64 = 3.0;

/// How long a parked worker waits between looks at the clock (commands are taken between them).
const PARKED_STEP: Duration = Duration::from_millis(250);

/// The worker's clock and pause for what it times itself (ICA-180: parking, a recording's stops): the computer's, or a
/// test's counted ones, so no test waits out 30 s or asserts a time measured by the computer's clock.
pub(crate) struct Pace {
    /// Seconds from anywhere.
    pub now: Box<dyn Fn() -> f64>,
    pub sleep: Box<dyn Fn(Duration)>,
}

impl Pace {
    /// The computer's clock, from now, and its sleep.
    fn real() -> Pace {
        let t0 = Instant::now();
        Pace {
            now: Box::new(move || t0.elapsed().as_secs_f64()),
            sleep: Box::new(std::thread::sleep),
        }
    }
}

/// What the worker reaches outside itself: this computer's (`run`), or a test's own (simulated vehicles, a floor of its
/// own, a counted clock, a desktop that shows nothing).
pub(crate) struct Outside<'a> {
    /// Opens the adapter a spec names, the vehicle answering.
    pub open: &'a dyn Fn(&str) -> Result<Conn, String>,
    /// Opens it set up on a protocol (its number) with nothing sent, the vehicle not answering (ICA-237). An ELM327
    /// adapter only.
    pub open_quiet: &'a dyn Fn(&str, u8) -> Result<Conn, String>,
    /// The session floor (ICA-192).
    pub floor: Floor<'a>,
    /// The clock and pause the worker times itself by.
    pub pace: Pace,
    /// Where its notices and tones go (ICA-209, ICA-183).
    pub desktop: Box<dyn icarus_obd::notify::Desktop>,
    /// What opens a CAN interface or an SLCAN adapter's serial port for watching the bus (ICA-67).
    pub devices: Devices<'a>,
}

/// `run`, with the adapters opened by `open` and the session floor asked through `floor` (a test gives simulated vehicles
/// and a floor of its own); the computer's clock, and a desktop that shows nothing (`TestDesk`).
#[cfg(test)]
pub(crate) fn run_with(
    rx: Receiver<Cmd>,
    tx: Sender<Event>,
    fence: fn() -> icarus_obd::fence::Fence,
    repaint: impl Fn() + Send + 'static,
    open: &dyn Fn(&str) -> Result<Elm, String>,
    floor: Floor,
) {
    run_with_links(
        rx,
        tx,
        fence,
        repaint,
        &|spec: &str| open(spec).map(Conn::from),
        floor,
        no_devices(),
    )
}

/// `run_with`, the adapters opened by `open` as any connection (an ELM327 adapter or a link of Icarus's own), and what
/// is watched opened through `devices` (ICA-67: a test's simulated bus and recorded SLCAN session).
#[cfg(test)]
pub(crate) fn run_with_links(
    rx: Receiver<Cmd>,
    tx: Sender<Event>,
    fence: fn() -> icarus_obd::fence::Fence,
    repaint: impl Fn() + Send + 'static,
    open: &dyn Fn(&str) -> Result<Conn, String>,
    floor: Floor,
    devices: Devices,
) {
    run_paced(
        rx,
        tx,
        fence,
        repaint,
        Outside {
            open,
            open_quiet: &|_, _| {
                Err("this test opens its adapter only with the vehicle answering".into())
            },
            floor,
            pace: Pace::real(),
            desktop: Box::new(TestDesk::default()),
            devices,
        },
    )
}

/// A test's devices: none (no test opens this computer's CAN interfaces or serial ports).
#[cfg(test)]
pub(crate) fn no_devices() -> Devices<'static> {
    fn can(_: &str) -> std::io::Result<(Box<dyn icarus_obd::canlink::Frames>, Option<u32>)> {
        Err(std::io::Error::other("no CAN interface in a test"))
    }
    fn serial(_: &str, _: u32) -> std::io::Result<Box<dyn icarus_obd::port::Port>> {
        Err(std::io::Error::other("no serial port in a test"))
    }
    Devices {
        can: &can,
        serial: &serial,
        lock: &icarus_obd::connect::no_lock,
    }
}

/// A test's desktop (ICA-183): it has `notify-send` and the tones, and keeps what it was asked to run in place of running
/// it, so no test shows a notification or plays a sound on this computer.
#[cfg(test)]
#[derive(Clone, Default)]
pub(crate) struct TestDesk {
    /// What it was asked to run: (program, arguments).
    pub ran: std::sync::Arc<std::sync::Mutex<Vec<Ran>>>,
}

/// A program a `TestDesk` was asked to run, with its arguments.
#[cfg(test)]
pub(crate) type Ran = (String, Vec<String>);

#[cfg(test)]
impl icarus_obd::notify::Desktop for TestDesk {
    fn has(&self, _: &str) -> bool {
        true
    }
    fn exists(&self, _: &std::path::Path) -> bool {
        true
    }
    fn run(&mut self, program: &str, args: &[String]) {
        self.ran
            .lock()
            .unwrap()
            .push((program.to_string(), args.to_vec()));
    }
}

#[cfg(test)]
impl TestDesk {
    /// The notifications it was asked to show: (title, text).
    pub(crate) fn shown(&self) -> Vec<(String, String)> {
        self.ran
            .lock()
            .unwrap()
            .iter()
            .filter(|(p, _)| p == icarus_obd::notify::NOTIFIER)
            .map(|(_, a)| (a[a.len() - 2].clone(), a[a.len() - 1].clone()))
            .collect()
    }
}

/// The worker on `rx` and `tx`, reaching out through `outside`.
pub(crate) fn run_paced(
    rx: Receiver<Cmd>,
    tx: Sender<Event>,
    fence: fn() -> icarus_obd::fence::Fence,
    repaint: impl Fn() + Send + 'static,
    outside: Outside,
) {
    let Outside {
        open,
        open_quiet: open_quietly,
        floor,
        pace,
        desktop,
        devices,
    } = outside;
    let now = &pace.now;
    let pause = &pace.sleep;
    let send = |e: Event| {
        let _ = tx.send(e);
        repaint();
    };
    let mut elm: Option<Conn> = None;
    // the connection's adapter (named in messages) and its vehicle's VIN (where its logs go); whether it is wired is asked
    // of the open port itself (`Link::wired`), never of what the adapter's path leads to now
    let mut spec = String::new();
    // ICA-67: whether the connection reads the battery at all (an ELM327 adapter's ATRV) is derived from the one held
    // (`conn::reads_battery_of`; ICA-241), never kept by hand. A SocketCAN interface does not: no reading is never taken
    // for the engine off or for a charger, and the window parks on silence alone
    let mut vin: Option<String> = None;
    // the connection open now, and how many there have been: a write runs only on the one it was confirmed on (ICA-105)
    let mut connection: Option<Connection> = None;
    let mut connections: u64 = 0;
    // variant files chosen where the vehicle's state keeps nothing (a guest's, a stand-in's): for their connection only
    let mut run_variants: Vec<(u64, icarus_obd::moddata::VariantChoice)> = Vec::new();
    let mut live: Vec<u8> = Vec::new();
    // the values the vehicle offers (as connected), a drive being recorded, and what it tells the driver (ICA-209)
    let mut offered: Vec<u8> = Vec::new();
    // the connected vehicle's `# calibration:` line (ICA-113), read once as it connects: a recording takes it from here
    let mut calibration: Option<String> = None;
    let mut recorder: Option<icarus_obd::drive::Recorder> = None;
    let mut notifier = icarus_obd::notify::Notifier::new(false, desktop);
    // ICA-183: the trail gauges held red, and the codes seen on this connection, said once each
    let mut reds = crate::gauges::RedWatch::default();
    let mut codes = crate::codecheck::CodeWatch::new(&[], now());
    let mut glitches = 0u32;
    let mut reopened = now();
    // the adapter dropped while recording and has not come back: when the recording stops, the window is told the
    // connection is gone, so it connects again by itself rather than show a link that is not there
    let mut lost = false;
    let mut test: Option<actuator::Running> = None;
    let mut last_hold = Instant::now();
    let mut last_watch = Instant::now();
    let start = Instant::now();
    let profiles = vehicles::load(vehicles::user_dir().as_deref()).0;
    // a command that arrived while the bus was watched, handled next
    let mut queued: Option<Cmd> = None;
    // ICA-258: a "before a flash" check under way: its battery readings are taken a second apart between the other
    // commands (the worker is not held for the six seconds), and its report is sent when the last is in
    let mut flash: Option<icarus_obd::taskrun::FlashBefore> = None;
    // the bench make named for the next connection (ICA-222): taken by it, never by a later one
    let mut bench: Option<String> = None;
    // what the modules did with each request, kept in the vehicle's record (ICA-70)
    let mut outcomes: Vec<icarus_obd::record::Outcome> = Vec::new();
    // ICA-180: when a module last answered the window's reads, whether the vehicle is parked (nothing asked but a look
    // every PARKED_LOOK), when it last looked and how many looks in a row failed, the adapter's count of answers when
    // it parked (one more ends the parking), and the battery fitted (its charging level ends it too)
    let mut answered = now();
    let mut parked = false;
    // ICA-306: when a long read was last refused for a very low battery, and the watch on live values
    let mut told: Option<Instant> = None;
    let mut live_battery = Watch::off();
    let mut looked = now();
    let mut probed = now();
    let mut look_failures = 0u32;
    // ICA-180 third review: a look found the battery under the charging level since parking (only a rise from there
    // shows the engine started, not a charger holding it up), and the charger's case was said; what the adapter said
    // in place of the live values' answers, and whether the last live read had any, and failed live reads in a row
    // with the engine shown running
    let mut low_seen = false;
    let mut charger_said = false;
    let mut live_silence: Option<String> = None;
    let mut live_answering = false;
    let mut live_glitches = 0u32;
    let mut answers_seen = 0u64;
    let mut battery = icarus_obd::charging::Battery::Agm;
    // ICA-237: the openings of the adapter after it was let go for the engine shown running with nothing answering, the
    // protocol it was on, and whether the adapter held now was opened with the vehicle not answering (`open_quiet`)
    let mut reopens = icarus_obd::drive::Reopens::default();
    let mut protocol: Option<u8> = None;
    let mut quiet = false;
    // failed openings in a row of the live values' adapter, with no recording (it is let go after a few, ICA-237
    // review); and the device roles as last read (a device set to listen only is let go at once, ICA-80)
    let mut reopen_failures = 0u32;
    let mut roles_seen = icarus_obd::roles::Roles::generation();
    let mut roles_stamp = icarus_obd::roles::Roles::stamp();
    let mut roles_looked = now();
    // ICA-237 (second review): the 2 s engine speed look on the adapter held for a charger, until when, and the battery
    // it was last set by
    let mut quick_until = 0.0f64;
    let mut quick_volts: Option<f64> = None;
    let mut last_kept = Instant::now();
    loop {
        // ICA-80: a device set to listen only after it connected (the Settings page's device list) is talked through
        // no more: let go at once, with the reason, whatever was reading through it
        // (saved in this program, or the file changed: another program, `icarus` in a terminal, saved them; its time
        // and length looked at every ROLES_LOOK)
        let roles_now = icarus_obd::roles::Roles::generation();
        let mut roles_changed = roles_now != roles_seen;
        if now() - roles_looked >= ROLES_LOOK {
            roles_looked = now();
            let stamp = icarus_obd::roles::Roles::stamp();
            roles_changed |= stamp != roles_stamp;
            roles_stamp = stamp;
        }
        if roles_changed {
            roles_seen = roles_now;
            if let Err(why) = crate::devices::Roles::load().may_talk(&spec) {
                if elm.is_some() || lost {
                    stop_recording(&mut recorder, &mut notifier, &send);
                    drop_flash(&mut flash, &send);
                    elm = None;
                    connection = None;
                    lost = false;
                    quiet = false;
                    reopens = Default::default();
                    vin = None;
                    calibration = None;
                    live.clear();
                    if std::mem::take(&mut parked) {
                        send(Event::Parked(false));
                    }
                    send(Event::Status(format!("The adapter is let go: {why}")));
                    send(Event::Disconnected);
                }
            }
        }
        // a module left out of a broadcast's answers is shown, never lost silently (each once a connection)
        for n in elm.as_mut().map(Link::take_dropped).unwrap_or_default() {
            send(Event::Dropped(n));
        }
        // what went onto the bus, for the comparison with a listening device (ICA-80)
        let sent = elm.as_mut().map(Conn::take_sent).unwrap_or_default();
        if !sent.is_empty() {
            send(Event::Sent(
                sent.into_iter()
                    .map(|(at, id, b)| (at.duration_since(start).as_secs_f64(), id, b))
                    .collect(),
            ));
        }
        // ICA-180: a module answered something asked while parked (a scan, a report, the look's engine speed): the
        // vehicle is awake, and the window reads it again
        // a command that took a while (a charging check, a scan) gives the reads their own PARKED_AFTER from its
        // last answer, so it does not park them at once
        if let Some(n) = elm
            .as_ref()
            .map(Conn::answered)
            .filter(|n| *n > answers_seen)
        {
            answers_seen = n;
            answered = now();
            // ICA-237: the vehicle answered the adapter held without it: opened again as a connection, to read it
            if std::mem::take(&mut quiet) {
                reopens.answered();
                elm = None;
                lost = true;
                reopened = now() - REOPEN.as_secs_f64();
                send(Event::Status(
                    "The vehicle answered: opening the adapter again to read it.".into(),
                ));
            }
            if std::mem::take(&mut parked) {
                send(Event::Parked(false));
                send(Event::Status(
                    "A module answered: the window reads the vehicle again.".into(),
                ));
            }
        }
        let busy = test.is_some()
            || recorder.is_some()
            || flash.is_some()
            || (!live.is_empty() && elm.is_some())
            || (lost && elm.is_none());
        // the vehicle's record: written every few seconds while busy, and whenever the worker is about to wait
        if let Some(e) = elm.as_mut() {
            outcomes.extend(e.take_outcomes());
        }
        if !outcomes.is_empty()
            && (!busy || last_kept.elapsed() >= Duration::from_secs(5) || outcomes.len() >= 500)
        {
            if let (Some(v), Some(e)) = (vin.as_deref(), elm.as_ref()) {
                let adapter = e.adapter();
                if let Err(x) =
                    icarus_obd::record::merge(v, &outcomes, &adapter, e.protocol().describe())
                {
                    send(Event::Status(format!(
                        "The vehicle's record was not kept: {x}"
                    )));
                }
            }
            outcomes.clear();
            last_kept = Instant::now();
        }
        // ICA-258: the next battery reading of a check before a flash, when due; it goes through the same read-only guard
        // as `icarus preflight --external` (`ReadLink`, here over the adapter this loop keeps)
        if flash.is_some() {
            let ended = match (flash.as_mut(), elm.as_mut()) {
                (Some(run), Some(e)) => {
                    let ms = start.elapsed().as_millis() as u64;
                    run.step(&mut icarus_obd::ecuswap::ReadLink::over(e, &[]), ms);
                    run.done()
                }
                _ => {
                    flash = None;
                    send(Event::Task(
                        icarus_core::tasks::TaskKind::BeforeAfterFlash,
                        vec!["The connection was lost during the check: connect again and run it again.".into()],
                    ));
                    false
                }
            };
            if let (true, Some(e)) = (ended, elm.as_mut()) {
                let run = flash.take().expect("the check that just ended");
                let mut said = run.finish(&mut icarus_obd::ecuswap::ReadLink::over(e, &[]));
                said.push(
                    "The window reads only and keeps no record, so it cannot show an after: use `icarus preflight --external LABEL` (then `--after`) for that."
                        .into(),
                );
                send(Event::Task(
                    icarus_core::tasks::TaskKind::BeforeAfterFlash,
                    said,
                ));
            }
        }
        let cmd = if let Some(c) = queued.take() {
            Some(c)
        } else if !busy {
            match rx.recv() {
                Ok(c) => Some(c),
                Err(_) => return,
            }
        } else {
            match rx.recv_timeout(Duration::from_millis(if test.is_some() { 50 } else { 20 })) {
                Ok(c) => Some(c),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => {
                    // the window is gone: hand control back before the thread ends, and close the recording's file
                    end_test(&mut elm, &mut test, "the window closed", &send);
                    stop_recording(&mut recorder, &mut notifier, &send);
                    return;
                }
            }
        };
        match cmd {
            Some(Cmd::Quit) => {
                end_test(&mut elm, &mut test, "the window closed", &send);
                stop_recording(&mut recorder, &mut notifier, &send);
                return;
            }
            Some(Cmd::TestHold) => {
                last_hold = Instant::now();
                continue;
            }
            Some(Cmd::TestStop) => {
                end_test(&mut elm, &mut test, "released", &send);
                continue;
            }
            Some(Cmd::Battery) => {
                send(Event::Battery(elm.as_mut().and_then(Conn::measure_voltage)));
                continue;
            }
            Some(Cmd::BatteryKind(b)) => {
                battery = b;
                continue;
            }
            // anything else ends a running test first
            Some(_) => end_test(&mut elm, &mut test, "another action", &send),
            None => {}
        }
        match cmd {
            Some(Cmd::TestStart { def, value }) => {
                // a read-only session starts no test, before anything goes out (actuator::start asks it too)
                if let Err(why) = floor() {
                    send(Event::TestStopped {
                        name: def.name.clone(),
                        why: format!("not started: {why}"),
                    });
                    continue;
                }
                let Some(e) = elm.as_mut() else { continue };
                live.clear();
                match actuator::start(e, &def, value) {
                    Ok(r) => {
                        last_hold = Instant::now();
                        send(Event::TestStarted(def.name.clone()));
                        test = Some(r);
                    }
                    Err(why) => send(Event::TestStopped {
                        name: def.name.clone(),
                        why: format!("not started: {why}"),
                    }),
                }
            }
            Some(Cmd::BenchMake(m)) => bench = m,
            Some(Cmd::Guest(on)) => {
                // only between connections: a vehicle connected as a guest stays one until it is disconnected
                if elm.is_none() && recorder.is_none() {
                    icarus_obd::guest::switch(on);
                } else {
                    send(Event::Status(
                        "Disconnect to change the Guest switch: a connection is a guest's to its end.".into(),
                    ));
                }
                send(Event::Guest(icarus_obd::guest::on()));
            }
            Some(Cmd::Connect(asked)) => {
                // the device held stays the one the worker opens again until this one connects: a failed connection
                // during a recording goes on with the adapter it had
                drop_flash(&mut flash, &send);
                elm = None;
                connection = None;
                live.clear();
                reopens = Default::default();
                quiet = false;
                // a connection I make replaces the worker's own tries (a recording's goes on trying, as before)
                lost = false;
                reopen_failures = 0;
                let bench = bench.take();
                // a device set to listen only is never talked through, whoever asks (ICA-80)
                if let Err(why) = crate::devices::Roles::load().may_talk(&asked) {
                    send(Event::Failed(why));
                    continue;
                }
                send(Event::Status(format!("Connecting to {asked}...")));
                match connect(open, &asked, &profiles, bench.as_deref()) {
                    Ok((mut e, mut info)) => {
                        spec = asked;
                        match &info.make {
                            Err(why) => send(Event::Status(format!("Bench make not used: {why}"))),
                            Ok(m) if bench.is_some() && !m.chosen => {
                                send(Event::Status(format!("Bench make not used: {}", m.words())))
                            }
                            Ok(_) => {}
                        }
                        offered = info.live.clone();
                        // a recording goes on through a new connection to the same vehicle, never into another's
                        if recorder.as_ref().is_some_and(|r| r.vin != info.vin) {
                            stop_recording(&mut recorder, &mut notifier, &send);
                        }
                        glitches = 0;
                        vin = info.vin.clone();
                        connections += 1;
                        info.connection = Connection {
                            number: connections,
                            vin: vin.clone(),
                        };
                        connection = Some(info.connection.clone());
                        // what this vehicle refused for good before is not asked again (ICA-71)
                        if let Some(v) = vin.as_deref() {
                            if let Ok(p) = icarus_obd::record::path(v) {
                                e.remember(&icarus_obd::record::load_in(&p));
                            }
                        }
                        // ICA-113: the calibrations it runs, kept in its folder; a change since last time is said
                        let read = icarus_obd::calibration::read_and_keep(&mut e, vin.as_deref());
                        calibration = read.line;
                        // a new adapter counts its answers from nothing: one more than it has now is an answer
                        answers_seen = e.answered();
                        elm = Some(e);
                        lost = false;
                        // a new connection: the vehicle answered it, so it is not parked (ICA-180)
                        if std::mem::take(&mut parked) {
                            send(Event::Parked(false));
                        }
                        answered = now();
                        // ICA-183: the codes it reads now are not new during the drive; the gauges start afresh
                        codes = crate::codecheck::CodeWatch::new(&info.codes_read, now());
                        reds.clear();
                        // the one line a guest session leaves (ICA-172): that it ran, with no VIN
                        if icarus_obd::guest::on() {
                            icarus_obd::audit::guest_session("a connection in the window");
                        }
                        send(Event::Connected(Box::new(info)));
                        told = None;
                        if let Some(e) = elm.as_mut() {
                            send(Event::LowBattery(lowbattery::level(e).words()));
                        }
                        if let Some(c) = read.said {
                            send(Event::Status(c));
                        }
                    }
                    Err(m) => send(Event::Failed(m)),
                }
            }
            Some(Cmd::Disconnect) => {
                stop_recording(&mut recorder, &mut notifier, &send);
                bench = None;
                drop_flash(&mut flash, &send);
                elm = None;
                lost = false;
                quiet = false;
                reopens = Default::default();
                vin = None;
                calibration = None;
                connection = None;
                live.clear();
                parked = false;
                send(Event::Disconnected);
            }
            Some(Cmd::Scan { profile, sweep }) => {
                let Some(e) = elm.as_mut() else { continue };
                live.clear();
                let mut battery = match battery_first(e, &mut told, &send) {
                    Ok(w) => w,
                    Err(why) => {
                        send(Event::Failed(why));
                        continue;
                    }
                };
                if sweep {
                    // every request ID: everything is asked again, the record's refusals too
                    e.remember(&icarus_obd::record::Record::default());
                }
                let asked = Asked {
                    wanted: profile.as_deref(),
                    sweep,
                };
                if let Err(m) = scan(e, &profiles, asked, &fence(), &mut battery, &send) {
                    send(Event::Failed(m));
                }
            }
            Some(Cmd::Live(pids)) => {
                // ICA-180: reads asked for now are tried (a parked vehicle is read again, given its own PARKED_AFTER
                // before a silence parks it once more); with nothing more to read, there is no parking to show
                if !pids.is_empty() || recorder.is_none() {
                    answered = now();
                    if std::mem::take(&mut parked) {
                        send(Event::Parked(false));
                    }
                }
                if !pids.is_empty() && live.is_empty() && recorder.is_none() {
                    if let Some(e) = elm.as_mut() {
                        live_battery = match battery_first(e, &mut told, &send) {
                            Ok(w) if w.watches() => Watch::paced(),
                            Ok(w) => w,
                            Err(why) => {
                                send(Event::Failed(why));
                                continue;
                            }
                        };
                    }
                }
                live = pids;
            }
            Some(Cmd::RecordQuiet(q)) => notifier.quiet = q,
            Some(Cmd::Record(None)) => {
                if std::mem::take(&mut lost) && elm.is_none() {
                    vin = None;
                    live.clear();
                    send(Event::Disconnected);
                }
                stop_recording(&mut recorder, &mut notifier, &send);
            }
            Some(Cmd::Record(Some(how))) => {
                if recorder.is_some() {
                    continue;
                }
                let Some(e) = elm.as_mut() else {
                    send(Event::Recording(Rec::Failed(
                        "connect first: a recording starts once the vehicle answers".into(),
                    )));
                    continue;
                };
                // a guest's drive is not recorded (ICA-172): said before anything is read for it
                if let Err(why) = icarus_obd::guest::writes("a recording") {
                    send(Event::Recording(Rec::Failed(why)));
                    continue;
                }
                notifier.quiet = how.quiet;
                let run = run_choices(&mut run_variants, connection.as_ref().map(|c| c.number));
                match start_recording(
                    e,
                    &offered,
                    &profiles,
                    &how,
                    vin.clone(),
                    calibration.clone(),
                    &run,
                ) {
                    Ok((r, notes)) => {
                        for n in notes {
                            send(Event::Status(n));
                        }
                        notifier.started(start.elapsed().as_secs_f64(), &r.name());
                        send(Event::Recording(Rec::Started {
                            path: r.path().map(|p| p.to_path_buf()).unwrap_or_default(),
                            values: r.values(),
                        }));
                        for w in r.watch_lines() {
                            send(Event::Recording(Rec::Said(w)));
                        }
                        // ICA-234: whether this drive has positions, said as it starts (a notice when the GPS chosen
                        // is missing or has no fix)
                        let (line, notice) = r.gps_start();
                        if let Some(title) = notice {
                            notifier.notice(title, &line);
                        }
                        send(Event::Recording(Rec::Said(line)));
                        glitches = 0;
                        // a recording asked for is tried at once, parked or not (ICA-180)
                        answered = now();
                        if std::mem::take(&mut parked) {
                            send(Event::Parked(false));
                        }
                        if r.path().is_none() {
                            send(Event::Status(
                                "Recording: its first file begins with the first row the vehicle answers.".into(),
                            ));
                        }
                        recorder = Some(r);
                    }
                    Err(why) => send(Event::Recording(Rec::Failed(why))),
                }
            }
            Some(Cmd::Report(scan)) => {
                let Some(e) = elm.as_mut() else { continue };
                live.clear();
                let mut battery = match battery_first(e, &mut told, &send) {
                    Ok(w) => w,
                    Err(why) => {
                        send(Event::Failed(why));
                        continue;
                    }
                };
                send(Event::Status("Reading everything for the report...".into()));
                let read = report::collect_watched(e, &profiles, scan, &mut battery)
                    .map_err(|x| x.to_string());
                // a guest's report is shown, not saved (ICA-172)
                if icarus_obd::guest::on() {
                    match read {
                        Ok(d) => send(Event::ReportShown(report::markdown(&d))),
                        Err(m) => send(Event::Failed(m)),
                    }
                    continue;
                }
                match read.and_then(|d| report::save(&d, None).map_err(|x| x.to_string())) {
                    Ok(p) => send(Event::ReportSaved(p.display().to_string())),
                    Err(m) => send(Event::Failed(m)),
                }
            }
            Some(cmd @ (Cmd::ModuleData | Cmd::ChooseVariant { .. })) => {
                let Some(e) = elm.as_mut() else { continue };
                let number = connection.as_ref().map(|c| c.number);
                // a choice made now is read on this connection whatever the module's identity says, and kept for the
                // vehicle where it can be (not a guest's, a stand-in's or an unread VIN's)
                if let Cmd::ChooseVariant { at, file } = cmd {
                    if let Err(why) =
                        icarus_obd::vehicledata::choose_variant(e, &profiles, at, &file)
                    {
                        send(Event::Failed(why));
                        continue;
                    }
                    run_variants.push((
                        number.unwrap_or_default(),
                        icarus_obd::moddata::VariantChoice {
                            module: at.0,
                            ext: at.1,
                            file,
                            chosen: String::new(),
                            over_identity: false,
                        },
                    ));
                }
                live.clear();
                let battery = match battery_first(e, &mut told, &send) {
                    Ok(w) => w,
                    Err(why) => {
                        send(Event::ModuleData(Err(why)));
                        continue;
                    }
                };
                send(Event::Status("Reading each module's own values...".into()));
                let us = icarus_core::moddata::units::us_customary();
                let run = run_choices(&mut run_variants, number);
                send(Event::ModuleData(
                    icarus_obd::vehicledata::read_choosing(e, &profiles, &run, us, battery)
                        .map(Box::new),
                ));
            }
            Some(Cmd::Clear { target, on }) => {
                // before anything goes out, the report's reads included
                if let Err(why) = may_write(&on, connection.as_ref(), floor) {
                    send(Event::ClearFailed(format!("not cleared: {why}")));
                    continue;
                }
                // one module: on the make the VIN read now picks (it must be the one confirmed), or the bench make kept
                // on this connection where its VIN reads blank (ICA-222); where its profile names no airbag module a
                // module of unknown kind could be it (ICA-200); the airbag modules by ID or by the profile. Only the
                // VIN is read before a refusal.
                let Some(e) = elm.as_mut() else { continue };
                let make = match clear_make(e, &profiles, &on) {
                    Ok(m) => m,
                    Err(why) => {
                        send(Event::ClearFailed(format!("not cleared: {why}")));
                        continue;
                    }
                };
                if let Some(why) = target.as_ref().and_then(|&(tx, rx, _)| {
                    clear::refused_on(&profiles, make.make.as_deref(), tx.into(), rx.into(), "")
                }) {
                    send(Event::ClearFailed(format!("not cleared: {why}")));
                    continue;
                }
                if make.chosen {
                    icarus_obd::audit::log(&format!("clear codes: {}", make.words()));
                }
                let make = make.make;
                live.clear();
                send(Event::Status("Saving a report before clearing...".into()));
                let saved = report::collect(e, &profiles, target.is_some())
                    .map_err(|x| x.to_string())
                    .and_then(|d| report::save(&d, None).map_err(|x| x.to_string()));
                let saved = match saved {
                    Ok(p) => p,
                    Err(m) => {
                        send(Event::ClearFailed(format!(
                            "not cleared: the report before clearing could not be saved ({m})"
                        )));
                        continue;
                    }
                };
                let result = match target {
                    None => clear::clear_obd(e).map(|ok| format!("Cleared: {}", ok.join(", "))),
                    Some((tx, rx, d)) => {
                        clear::clear_module(e, tx.into(), rx.into(), d, &profiles, make.as_deref())
                            .map(|_| format!("Cleared module {tx:03X}"))
                    }
                };
                let msg = match result {
                    Ok(msg) => msg,
                    // the clear's own checks and request: refused (the Read-Only switch, the battery, the engine) or failed
                    Err(m) => {
                        send(Event::ClearFailed(format!(
                            "{m} (the report from before is {})",
                            saved.display()
                        )));
                        continue;
                    }
                };
                match gather(e, &profiles) {
                    // ICA-183: the codes as read after the clear are the drive's start: one that comes back is new
                    Ok(mut info) => {
                        codes = crate::codecheck::CodeWatch::new(&info.codes_read, now());
                        info.connection = on;
                        send(Event::Cleared(
                            format!("{msg}. The report from before is {}.", saved.display()),
                            Box::new(info),
                        ))
                    }
                    Err(m) => send(Event::Failed(format!(
                        "{m} (the report from before is {})",
                        saved.display()
                    ))),
                }
            }
            Some(Cmd::Charging(secs, battery)) => {
                let Some(e) = elm.as_mut() else { continue };
                live.clear();
                send(Event::Status(format!(
                    "Measuring the battery and charging for {secs} s..."
                )));
                match icarus_obd::charging::check(e, secs, battery) {
                    Ok(c) => send(Event::Charging(c)),
                    Err(m) => send(Event::Failed(m)),
                }
            }
            Some(Cmd::Crank(setup)) => {
                // the test reads the voltage as fast as the adapter answers, for up to half a minute: not with a
                // recording's sweeps between its reads
                if recorder.is_some() {
                    send(Event::Crank(Err(
                        "a recording is on: stop Record drive first (the test reads only the voltage, as fast as the \
                         adapter answers)"
                            .into(),
                    )));
                    continue;
                }
                let Some(e) = elm.as_mut() else {
                    send(Event::Crank(Err("connect first".into())));
                    continue;
                };
                live.clear();
                send(Event::Crank(crank(e, &setup, vin.as_deref(), &send)));
            }
            Some(Cmd::SelfTests) => {
                let Some(e) = elm.as_mut() else { continue };
                live.clear();
                send(Event::Status("Reading the on-board test results...".into()));
                match icarus_obd::mode06::read(e) {
                    Ok(r) => send(Event::SelfTests(r)),
                    Err(x) => send(Event::Failed(x.to_string())),
                }
            }
            Some(Cmd::Health) => {
                let Some(e) = elm.as_mut() else { continue };
                live.clear();
                send(Event::Status(
                    "Health check: the module data's misfire counts...".into(),
                ));
                let profile = write_profile(&profiles, vin.as_deref(), e.bench_make().as_deref());
                // only the misfire counts' requests of the vehicle's module-data set, not the whole set
                let us = icarus_core::moddata::units::us_customary();
                let values = icarus_obd::vehicledata::read_values(
                    e,
                    &profiles,
                    &icarus_obd::health::misfire_value,
                    us,
                )
                .ok();
                let mut said = |t: &str| send(Event::Status(t.to_string()));
                send(Event::Health(
                    icarus_obd::health::check(e, profile, values.as_ref(), &mut said)
                        .map(|c| Box::new(icarus_obd::health::keep(c)))
                        .map_err(|x| x.to_string()),
                ));
            }
            Some(Cmd::Egr) => {
                let Some(e) = elm.as_mut() else {
                    send(Event::Egr(Err("No adapter connected.".into())));
                    continue;
                };
                live.clear();
                send(Event::Status("Reading the EGR system...".into()));
                send(Event::Egr(
                    icarus_obd::egr::check(e)
                        .map(Box::new)
                        .map_err(|x| x.to_string()),
                ));
            }
            Some(Cmd::Task(kind)) => {
                let Some(e) = elm.as_mut() else {
                    send(Event::Task(
                        kind,
                        vec!["Not connected: connect to your vehicle first.".into()],
                    ));
                    continue;
                };
                live.clear();
                use icarus_core::tasks::TaskKind;
                // ICA-258: every read of a task goes through the read-only guard the command's checks use
                let lines = match kind {
                    TaskKind::ReadIdentity => icarus_obd::taskrun::identity(
                        &mut icarus_obd::ecuswap::ReadLink::over(e, &[]),
                    ),
                    TaskKind::BeforeAfterFlash => {
                        send(Event::Status(
                            "Before a flash: watching the battery for a few seconds...".into(),
                        ));
                        // the readings are taken in the loop above, a second apart, with the other commands answered between
                        flash = Some(icarus_obd::taskrun::FlashBefore::new(6));
                        continue;
                    }
                    other => vec![format!("{} has nothing to read here.", other.title())],
                };
                send(Event::Task(kind, lines));
            }
            Some(Cmd::SettingsRead) => {
                let Some(e) = elm.as_mut() else { continue };
                live.clear();
                send(Event::Status("Reading the settings...".into()));
                let defs = vehicles::settings_for(
                    write_profile(&profiles, vin.as_deref(), e.bench_make().as_deref()),
                    vin.as_deref(),
                );
                send(Event::Settings(read_settings(e, &defs, vin.as_deref())));
                send(Event::Status(format!("{} setting(s) read.", defs.len())));
            }
            Some(Cmd::Service { def, on }) => {
                if let Err(why) = may_write(&on, connection.as_ref(), floor) {
                    send(Event::ServiceDone(Err(format!(
                        "{} did not run: {why}",
                        def.name
                    ))));
                    continue;
                }
                let Some(e) = elm.as_mut() else { continue };
                live.clear();
                let wired = e.wired();
                send(Event::Status(format!("Running {}...", def.name)));
                send(Event::ServiceDone(
                    icarus_obd::service::run(e, &def, wired).map(|status| {
                        if status.is_empty() {
                            format!("{}: done.", def.name)
                        } else {
                            format!("{}: done; the module answered {status}.", def.name)
                        }
                    }),
                ));
            }
            Some(Cmd::SettingChange { def, value, on }) => {
                // refused before the change and before the settings are read again: nothing goes out
                if let Err(why) = may_write(&on, connection.as_ref(), floor) {
                    send(Event::SettingDone(Err(format!(
                        "{} was not changed: {why}",
                        def.name
                    ))));
                    continue;
                }
                let Some(e) = elm.as_mut() else { continue };
                live.clear();
                // the port opened at connect, judged by its own device: a symlink moved since cannot make it wired
                let result = if !e.wired() {
                    Err("changing a setting writes the module's memory: connect through a wired adapter (a USB cable); this connection is not one Linux puts on USB (Bluetooth, Wi-Fi and built-in serial ports are not)".to_string())
                } else {
                    settings::log_for(vin.as_deref()).and_then(|log| match &value {
                        Some(v) => settings::change(e, &def, v, &log),
                        None => settings::undo(e, &def, &log),
                    })
                };
                let said = result.map(|c| match c {
                    None => format!("{}: already so, nothing written.", def.name),
                    Some(c) => format!(
                        "{}: {} -> {} (read back from the module). The value before is kept in the vehicle's Logs folder.",
                        def.name,
                        def.show(&c.before),
                        def.show(&c.after)
                    ),
                });
                send(Event::SettingDone(said));
                let defs = vehicles::settings_for(
                    write_profile(&profiles, vin.as_deref(), e.bench_make().as_deref()),
                    vin.as_deref(),
                );
                send(Event::Settings(read_settings(e, &defs, vin.as_deref())));
            }
            Some(Cmd::BusMark(_)) => {}
            Some(Cmd::BusStart(source, learning)) => {
                live.clear();
                // answers paired with requests by the profiles' answer IDs (VW's 714 answers on 77E)
                let mut a = icarus_obd::bus::Analyzer::watching(fence()).answering(&profiles);
                let t0 = Instant::now();
                let mut last_view = Instant::now();
                let link_state: std::cell::Cell<Option<icarus_obd::socketcan::LinkState>> =
                    Default::default();
                let mut captured: Vec<icarus_obd::canlog::Record> = Vec::new();
                let mut pending: Option<Cmd> = None;
                // keep watching? (a stop or any other command ends it; another command is handled afterwards)
                let mut go_on =
                    |a: &mut icarus_obd::bus::Analyzer, pending: &mut Option<Cmd>| -> bool {
                        match rx.try_recv() {
                            Ok(Cmd::BusStop) => return false,
                            Ok(Cmd::TestHold) => {}
                            Ok(Cmd::BusMark(label)) => a.mark(&label, t0.elapsed().as_secs_f64()),
                            Ok(other) => {
                                *pending = Some(other);
                                return false;
                            }
                            Err(_) => {}
                        }
                        if last_view.elapsed() >= Duration::from_millis(250) {
                            last_view = Instant::now();
                            let mut v = view(a, t0.elapsed().as_secs_f64(), true, None);
                            v.learning = learning;
                            v.link = link_state.get();
                            send(Event::Bus(Box::new(v)));
                        }
                        true
                    };
                // ICA-67: a CAN interface or an SLCAN adapter as written (`can0`, `can:can0`, `slcan:/dev/ttyACM0`),
                // opened for watching only (`connect::watch`: frames read, none sent; SLCAN listen-only); with none
                // chosen, the connection's own: an ELM327 adapter's monitor mode, or the CAN interface it is on, opened
                // again for reading beside it
                let own_can = source.is_none() && matches!(elm, Some(Conn::Own { .. }));
                let watched = source.clone().or_else(|| own_can.then(|| spec.clone()));
                let mut what = match &watched {
                    Some(w) => w.clone(),
                    None => format!("the adapter {spec}"),
                };
                let ended = match &watched {
                    Some(w) => match icarus_obd::connect::watch(w, &devices) {
                        Err(x) => Err(x),
                        Ok(mut watch) => {
                            what = watch.words();
                            a.load.bitrate = watch.bitrate();
                            let mut last_link = Instant::now() - Duration::from_secs(10);
                            let watched = loop {
                                match watch
                                    .read(Duration::from_millis(50), t0.elapsed().as_secs_f64())
                                {
                                    Ok(Some(f)) => {
                                        if captured.len() < CAPTURE_MAX {
                                            captured.push((&f).into());
                                        }
                                        a.add(&f)
                                    }
                                    Ok(None) => {}
                                    Err(x) => break Err(x.to_string()),
                                }
                                // the interface's own state and counters, read twice a second (no frame is sent)
                                if last_link.elapsed() >= Duration::from_millis(500) {
                                    last_link = Instant::now();
                                    link_state.set(watch.link_state());
                                    if let Some(l) = link_state.get().and_then(|l| l.bitrate) {
                                        a.load.bitrate = Some(l);
                                    }
                                }
                                if !go_on(&mut a, &mut pending) {
                                    break Ok("stopped".to_string());
                                }
                            };
                            // an SLCAN adapter's channel closed again, whatever ended the watch
                            let closed = watch.close();
                            watched.and_then(|w| closed.map(|()| w))
                        }
                    },
                    None => match elm.as_mut().and_then(Conn::elm_mut) {
                        None => Err(
                            "connect first, or choose a CAN interface or an SLCAN adapter".into(),
                        ),
                        Some(e) => {
                            let proto = e.protocol;
                            e.monitor(|line| {
                                if let Some(f) = icarus_obd::bus::parse_line(
                                    line,
                                    proto,
                                    t0.elapsed().as_secs_f64(),
                                ) {
                                    if captured.len() < CAPTURE_MAX {
                                        captured.push((&f).into());
                                    }
                                    a.add(&f);
                                }
                                go_on(&mut a, &mut pending)
                            })
                            .map_err(|x| x.to_string())
                        }
                    },
                };
                let ended = match ended {
                    Ok(how) => how,
                    Err(m) => {
                        // the session saved below says the watch ended early (when it had begun: not for "connect
                        // first" or an interface that would not open)
                        if a.frames > 0 {
                            a.lost(&m);
                        }
                        format!("could not watch: {m}")
                    }
                };
                // what still waits for its module's answer is noted as unanswered, not learned (ICA-221)
                a.finish();
                let mut last = view(&a, t0.elapsed().as_secs_f64(), false, Some(ended));
                last.learning = learning;
                last.link = link_state.get();
                last.capture = captured;
                if learning {
                    let vehicle = match vin.as_deref() {
                        Some(v) if v == icarus_obd::sim::VIN => "the simulated vehicle".to_string(),
                        Some(v) if icarus_obd::replay::vin_is_masked(v) => {
                            "a replayed capture".to_string()
                        }
                        Some(v) => garage::get(v)
                            .map(|d| d.name())
                            .or_else(|| vehicles::for_vin(&profiles, v).map(|p| p.name.clone()))
                            .unwrap_or_else(|| "a vehicle".into()),
                        None => "a vehicle that gave no VIN".into(),
                    };
                    let modules = vin
                        .as_deref()
                        .and_then(|v| Some(vehicles::for_vin(&profiles, v)?.for_vehicle(Some(v))))
                        .map(|p| vehicles::candidates(&p))
                        .unwrap_or_default();
                    let text = learning::session_text(&a, &what, &vehicle, &modules);
                    // nothing is learned from a guest's vehicle (ICA-172): the session is shown, not saved
                    last.saved = Some(
                        icarus_obd::guest::writes("a learning session")
                            .and_then(|()| garage::logs_dir(vin.as_deref()))
                            .and_then(|d| learning::save(&d, &text))
                            .map(|p| p.display().to_string()),
                    );
                    // each entry named on the Learning page and added names the session it was learned in (ICA-177)
                    if let Some(Ok(p)) = &last.saved {
                        learning::name_session(
                            std::path::Path::new(p),
                            &mut last.learned,
                            &mut last.settings,
                            &mut last.services,
                        );
                    }
                }
                send(Event::Bus(Box::new(last)));
                if let Some(c) = pending {
                    // the command that ended the watch is handled next
                    queued = Some(c);
                }
            }
            Some(Cmd::BusStop) => {}
            Some(Cmd::TestHold)
            | Some(Cmd::TestStop)
            | Some(Cmd::Battery)
            | Some(Cmd::BatteryKind(_))
            | Some(Cmd::Quit) => {}
            None if test.is_some() => {
                if last_hold.elapsed() > Duration::from_millis(500) {
                    end_test(&mut elm, &mut test, "the button was let go", &send);
                    continue;
                }
                let (Some(e), Some(r)) = (elm.as_mut(), test.as_mut()) else {
                    continue;
                };
                if let Err(why) = actuator::keep(e, r) {
                    end_test(&mut elm, &mut test, &why, &send);
                    continue;
                }
                if let Some(pid) = r
                    .def
                    .watch
                    .filter(|_| last_watch.elapsed() >= Duration::from_millis(250))
                {
                    last_watch = Instant::now();
                    if let Ok(v) = j1979::read(e, pid) {
                        if let Some(x) = v.iter().find(|x| x.from == "7E8").or(v.first()) {
                            send(Event::TestReading(x.value));
                        }
                    }
                }
            }
            // ICA-180: no module has answered the window's reads for a while: parked, nothing more asked of the vehicle
            None if !parked && elm.is_some() && now() - answered >= PARKED_AFTER => {
                parked = true;
                // the first look at once; anything a module answers from now on ends the parking (the loop's top)
                looked = now() - PARKED_LOOK;
                probed = now() - PARKED_LOOK;
                look_failures = 0;
                low_seen = false;
                charger_said = false;
                answers_seen = elm.as_ref().map_or(0, Conn::answered);
                // the gauges' next readings start afresh, what was said kept (ICA-183)
                reds.restart();
                send(Event::Parked(true));
                let said = recorder
                    .as_ref()
                    .and_then(|r| r.silence().map(str::to_string))
                    .or(live_silence.clone());
                send(Event::Status(parked_words(
                    battery,
                    said.as_deref(),
                    crate::conn::reads_battery_of(elm.as_ref(), &spec),
                )));
            }
            // (parked with the adapter held for a charger being opened again: the arm above)
            None if parked && !(elm.is_none() && lost) => {
                let t = now();
                let closed = recorder.as_mut().map(|r| r.idle(t, Stop::Silent));
                if let Some(c) = closed {
                    said_closed(c, &mut recorder, &mut notifier, &send);
                }
                let Some(e) = elm.as_mut() else {
                    // the adapter is gone: the recording opens it again (ICA-112), and the next answer ends the parking
                    parked = false;
                    send(Event::Parked(false));
                    continue;
                };
                // the battery every PARKED_LOOK, or every RECORDING_LOOK while a recording waits (an adapter command,
                // nothing on the bus), so the next drive's start is not missed; the engine speed request every
                // PARKED_LOOK
                let every = if recorder.is_some() {
                    RECORDING_LOOK
                } else {
                    PARKED_LOOK
                };
                if t - looked < every {
                    pause(PARKED_STEP);
                    continue;
                }
                looked = t;
                let level = icarus_obd::charging::charging_level(battery);
                let read = e.read_voltage();
                let volts = read.as_ref().ok().copied().flatten();
                // ICA-237 review: the adapter held for a charger is opened again as a connection when the battery rises
                // over the charger's (the engine's charge), reaches the charging level from under it, or the backed-off
                // wait is over, so an adapter stuck with the engine running is still reset
                if quiet {
                    // the battery moving 0.3 V either way gives the 2 s look five minutes more
                    if let Some(v) = volts.filter(|v| {
                        quick_volts
                            .is_some_and(|q| (v - q).abs() >= icarus_obd::drive::CHARGER_RISE)
                    }) {
                        quick_volts = Some(v);
                        quick_until = t + QUICK_LOOKS;
                    }
                    let rose = volts.filter(|v| reopens.rose(*v));
                    if let Some(v) = rose {
                        send(Event::Status(format!(
                            "The battery rose to {v:.1} V, the engine's charge rather than a charger's: opening the \
                             adapter again."
                        )));
                    }
                    if rose.is_some()
                        || reopens.due(t)
                        || volts.is_some_and(|v| v >= level && low_seen)
                    {
                        elm = None;
                        quiet = false;
                        lost = true;
                        reopened = t - REOPEN.as_secs_f64();
                        continue;
                    }
                }
                // the engine speed request every PARKED_LOOK; every RECORDING_LOOK while a recording waits on the
                // adapter held for a charger with the battery at the running level (an engine running behind a stuck
                // CAN side is caught as soon as it answers), for QUICK_LOOKS after it was held or the battery moved: a
                // charger's night is looked at as any parked vehicle is
                let probe_every = if quiet
                    && recorder.is_some()
                    && t < quick_until
                    && volts.is_some_and(|v| v >= icarus_obd::drive::running_volts())
                {
                    RECORDING_LOOK
                } else {
                    PARKED_LOOK
                };
                // the battery, then (it not at the charging level, and the engine speed request due) one engine speed
                // request: any answer to it ends the parking, since nothing answered before (the key on, the engine
                // running or not)
                // the battery at the charging level counts only as a rise from under it since parking: one held there
                // from the start (a charger or maintainer, or the surface charge just after a drive) is no start
                let look = match read {
                    Ok(Some(v)) if v >= level && low_seen => Look::Charging(v),
                    Ok(v) => {
                        look_failures = 0;
                        match v {
                            Some(v) if v >= level => {
                                if !reopens.after_let_go()
                                    && !std::mem::replace(&mut charger_said, true)
                                {
                                    send(Event::Status(format!(
                                        "The battery reads {v:.1} V with nothing answering: a charger or maintainer \
                                         on it, or the charge left from the drive. The window reads the vehicle \
                                         again when anything answers, or when the battery has been under {level:.1} V \
                                         at a look and reaches it again."
                                    )));
                                }
                            }
                            Some(_) => low_seen = true,
                            None => {}
                        }
                        if t - probed < probe_every {
                            Look::Asleep
                        } else {
                            probed = t;
                            match j1979::read(e, 0x0C) {
                                Ok(r) if !r.is_empty() => Look::Answered(r[0].value),
                                Err(ObdError::Io(x)) => Look::Gone(x.to_string()),
                                _ => Look::Asleep,
                            }
                        }
                    }
                    Err(x) => {
                        look_failures += 1;
                        if matches!(x, ObdError::Io(_)) || look_failures >= GLITCHES {
                            Look::Gone(x.to_string())
                        } else {
                            Look::Asleep
                        }
                    }
                };
                match look {
                    Look::Asleep => pause(PARKED_STEP),
                    Look::Charging(v) => {
                        parked = false;
                        answered = t;
                        send(Event::Parked(false));
                        send(Event::Status(format!(
                            "The battery reads {v:.1} V: the engine runs, so the window reads the vehicle again."
                        )));
                    }
                    Look::Answered(rpm) => {
                        parked = false;
                        answered = t;
                        reopens.answered();
                        send(Event::Parked(false));
                        send(Event::Status(format!(
                            "The engine computer answered ({rpm:.0} rpm) after the silence: the window reads the \
                             vehicle again."
                        )));
                    }
                    Look::Gone(why) => {
                        // a dead link is not a sleeping vehicle: the adapter is let go, as a recording's sweeps let it go
                        parked = false;
                        send(Event::Parked(false));
                        elm = None;
                        quiet = false;
                        connection = None;
                        reopened = now();
                        if recorder.is_some() {
                            lost = true;
                            send(Event::Status(format!(
                                "The adapter stopped answering while parked ({why}): the recording goes on once it \
                                 is back."
                            )));
                        } else {
                            vin = None;
                            calibration = None;
                            live.clear();
                            send(Event::Status(format!(
                                "The adapter stopped answering while parked ({why})."
                            )));
                            send(Event::Disconnected);
                        }
                    }
                }
            }
            // ICA-183: a drive going on (live values read, or a recording) with the vehicle answering it, not parked: its
            // codes read again every codecheck::EVERY, through the Vehicle page's code read, each one not seen on this
            // connection said once
            None if elm.is_some()
                && !quiet
                && (recorder.is_some() || !live.is_empty())
                && now() - answered <= crate::codecheck::FRESH
                && codes.due(now()) =>
            {
                let t = now();
                let Some(e) = elm.as_mut() else { continue };
                // a device set to listen only since it connected (the Settings page's device list) is asked nothing
                if crate::devices::Roles::load().may_talk(&spec).is_err() {
                    codes.skipped(t);
                    continue;
                }
                let found = match read_codes(e) {
                    Ok(f) => f,
                    Err(_) => {
                        codes.skipped(t);
                        continue;
                    }
                };
                let new = codes.read(&found, t);
                let profile = vin.as_deref().and_then(|v| vehicles::for_vin(&profiles, v));
                codes_said(new, profile, &mut notifier, &send);
            }
            // the adapter let go while recording (ICA-112), or for the engine shown running with nothing answering the
            // live values (ICA-237): opened again every REOPEN, the same recording going on once it answers (a new
            // connection, so no earlier confirmation carries over)
            None if elm.is_none() && (lost || recorder.is_some()) => {
                let t = now();
                // (parked, the adapter held for a charger is being opened again: its part was closed as silent)
                if recorder.is_some() && !parked {
                    notifier.tick(t);
                    // the adapter is gone: a stop that lasts closes the recording's file (ICA-180)
                    let closed = recorder.as_mut().map(|r| r.idle(t, Stop::NoAdapter));
                    if let Some(c) = closed {
                        said_closed(c, &mut recorder, &mut notifier, &send);
                        if recorder.is_none() {
                            continue;
                        }
                    }
                }
                if t - reopened < REOPEN.as_secs_f64() || spec.is_empty() {
                    pause(Duration::from_millis(80));
                    continue;
                }
                reopened = t;
                // only the device this worker last connected to (`spec`, the one the window gated or I chose): never
                // another, so the gate for what is opened by itself (ICA-233: `devices::may_open_by_itself`) has nothing
                // to ask here. Still, a device set to listen only since (the Settings page's device list) is not opened
                // again to talk through, as `Cmd::Connect` would not open it (ICA-80); and with no recording of this
                // window's, a real adapter is not opened while another program records (the recording lock, ICA-233;
                // while this window records, the lock is its own)
                let refused = crate::devices::Roles::load()
                    .may_talk(&spec)
                    .and_then(|()| {
                        if recorder.is_none()
                            && !icarus_obd::port::is_simulated(&spec)
                            && icarus_obd::reclock::held()
                        {
                            Err(format!(
                                "{}: another program records this vehicle",
                                icarus_obd::reclock::BUSY
                            ))
                        } else {
                            Ok(())
                        }
                    })
                    .err();
                reopens.tried();
                // a new connection: no bench make carries over (ICA-222)
                let opened = match &refused {
                    Some(why) => Err(why.clone()),
                    None => connect(open, &spec, &profiles, None),
                };
                match opened {
                    Ok((mut e, mut info)) => {
                        if recorder.as_ref().is_some_and(|r| r.vin != info.vin) {
                            stop_recording(&mut recorder, &mut notifier, &send);
                        }
                        // ICA-183: the same vehicle (its VIN, or no VIN read either time on this same adapter) keeps
                        // the codes seen and the gauges said; a code its connection read that was not seen (set while
                        // the adapter was gone) is said now, as the drive's check would
                        let same = vin == info.vin;
                        let new_codes = if same {
                            reds.restart();
                            codes.read(&info.codes_read, now())
                        } else {
                            reds.clear();
                            codes = crate::codecheck::CodeWatch::new(&info.codes_read, now());
                            Vec::new()
                        };
                        offered = info.live.clone();
                        vin = info.vin.clone();
                        connections += 1;
                        info.connection = Connection {
                            number: connections,
                            vin: vin.clone(),
                        };
                        connection = Some(info.connection.clone());
                        if let Some(v) = vin.as_deref() {
                            if let Ok(p) = icarus_obd::record::path(v) {
                                e.remember(&icarus_obd::record::load_in(&p));
                            }
                        }
                        // a new connection: its own read of the calibration (ICA-113)
                        let read = icarus_obd::calibration::read_and_keep(&mut e, vin.as_deref());
                        calibration = read.line;
                        glitches = 0;
                        // a connection made: the vehicle answered it, nothing counted toward a charger (ICA-237)
                        reopens.answered();
                        reopen_failures = 0;
                        answers_seen = e.answered();
                        drop_flash(&mut flash, &send);
                        elm = Some(e);
                        quiet = false;
                        lost = false;
                        answered = now();
                        if std::mem::take(&mut parked) {
                            send(Event::Parked(false));
                        }
                        send(Event::Connected(Box::new(info)));
                        if let Some(c) = read.said {
                            send(Event::Status(c));
                        }
                        let profile = vin.as_deref().and_then(|v| vehicles::for_vin(&profiles, v));
                        codes_said(new_codes, profile, &mut notifier, &send);
                    }
                    // ICA-237: opened again and again with nothing answering, the battery at the charging level: a
                    // charger's, so the adapter is opened without the vehicle and held, and the window parks, rather
                    // than open it again every few seconds all night
                    Err(why) => {
                        // (ICA-67: never on a link that reads no battery: no reading is no charger)
                        let quietly = if reopens.charger()
                            && crate::conn::reads_battery_of(elm.as_ref(), &spec)
                            && refused.is_none()
                        {
                            protocol
                                .ok_or_else(|| "no protocol known".to_string())
                                .and_then(|p| open_quietly(&spec, p))
                                .ok()
                        } else {
                            None
                        };
                        if let Some(mut e) = quietly {
                            let volts = e.measure_voltage();
                            if reopens.held(now(), volts) {
                                quick_until = now() + QUICK_LOOKS;
                                quick_volts = volts;
                                let said = recorder
                                    .as_ref()
                                    .and_then(|r| r.silence().map(str::to_string))
                                    .or(live_silence.clone());
                                send(Event::Status(format!(
                                    "{}: the window parks, holding the adapter, and opens it again now and then (after \
                                     {:.0} s, then twice as long each time up to {:.0} minutes) in case it is stuck.",
                                    capitalized(&icarus_obd::drive::charger_words(volts, said.as_deref())),
                                    icarus_obd::drive::HELD_FIRST.as_secs_f64(),
                                    icarus_obd::drive::HELD_MOST.as_secs_f64() / 60.0
                                )));
                            }
                            reopen_failures = 0;
                            answers_seen = e.answered();
                            drop_flash(&mut flash, &send);
                            elm = Some(e);
                            quiet = true;
                            lost = false;
                            // parked at once (and still, after an opening of the adapter held): nothing has answered
                            // since it was let go
                            if !parked {
                                answered = now() - PARKED_AFTER;
                            }
                        } else if recorder.is_none() {
                            // ICA-237 review: the live values' adapter that does not come back is let go, so the
                            // window's own tries, switching and unplug handling take over (ICA-233)
                            reopen_failures += 1;
                            if reopen_failures >= icarus_obd::drive::CHARGER_REOPENS {
                                reopen_failures = 0;
                                lost = false;
                                quiet = false;
                                reopens = Default::default();
                                vin = None;
                                calibration = None;
                                live.clear();
                                if std::mem::take(&mut parked) {
                                    send(Event::Parked(false));
                                }
                                send(Event::Status(format!(
                                    "The adapter did not open again ({why}): the window lets it go."
                                )));
                                send(Event::Disconnected);
                            }
                        }
                    }
                }
            }
            None if recorder.is_some() => {
                let t = now();
                notifier.tick(t);
                let Some(e) = elm.as_mut() else { continue };
                let on = e.protocol().number();
                let r = recorder.as_mut().expect("recording");
                r.set_charger(reopens.charger() && crate::conn::reads_battery_of(Some(&*e), &spec));
                let swept = r.sweep(e, &live, t);
                match swept {
                    Ok(mut s) => {
                        glitches = 0;
                        if !s.values.is_empty() {
                            answered = t;
                            reopens.answered();
                        }
                        said_closed(Ok(s.closed.take()), &mut recorder, &mut notifier, &send);
                        let Some(r) = recorder.as_mut() else { continue };
                        for (pid, value) in &s.values {
                            send(Event::Reading {
                                pid: *pid,
                                value: *value,
                                at: t,
                            });
                            red_said(&mut reds, *pid, *value, t, &mut notifier, &send);
                        }
                        for (pid, o) in std::mem::take(&mut s.others) {
                            send(Event::Others(pid, o));
                        }
                        for n in std::mem::take(&mut s.notes) {
                            send(Event::Status(n));
                        }
                        if let Some(rate) = s.rate.take() {
                            send(Event::Status(rate.clone()));
                            send(Event::Recording(Rec::Said(rate)));
                        }
                        if let Some(p) = s.new_part.take() {
                            let file = p
                                .file_name()
                                .map(|f| f.to_string_lossy().into_owned())
                                .unwrap_or_default();
                            send(Event::Status(match s.resumed {
                                Some((was, by)) => format!(
                                    "{}: the recording goes on in {file}.",
                                    capitalized(&was.ended_by(by))
                                ),
                                None if r.closed.is_empty() => format!("Recording to {file}."),
                                None => {
                                    format!(
                                        "The engine started again: recording goes on in {file}."
                                    )
                                }
                            }));
                            send(Event::Recording(Rec::Started {
                                path: p,
                                values: r.values(),
                            }));
                        }
                        if s.row {
                            notifier.row(t, s.running() == Some(false));
                            send(Event::Recording(Rec::Rows(r.rows)));
                        } else {
                            // nothing answered (the ignition off?): not at full speed
                            pause(Duration::from_millis(150));
                        }
                    }
                    // the recording's own file, not the adapter: the recording ends, said (the adapter is kept)
                    Err(SweepError::File(why)) => {
                        file_failed(&why, &mut recorder, &mut notifier, &send)
                    }
                    // no answer with the engine shown running: the adapter's trouble, opened again after GLITCHES
                    Err(err @ SweepError::Running { .. }) => {
                        glitches += 1;
                        if glitches >= GLITCHES {
                            // counted (ICA-237): opened again and again with nothing answering, a charger is taken
                            reopens.let_go();
                            protocol = Some(on);
                            elm = None;
                            quiet = false;
                            connection = None;
                            lost = true;
                            reopened = now();
                            send(Event::Status(format!(
                                "{}: opening the adapter again; the recording goes on once it answers.",
                                capitalized(&err.to_string())
                            )));
                        } else {
                            pause(Duration::from_millis(150));
                        }
                    }
                    Err(SweepError::Link(err)) => {
                        glitches += 1;
                        if matches!(err, ObdError::Io(_)) || glitches >= GLITCHES {
                            elm = None;
                            quiet = false;
                            connection = None;
                            lost = true;
                            reopened = now();
                            send(Event::Status(format!(
                                "The adapter stopped answering ({err}): the recording goes on once it is back."
                            )));
                        } else {
                            pause(Duration::from_millis(150));
                        }
                    }
                }
            }
            None => {
                let Some(e) = elm.as_mut() else { continue };
                if let Some(why) = live_battery.stops(e) {
                    live.clear();
                    send(Event::LowBattery(lowbattery::level(e).words()));
                    send(Event::Failed(format!("Live values {why}.")));
                    continue;
                }
                // up to six values a request on CAN (j1979::read_many); a vehicle that answers none (asleep: every
                // request NO DATA, which read_many gives as no readings) is not asked at full speed
                let mut others = Vec::new();
                match j1979::read_many_with(e, &live, &mut others) {
                    Ok(all) => {
                        let t = now();
                        let mut any = false;
                        for (pid, r) in all {
                            if let Some(x) = r.iter().find(|x| x.from == "7E8").or(r.first()) {
                                any = true;
                                send(Event::Reading {
                                    pid,
                                    value: x.value,
                                    at: t,
                                });
                                red_said(&mut reds, pid, x.value, t, &mut notifier, &send);
                            }
                            let o = icarus_obd::j1979_parts::preferred(&others, pid);
                            if !o.is_empty() {
                                any = true;
                                send(Event::Others(pid, o.to_vec()));
                            }
                        }
                        live_answering = any;
                        if any {
                            answered = t;
                            reopens.answered();
                            live_glitches = 0;
                            live_silence = None;
                        } else {
                            pause(Duration::from_millis(150));
                        }
                    }
                    // no answer at all (a key off's CAN error among them): the vehicle asleep, not a failure; but CAN
                    // ERROR or UNABLE TO CONNECT with the engine shown running (it answered the read before, or the
                    // battery is at the charging level) is the adapter's trouble, and it is opened again
                    Err(err) if err.is_silence() => {
                        live_silence = Some(icarus_obd::drive::said_by_adapter(&err));
                        let volts = (!matches!(err, ObdError::NoData))
                            .then(|| e.measure_voltage())
                            .flatten();
                        // the battery at the charging level shows the engine running unless it is taken for a
                        // charger's (ICA-237)
                        let shown = !matches!(err, ObdError::NoData)
                            && (std::mem::take(&mut live_answering)
                                || (!reopens.charger()
                                    && volts
                                        .is_some_and(|v| v >= icarus_obd::drive::running_volts())));
                        if shown {
                            live_glitches += 1;
                        }
                        if shown && live_glitches >= GLITCHES {
                            let why = SweepError::Running { volts, error: err };
                            live_glitches = 0;
                            // opened again by the worker, as a recording's adapter is, and counted (ICA-237): opened
                            // again and again with nothing answering, a charger is taken and the window parks
                            reopens.let_go();
                            protocol = Some(e.protocol().number());
                            elm = None;
                            quiet = false;
                            connection = None;
                            lost = true;
                            reopened = now();
                            send(Event::Status(format!(
                                "{}: opening the adapter again.",
                                capitalized(&why.to_string())
                            )));
                        } else {
                            pause(Duration::from_millis(150));
                        }
                    }
                    Err(err) => {
                        live.clear();
                        send(Event::Failed(err.to_string()));
                    }
                }
            }
        }
    }
}

/// What a parked worker's look found (ICA-180).
enum Look {
    /// Nothing answered, and the battery is under the charging level.
    Asleep,
    /// The battery at the charging level: the engine runs.
    Charging(f64),
    /// The engine computer answered the look's engine speed request (rpm).
    Answered(f64),
    /// The adapter is gone (its link failed, or it failed `GLITCHES` looks in a row): why.
    Gone(String),
}

/// What the window says when it parks (ICA-180): why (with what the adapter said in place of an answer, `said`), what
/// it still sends, and how to read the vehicle again. A link that reads no battery (`reads_battery` false: a SocketCAN
/// interface, ICA-67) parks on silence alone, and says so.
fn parked_words(
    battery: icarus_obd::charging::Battery,
    said: Option<&str>,
    reads_battery: bool,
) -> String {
    if !reads_battery {
        return format!(
            "Parked: no module has answered for {PARKED_AFTER:.0} s{}, so the window stops asking for values. This \
             connection reads no battery voltage (a CAN interface has no ATRV), so the window parks on the silence \
             alone: every {PARKED_LOOK:.0} s it asks the engine computer for engine speed once, and reads again when \
             anything answers. To read now: stop and start Live data, start a recording, or run any read (Scan, a \
             report).",
            said.map(|s| format!(" (the link says {s})"))
                .unwrap_or_default(),
        );
    }
    format!(
        "Parked: no module has answered for {PARKED_AFTER:.0} s{}, so the window stops asking for values. Every \
         {PARKED_LOOK:.0} s it reads the battery (ATRV; every {RECORDING_LOOK:.0} s while a recording waits) and asks the \
         engine computer for engine speed once; it reads \
         again when the battery reaches {:.1} V (the charging level for {}) or anything answers. Those looks may keep \
         an STN adapter such as the MX+ from sleeping (not checked on one). To read now: stop and start Live data, \
         start a recording, or run any read (Scan, a report).",
        said.map(|s| format!(" (the adapter says {s})"))
            .unwrap_or_default(),
        icarus_obd::charging::charging_level(battery),
        battery.name()
    )
}

use icarus_obd::drive::capitalized;

/// The codes new on this connection said (ICA-183), each once: in the status line and as a notice with no tone, with
/// what it means (`profile`: the vehicle's, for a maker's code).
fn codes_said(
    new: Vec<crate::codecheck::Found>,
    profile: Option<&Profile>,
    notifier: &mut icarus_obd::notify::Notifier,
    send: &dyn Fn(Event),
) {
    for (kind, module, code) in new {
        let meaning = icarus_obd::dtc::explain_for(&code, profile, &Default::default())
            .ok()
            .and_then(|i| i.text)
            .map(|m| format!(": {m}"))
            .unwrap_or_default();
        let text = format!("{code} ({kind}, {module}){meaning}");
        // the notice first, as `red_said` has it: whoever sees the status line finds the notice already given
        notifier.notice("New trouble code", &text);
        send(Event::Status(format!(
            "A new trouble code during the drive: {text}. Scan my vehicle reads it with the rest."
        )));
    }
}

/// A reading of `pid` at `t` seen by the trail gauges' watch (ICA-183): one held in its red band for `gauges::RED_FOR`
/// is said with a warning (the tone and a critical notice, as the settings allow) and in the status line.
fn red_said(
    reds: &mut crate::gauges::RedWatch,
    pid: u8,
    value: f64,
    t: f64,
    notifier: &mut icarus_obd::notify::Notifier,
    send: &dyn Fn(Event),
) {
    if reds.see(pid, value, t) {
        let (title, text) = crate::gauges::red_words(pid, value);
        notifier.warning(&title, &text);
        send(Event::Status(format!("{title}: {text}")));
    }
}

/// What the recording says when its file was closed for a stop (ICA-180: `Recorder::start_closing`); a file that
/// could not be closed ends the recording (`file_failed`).
fn said_closed(
    closed: Result<Option<(std::path::PathBuf, Stop)>, String>,
    recorder: &mut Option<icarus_obd::drive::Recorder>,
    notifier: &mut icarus_obd::notify::Notifier,
    send: &dyn Fn(Event),
) {
    match closed {
        Ok(Some((p, why))) => {
            // what the adapter said in place of an answer, with a silence
            let said = recorder
                .as_ref()
                .and_then(|r| r.silence())
                .filter(|_| why == Stop::Silent)
                .map(|s| format!(", the adapter saying {s},"))
                .unwrap_or_default();
            let line = format!(
                "{}{said} for {} s: {} is closed, and the recording goes on in a new file when that ends. Record \
                 drive stays on, keeping the recording lock and the computer awake.",
                capitalized(why.words()),
                icarus_obd::drive::STOPPED_CLOSE.as_secs(),
                p.file_name()
                    .map(|f| f.to_string_lossy().into_owned())
                    .unwrap_or_default()
            );
            send(Event::Status(line.clone()));
            send(Event::Recording(Rec::Said(line)));
        }
        Ok(None) => {}
        Err(why) => file_failed(&why, recorder, notifier, send),
    }
}

/// The recording's file could not be made, written or closed (ICA-180): the recording ends (what it wrote is kept as
/// far as it got), said in the status line and as a failed recording; the adapter stays connected.
fn file_failed(
    why: &str,
    recorder: &mut Option<icarus_obd::drive::Recorder>,
    notifier: &mut icarus_obd::notify::Notifier,
    send: &dyn Fn(Event),
) {
    if let Some(r) = recorder.take() {
        let (rows, name) = (r.rows, r.name());
        let _ = r.close();
        notifier.stopped(rows, &name);
    }
    // said once: the window's line for a failed recording begins "The recording ended:"
    let said = format!("its file could not be written ({why})");
    send(Event::Status(format!("The recording stopped: {said}")));
    send(Event::Recording(Rec::Failed(said)));
}

/// A cranking test's result and where it was kept (or why not), or why it did not run.
pub type CrankResult = Result<(icarus_obd::crank::Crank, Result<String, String>), String>;

/// The cranking test on the open connection (ICA-182), its steps said as status lines, and the result kept in the
/// vehicle's folder by `crank::keep`'s rules (none for a stand-in, a VIN that names no vehicle or a guest session).
fn crank(
    e: &mut dyn Link,
    setup: &icarus_obd::crank::Setup,
    vin: Option<&str>,
    send: &dyn Fn(Event),
) -> CrankResult {
    use icarus_obd::crank;
    send(Event::Status(format!(
        "Cranking test: checking the engine is off ({} s)...",
        crank::OFF_FOR
    )));
    let t0 = Instant::now();
    let c = crank::run(
        e,
        setup,
        &mut || t0.elapsed().as_secs_f64(),
        &mut std::thread::sleep,
        &mut |l| send(Event::Status(l.to_string())),
    )?;
    let kept = if c.verdict == crank::Verdict::NoStart {
        Err("no start came, so nothing was kept".to_string())
    } else {
        crank::keep(vin, e.stand_in(), &c).map(|p| p.display().to_string())
    };
    Ok((c, kept))
}

/// Starts a recording on the open connection: the values the vehicle offers, its module data (the set chosen as `icarus obd
/// data` chooses it; none when no set fits, said), the GPS when asked; and what to say about it.
fn start_recording(
    e: &mut dyn Link,
    offered: &[u8],
    profiles: &[Profile],
    how: &RecordStart,
    vin: Option<String>,
    calibration: Option<String>,
    run: &[icarus_obd::moddata::VariantChoice],
) -> Result<(icarus_obd::drive::Recorder, Vec<String>), String> {
    use icarus_obd::moddata::{self, Pacer};
    let mut notes = Vec::new();
    // module data's pacer, stopping for nothing but the recording's end (this recording owns the adapter)
    fn never() -> Option<String> {
        None
    }
    // the variant files chosen on this connection (ICA-184); a module none of whose files is picked is said, not recorded
    let modules = match icarus_obd::vehicledata::choose_for_with(e, profiles, run) {
        Ok(c) => {
            notes.push(format!(
                "Recording module data from the set {} too (the watched values every sweep, the rest in turn, its answers kept).",
                c.set.set.name
            ));
            notes.extend(c.notes.iter().map(|n| format!("Module data: {n}")));
            notes.extend(
                icarus_obd::vehicledata::unrecorded(&c.asks)
                    .into_iter()
                    .map(|n| format!("Module data: {n}")),
            );
            Some(
                icarus_obd::drive::Modules::new(
                    c.set,
                    c.scope,
                    Pacer::new(Instant::now, std::thread::sleep, never).with_gap(moddata::MIN_GAP),
                )
                .checked_on(&c.state)
                .watching(&how.watch)
                .watching_slow(&how.watch_slow),
            )
        }
        Err(why) => {
            notes.push(format!("Recording standard values only: {why}"));
            None
        }
    };
    let dir = icarus_obd::drivelog::folders()
        .into_iter()
        .next()
        .ok_or("no home folder")?;
    let plan = icarus_obd::drive::Plan {
        offered: offered.to_vec(),
        adapter: icarus_obd::link::Link::adapter(e),
        stand_in: icarus_obd::link::Link::stand_in(e),
        modules,
        gps: how.gps.clone(),
        accel: None,
        settings_error: how.settings_error.clone(),
        // the GPS setting (ICA-234): one that does not open, or has no fix, is said and never holds the drive up
        dir,
        keep_awake: !cfg!(test),
        // the garage folder's name for the file's vehicle line (a test reads no garage of the home's)
        vehicle: vin
            .as_deref()
            .filter(|_| !cfg!(test))
            .and_then(icarus_obd::garage::folder_label),
        // the tank it runs on, from the vehicle's fuel log as each part begins (ICA-211)
        fuel: Some(icarus_obd::fuel::source(vin.clone())),
        // the tune it runs on (ICA-113): the line the connection's one read gave, not asked again here
        calibration,
        vin,
    };
    // ICA-180: the first file made with the first row; a file closed through a stop that lasts, the next when it ends
    let r = icarus_obd::drive::Recorder::start_closing(
        plan,
        PRUNE_AFTER_S,
        icarus_obd::drive::STOPPED_CLOSE,
    )?;
    Ok((r, notes))
}

/// Ends a recording, its file closed; says so (and how many rows), or why it could not be closed.
fn stop_recording(
    recorder: &mut Option<icarus_obd::drive::Recorder>,
    notifier: &mut icarus_obd::notify::Notifier,
    send: &impl Fn(Event),
) {
    let Some(r) = recorder.take() else { return };
    let (rows, name) = (r.rows, r.name());
    notifier.stopped(rows, &name);
    send(Event::Recording(match r.close() {
        Ok(paths) => Rec::Stopped { rows, paths },
        Err(e) => Rec::Failed(format!("the recording's file was not closed cleanly: {e}")),
    }));
}

/// Ends a running test: control handed back, the session left; says so either way.
/// ICA-258: a check before a flash belongs to the connection it began on; when that is replaced or dropped the check ends
/// with a note, so its report is never made from another adapter's readings.
fn drop_flash(flash: &mut Option<icarus_obd::taskrun::FlashBefore>, send: &impl Fn(Event)) {
    if flash.take().is_some() {
        send(Event::Task(
            icarus_core::tasks::TaskKind::BeforeAfterFlash,
            vec!["The connection changed during the check: connect again and run it again.".into()],
        ));
    }
}

fn end_test(
    elm: &mut Option<Conn>,
    test: &mut Option<actuator::Running>,
    why: &str,
    send: &impl Fn(Event),
) {
    let Some(mut r) = test.take() else { return };
    let name = r.def.name.clone();
    let res = match elm.as_mut() {
        Some(e) => actuator::stop(e, &mut r, why),
        None => Err("the adapter is gone".into()),
    };
    let why = match res {
        Ok(()) => format!("{why}; control is back with the module"),
        Err(m) => format!("{why}; handing control back failed ({m}): the module takes it back by itself within seconds"),
    };
    send(Event::TestStopped { name, why });
}

/// The adapter `spec` opened (`open`), with the bench make `bench` named for it (ICA-222: kept only when its VIN reads
/// blank; otherwise the Info's make says why not), and the Vehicle page's information.
fn connect(
    open: &dyn Fn(&str) -> Result<Conn, String>,
    spec: &str,
    profiles: &[Profile],
    bench: Option<&str>,
) -> Result<(Conn, Info), String> {
    let mut elm = open(spec)?;
    let refused = bench.and_then(|m| icarus_obd::benchmake::bind(&mut elm, profiles, m).err());
    let mut info = gather(&mut elm, profiles)?;
    if let Some(why) = refused {
        info.make = Err(why);
    }
    // the link keeps the make only when what the window says (gather's own VIN read) uses it: a VIN that read blank for
    // the binding and then something else must not leave a make on the link the window says it is not using
    if !matches!(&info.make, Ok(m) if m.chosen) {
        elm.keep_bench_make(None);
    }
    Ok((elm, info))
}

/// The make a clear confirmed on the connection `on` follows (ICA-222 review), read on the live link now: the VIN read
/// again must be the one the clear was confirmed for, and the make is the one that VIN picks, or the bench make kept on
/// this connection where it reads blank (`benchmake::for_vin`, as every other write asks it). Only the VIN is read.
fn clear_make(
    e: &mut dyn Link,
    profiles: &[Profile],
    on: &Connection,
) -> Result<icarus_obd::benchmake::WriteMake, String> {
    let now = j1979::vin(e).map_err(|x| x.to_string());
    if now.as_ref().is_ok_and(|v| *v != on.vin) {
        icarus_obd::audit::log(
            "clear refused: the VIN read differently than when it was confirmed",
        );
        return Err(
            "the vehicle's VIN reads differently now than when the clear was confirmed; nothing was sent: ask again"
                .into(),
        );
    }
    let m = icarus_obd::benchmake::for_vin(profiles, now, e.bench_make().as_deref())?;
    Ok(m)
}

/// The profile a vehicle with `vin` is written (and its tests, settings and routines listed) as: its VIN's, or the bench
/// make kept on its connection (`bench`) where its VIN reads blank (ICA-222); none when the two disagree or neither names
/// one.
fn write_profile<'a>(
    profiles: &'a [Profile],
    vin: Option<&str>,
    bench: Option<&str>,
) -> Option<&'a Profile> {
    let m = icarus_obd::benchmake::for_vin(profiles, Ok(vin.map(str::to_string)), bench).ok()?;
    profiles
        .iter()
        .find(|p| Some(p.id.as_str()) == m.make.as_deref())
}

/// The kinds of code read, in their order, as the Vehicle page names them.
const CODE_KINDS: [(DtcKind, &str); 3] = [
    (DtcKind::Stored, "stored"),
    (DtcKind::Pending, "pending"),
    (DtcKind::Permanent, "permanent"),
];

/// The codes the modules report, stored, pending and permanent (services 03, 07 and 0A, reads only): (kind, module,
/// codes) for each module that answered, those with none included. The Vehicle page's read, and the drive's code check
/// (ICA-183).
fn read_codes(elm: &mut dyn Link) -> Result<crate::codecheck::Codes, ObdError> {
    let mut codes = Vec::new();
    for (kind, label) in CODE_KINDS {
        for (from, module, list) in j1979::dtcs(elm, kind)? {
            codes.push((label, format!("{module} ({from})"), list));
        }
    }
    Ok(codes)
}

/// Everything the Vehicle page shows, read again (its connection left for the caller to say).
fn gather(elm: &mut Conn, profiles: &[Profile]) -> Result<Info, String> {
    let e = |x: ObdError| x.to_string();
    // each module's 09 02 answer: the first names the vehicle, all count toward the modules' VIN check (ICA-178)
    let vins = j1979::vins(elm).map_err(e)?;
    let vin = vins.first().map(|v| v.1.clone());
    let vin_info = vin.as_deref().and_then(|v| vin::decode(v).ok());
    let bench = elm.bench_make();
    let make = icarus_obd::benchmake::for_vin(profiles, Ok(vin.clone()), bench.as_deref());
    let profile = write_profile(profiles, vin.as_deref(), bench.as_deref()).cloned();
    let mut monitors = Vec::new();
    if let Ok(a) = elm.request(&[0x01, 0x01]) {
        for x in a
            .iter()
            .filter(|x| x.data.len() >= 6 && x.data[..2] == [0x41, 0x01])
        {
            if let Some(m) = j1979::monitors(&x.data[2..]) {
                monitors.push((format!("{} ({})", x.module(), x.from), m));
            }
        }
    }
    let fuel_system = elm
        .request(&[0x01, 0x03])
        .ok()
        .and_then(|a| {
            a.into_iter()
                .find(|x| x.data.len() >= 3 && x.data[..2] == [0x41, 0x03])
        })
        .map(|x| j1979::fuel_system(x.data[2]));
    let extras = icarus_obd::report::Extras::read(elm, &monitors);
    let mut live: Vec<u8> = j1979::supported(elm)
        .map_err(e)?
        .into_iter()
        .flat_map(|s| s.2)
        .filter(|p| j1979::pid(*p).is_some())
        .collect();
    live.sort();
    live.dedup();
    let codes_read = read_codes(elm).map_err(e)?;
    let codes: Vec<_> = codes_read
        .iter()
        .filter(|(_, _, list)| !list.is_empty())
        .cloned()
        .collect();
    let readings: Vec<icarus_obd::history::Reading> = CODE_KINDS
        .iter()
        .map(|(_, label)| {
            let this = codes
                .iter()
                .filter(|(kind, _, _)| kind == label)
                .flat_map(|(_, module, list)| list.iter().map(|c| (module.clone(), c.clone())))
                .collect();
            (label.to_string(), this)
        })
        .collect();
    // the vehicle's code history (its folder; nothing without a VIN)
    // (a guest's codes are shown, not kept: ICA-172)
    let history = icarus_obd::guest::writes("the code history")
        .and_then(|()| icarus_obd::history::record(vin.as_deref(), &readings))
        .map(|()| {
            vin.as_deref()
                .map(icarus_obd::history::load)
                .unwrap_or_default()
        });
    let freeze = j1979::freeze_frame(elm).map_err(e)?;
    let vehicle = vin.as_deref().and_then(garage::get);
    let tests = vehicles::tests_for(profile.as_ref(), vin.as_deref());
    let services = vehicles::services_for(profile.as_ref(), vin.as_deref());
    let settings = vehicles::settings_for(profile.as_ref(), vin.as_deref());
    let info = Info {
        connection: Connection::default(),
        // an ELM327 adapter's ID and STN line ("ELM327 v1.5 (OBDLink MX+ r2.3)"), or the link's own ("SocketCAN can0
        // (500 kbit/s)")
        adapter: elm.adapter(),
        wired: elm.wired(),
        // the battery when it connected: None on a link that reads none (a CAN interface)
        voltage: elm.voltage_at_connect(),
        protocol: elm.protocol().describe().to_string(),
        vin,
        vins,
        vin_info,
        profile,
        make,
        monitors,
        extras,
        fuel_system,
        live,
        codes,
        codes_read,
        freeze,
        tests,
        settings,
        services,
        vehicle,
        history,
    };
    Ok(info)
}

/// Every setting's value now, and what undo would put back. Reads only.
fn read_settings(elm: &mut dyn Link, defs: &[SettingDef], vin: Option<&str>) -> Vec<SettingView> {
    let log = settings::log_for(vin).ok();
    defs.iter()
        .map(|d| SettingView {
            name: d.name.clone(),
            now: match settings::read(elm, d) {
                Ok((v, _)) => d.show(&v),
                Err(x) => format!("could not be read ({x})"),
            },
            undo_to: log
                .as_deref()
                .and_then(|l| settings::last_change(l, d))
                .map(|c| d.show(&c.before)),
        })
        .collect()
}

/// The variant files chosen for the connection numbered `connection` (ICA-184), from those kept as (connection, choice):
/// a choice made on an earlier connection is dropped, since it may have been another vehicle's.
fn run_choices(
    kept: &mut Vec<(u64, icarus_obd::moddata::VariantChoice)>,
    connection: Option<u64>,
) -> Vec<icarus_obd::moddata::VariantChoice> {
    kept.retain(|(n, _)| Some(*n) == connection);
    kept.iter().map(|(_, c)| c.clone()).collect()
}

/// A scan: each module of the profile (or of the sweep) with its identity, its codes and, beside the codes it shows, the
/// snapshot records it keeps with them (ICA-176: read only where module data's gates allow, `fence` the key modules'
/// fence as it stands); then the misfire summary (ICA-175). Reads only.
/// What a scan was asked to look for: a make's profile by name (else the VIN's), or every request ID.
struct Asked<'a> {
    wanted: Option<&'a str>,
    sweep: bool,
}

/// The battery before a long read (ICA-306): said when it is low, and when it is very low the read is refused once, and
/// goes ahead unwatched when it is asked for again within `AGAIN`.
fn battery_first(
    link: &mut dyn Link,
    told: &mut Option<Instant>,
    send: &impl Fn(Event),
) -> Result<Watch, String> {
    /// How long a second press counts as reading anyway.
    const AGAIN: Duration = Duration::from_secs(60);
    let level = lowbattery::level(link);
    send(Event::LowBattery(level.words()));
    let Some(why) = level.words().filter(|_| matches!(level, Level::Flat(_))) else {
        *told = None;
        return Ok(Watch::on(link));
    };
    if told.is_some_and(|t| t.elapsed() < AGAIN) {
        return Ok(Watch::off());
    }
    *told = Some(Instant::now());
    Err(format!(
        "Not read. {why} To read anyway, press it again within a minute."
    ))
}

fn scan(
    elm: &mut dyn Link,
    profiles: &[Profile],
    Asked { wanted, sweep }: Asked,
    fence: &icarus_obd::fence::Fence,
    battery: &mut Watch,
    send: &impl Fn(Event),
) -> Result<(), String> {
    let e = |x: ObdError| x.to_string();
    let profile = match wanted {
        Some(w) => vehicles::find(profiles, w)?.clone(),
        None => {
            let vin = j1979::vin(elm).map_err(e)?;
            match vin.as_deref().and_then(|v| vehicles::for_vin(profiles, v)) {
                Some(p) => p.for_vehicle(vin.as_deref()),
                None => vehicles::find(profiles, "generic")?.clone(),
            }
        }
    };
    let list = if sweep {
        uds::sweep_on(profiles, Some(&profile.id), elm.protocol())
    } else {
        vehicles::candidates_on(&profile, elm.protocol())
    };
    send(Event::ScanStarted(profile.name.clone(), list.len()));
    let (mut found, mut unreachable) = (0, Vec::new());
    let mut guard = uds::ScanGuard::new(profiles);
    let snapshots = icarus_obd::snapshot::Context::for_vehicle(elm, profiles, fence.clone());
    for (i, m) in list.iter().enumerate() {
        if let Some(why) = m.unreachable(elm.reach()) {
            unreachable.push(format!("{:03X}  {}: {why}", m.tx, m.name));
            continue;
        }
        if let Some(why) = battery.stops(elm) {
            return Err(format!(
                "The scan {why}. What was found until then is shown."
            ));
        }
        send(Event::Status(format!(
            "Looking at {:03X} ({} of {})...",
            m.tx,
            i + 1,
            list.len()
        )));
        // the module as found, read at the answer ID it was heard from (not always its request ID + 8); a bus the adapter
        // refused to switch to is listed as not reachable, it and the bus from now on
        match guard.scan(elm, m).map_err(e)? {
            uds::Step::Unreachable(why) => {
                unreachable.push(format!("{:03X}  {}: {why}", m.tx, m.name));
            }
            uds::Step::Absent => {}
            uds::Step::Found(s) => {
                found += 1;
                let uds::Scanned {
                    addr,
                    identity,
                    notes,
                    dtcs,
                    ..
                } = *s;
                let kept = match &dtcs {
                    Ok(read) => snapshots.read_or_note(elm, &addr, read),
                    Err(_) => Default::default(),
                };
                send(Event::Module(ModuleView {
                    addr,
                    identity,
                    notes,
                    dtcs,
                    snapshots: kept,
                }));
            }
        }
    }
    // which cylinders misfire, for Scan my vehicle (a vehicle that gives nothing for it says "not enough to tell")
    if let Ok(m) = icarus_obd::misfire::read(elm) {
        send(Event::Misfire(Box::new(m)));
    }
    send(Event::ScanDone { found, unreachable });
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    /// ICA-306: a low battery is said on connecting; a very low one refuses a long read once, and reads when it is asked
    /// again; a healthy one says nothing.
    #[test]
    fn a_low_battery_is_said_first_and_a_very_low_one_refuses_a_long_read_once() {
        let _home = crate::TestHome::new("worker-low-battery");
        for (adapter, volts, refuses) in [
            ("sim:off", None, false),
            ("sim:battery=11.4", Some("11.4 V"), false),
            ("sim:battery=5.6", Some("5.6 V"), true),
        ] {
            let (tx, rx) = mpsc::channel();
            let (etx, erx) = mpsc::channel();
            let worker =
                std::thread::spawn(move || run(rx, etx, icarus_obd::fence::Fence::default, || {}));
            let next = |what: &str, ok: &dyn Fn(&Event) -> bool| {
                let end = Instant::now() + Duration::from_secs(30);
                while Instant::now() < end {
                    if let Ok(e) = erx.recv_timeout(Duration::from_millis(200)) {
                        if ok(&e) {
                            return e;
                        }
                    }
                }
                panic!("{adapter}: no {what}");
            };
            tx.send(Cmd::Connect(adapter.into())).unwrap();
            let Event::LowBattery(words) = next("word of the battery", &|e| {
                matches!(e, Event::LowBattery(_))
            }) else {
                unreachable!()
            };
            assert_eq!(words.is_some(), volts.is_some(), "{adapter}: {words:?}");
            assert!(words
                .unwrap_or_default()
                .contains(volts.unwrap_or_default()));
            let scan = || Cmd::Scan {
                profile: None,
                sweep: false,
            };
            if refuses {
                tx.send(scan()).unwrap();
                let Event::Failed(why) = next("refusal", &|e| {
                    assert!(!matches!(e, Event::ScanStarted(..)), "read anyway");
                    matches!(e, Event::Failed(_))
                }) else {
                    unreachable!()
                };
                assert!(why.contains("Not read") && why.contains("again"), "{why}");
            }
            tx.send(scan()).unwrap();
            next("scan", &|e| {
                assert!(!matches!(e, Event::Failed(_)), "{adapter}: refused");
                matches!(e, Event::ScanDone { .. })
            });
            tx.send(Cmd::Quit).unwrap();
            worker.join().unwrap();
        }
    }

    /// ICA-184: the variant files chosen in the window hold for the connection they were chosen on only: a later
    /// connection (maybe another vehicle) starts with none, and its own choices are kept for it.
    #[test]
    fn variant_choices_hold_for_their_connection() {
        let choice = |file: &str| icarus_obd::moddata::VariantChoice {
            module: 0x700,
            ext: None,
            file: file.into(),
            chosen: String::new(),
            over_identity: false,
        };
        let mut kept = vec![(1, choice("700.toml")), (2, choice("700_708.toml"))];
        assert_eq!(run_choices(&mut kept, Some(2)), [choice("700_708.toml")]);
        assert_eq!(kept.len(), 1, "the earlier connection's is dropped");
        assert!(run_choices(&mut kept, Some(3)).is_empty());
        assert!(kept.is_empty());
        kept.push((4, choice("700.toml")));
        assert!(
            run_choices(&mut kept, None).is_empty(),
            "no connection, no choice"
        );
    }

    /// ICA-207: the Modules page gets the engine and transmission at 700/701 (which list every code they can set, none
    /// failed) as clean, with no code rows, and the engine's failed P0171 at 7E0 still as a code.
    #[test]
    fn the_modules_page_shows_a_module_listing_only_codes_it_can_set_as_clean() {
        // a scan reads the profiles from the config folder: a home of the test's own
        let _home = crate::TestHome::new("worker-ica207");
        /// The simulated adapter behind a port that keeps every line sent to it.
        struct Taped(
            icarus_obd::sim::SimCar,
            std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        );
        impl icarus_obd::port::Port for Taped {
            fn send(&mut self, d: &[u8]) -> std::io::Result<()> {
                let line = String::from_utf8_lossy(d).trim().to_string();
                self.1.lock().unwrap().push(line);
                self.0.send(d)
            }
            fn recv(&mut self, b: &mut [u8], t: Duration) -> std::io::Result<usize> {
                self.0.recv(b, t)
            }
        }
        // the simulated airbag module given a code (B1001, confirmed), so its snapshot would be asked for but for the gate
        let tape = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let car = icarus_obd::sim::SimCar::new().with_codes(0x780, &[0x90, 0x01, 0x00, 0x09]);
        let mut elm = Elm::connect(Box::new(Taped(car, tape.clone()))).unwrap();
        let got = std::sync::Mutex::new(Vec::new());
        let misfire = std::sync::Mutex::new(None);
        scan(
            &mut elm,
            &vehicles::builtin(),
            Asked {
                wanted: None,
                sweep: false,
            },
            &icarus_obd::fence::Fence::default(),
            &mut Watch::off(),
            &|e| match e {
                Event::Module(m) => got.lock().unwrap().push(m),
                Event::Misfire(m) => *misfire.lock().unwrap() = Some(*m),
                _ => {}
            },
        )
        .unwrap();
        let got = got.into_inner().unwrap();
        // ICA-176: the engine's P0171 comes with the snapshot record the module keeps for it, raw here (no module-data
        // file describes 7E0's identifiers); a clean module and a KWP2000 one have none, and the airbag module is not asked
        let engine = got.iter().find(|m| m.addr.tx == 0x7E0).unwrap();
        let kept = engine.snapshots.of("P0171", Some(0x00)).unwrap();
        assert_eq!(
            crate::snapshot_lines(&engine.snapshots, "P0171", Some(0x00)),
            kept.lines()
        );
        assert_eq!(
            kept.lines()[0],
            "snapshot record 01 (2 identifiers, 0 decoded):"
        );
        assert!(kept.lines()[1].starts_with("the rest, raw: 1F 40 21 98 1F 41 82"));
        for tx in [0x700, 0x7B0] {
            let m = got.iter().find(|m| m.addr.tx == tx).unwrap();
            assert!(m.snapshots.is_empty(), "{tx:03X}: {:?}", m.snapshots);
        }
        // the airbag module's code is read as before, and no snapshot request went to it: by what it shows, and by
        // every line sent to the adapter (the header set last says where a request went)
        let airbag = got.iter().find(|m| m.addr.tx == 0x780).unwrap();
        assert_eq!(airbag.dtcs.as_ref().unwrap().codes[0].code, "B1001");
        assert!(airbag.snapshots.snapshots.is_empty());
        assert_eq!(
            airbag.snapshots.notes,
            ["its snapshot records are not read (airbag module: identity only)"]
        );
        assert!(crate::snapshot_lines(&airbag.snapshots, "B1001", Some(0x00)).is_empty());
        let mut header = String::new();
        let mut asked: Vec<(String, String)> = Vec::new();
        for line in tape.lock().unwrap().iter() {
            if let Some(h) = line.strip_prefix("ATSH") {
                header = h.to_string();
            } else if line.starts_with("19") {
                asked.push((header.clone(), line.clone()));
            }
        }
        let to = |module: &str, request: &str| {
            asked
                .iter()
                .any(|(h, l)| h == module && l.starts_with(request))
        };
        assert!(to("780", "1902"), "its codes were asked for: {asked:?}");
        assert!(to("7E0", "1903") && to("7E0", "1904"), "{asked:?}");
        assert!(!to("780", "1903") && !to("780", "1904"), "{asked:?}");
        // ICA-175: the scan ends with the misfire summary, cylinder 3 named from Mode 06's counts alone, as Scan my
        // vehicle says it
        let misfire = misfire.into_inner().unwrap().unwrap();
        let (headline, details) = crate::misfire_text(&misfire);
        assert_eq!(headline, "Misfire check: misfire on cylinder 3 (likely).");
        assert!(
            details[0].starts_with(
                "Cylinder 3: likely. Mode 06 counts 7 this or the last drive cycle and an average of 3 over the last 10"
            ),
            "{details:?}"
        );
        let at = |tx: u32| {
            let m = got.iter().find(|m| m.addr.tx == tx).unwrap();
            m.dtcs.as_ref().unwrap().clone()
        };
        for (tx, n) in [(0x700, 6), (0x701, 4)] {
            let read = at(tx);
            assert!(read.codes.is_empty(), "{tx:03X}: {:?}", read.codes);
            assert_eq!(
                crate::clean_codes_label(&read, "UDS").as_deref(),
                Some(format!("No trouble codes ({n} it can set, none failed) (UDS)").as_str())
            );
        }
        let engine = at(0x7E0);
        assert_eq!(engine.codes[0].code, "P0171");
        assert_eq!(crate::clean_codes_label(&engine, "UDS"), None);
        let cluster = at(0x7C0);
        assert_eq!(
            crate::clean_codes_label(&cluster, "UDS").as_deref(),
            Some("No trouble codes (UDS)"),
            "a module that lists none"
        );
    }

    /// ICA-173 and ICA-174 on the Vehicle page: connecting reads the OBD standard, this drive cycle's monitors, the
    /// monitors' in-use counters and the counters since a clear, and the card says they were reset recently (by a
    /// clear, the battery or another engine computer: its amber line never states a clear as a fact), miles first.
    #[test]
    fn the_vehicle_page_gets_the_standard_the_counters_and_a_recent_clear() {
        // connecting writes the simulated vehicle's code history: into a home of the test's own, never into another
        // test's (one holding its TestHome at the same moment)
        let _home = crate::TestHome::new("worker-ica173");
        use icarus_obd::cleared::Verdict;
        use icarus_obd::sim::SimCar;
        let info = |car: SimCar| {
            let mut elm = Conn::from(Elm::connect(Box::new(car)).unwrap());
            gather(&mut elm, &vehicles::builtin()).unwrap()
        };
        let low = info(SimCar::new().since_clear(20, 2, 25));
        assert_eq!(
            icarus_obd::report::Extras::standard_words(&low.extras.standards).as_deref(),
            Some("OBD-II as defined by CARB (California)")
        );
        // this drive cycle's monitors are found by the name the monitors card has for the module
        let (module, monitors) = &low.monitors[0];
        let cycle = low.extras.cycle.iter().find(|c| &c.0 == module).unwrap();
        let words = |name: &str| {
            let done = monitors.tests.iter().find(|t| t.0 == name).unwrap().1;
            j1979::monitor_words(name, done, Some(&cycle.1))
        };
        assert_eq!(
            words("catalyst"),
            "complete; this drive cycle: not complete yet"
        );
        assert_eq!(
            words("evaporative system"),
            "not yet run since codes were cleared; this drive cycle: not complete yet"
        );
        assert_eq!(
            j1979::in_use_lines(&low.extras.in_use[0])[0],
            "ignition cycles: 1,482; drives that met the conditions for monitoring: 1,105"
        );
        let cleared = low.extras.cleared.as_ref().unwrap();
        assert_eq!(cleared.verdict, Verdict::Recent);
        let (headline, notes) = crate::cleared_text(cleared);
        assert_eq!(
            headline,
            "Counters recently reset: codes cleared, the battery disconnected, or the engine computer replaced. 12 mi \
             (20 km), 2 warm-ups and 25 min of engine running since (recent by distance, under 100 mi; warm-ups, under \
             10; engine time, under 3 h)."
        );
        assert_eq!(
            notes[0],
            "1 monitor not yet run since: evaporative system (as after a reset; an emissions test wants them complete)."
        );
        assert_eq!(
            notes[1],
            "The counters cannot say which of the three it was: a reason to ask, not proof a fault was hidden."
        );
        let high = info(SimCar::new().since_clear(4000, 180, 5200));
        let cleared = high.extras.cleared.as_ref().unwrap();
        assert_eq!(cleared.verdict, Verdict::NoSign);
        assert!(crate::cleared_text(cleared)
            .0
            .starts_with("No sign of a recent clear: 2485 mi (4000 km), 180 warm-ups"),);
        // the simulated vehicle as it is gives no counters since a clear
        let plain = info(SimCar::new());
        assert_eq!(
            plain.extras.cleared.as_ref().unwrap().verdict,
            Verdict::CannotTell
        );
    }

    /// ICA-211 through the window's worker: a recording on a vehicle with a fuel log names the tank it runs on.
    #[test]
    fn a_recording_through_the_window_names_the_tank() {
        let home = crate::TestHome::new("worker-fuel");
        let vin = "1ABCDEFGH12345678";
        let dir = icarus_obd::garage::ensure(vin).unwrap();
        assert!(dir.starts_with(&home.dir));
        let mut log = icarus_obd::fuel::FuelLog {
            tank_gallons: Some(20.0),
            ..Default::default()
        };
        log.add(icarus_obd::fuel::FillUp {
            date: "2026-01-01".into(),
            grade: 87.0,
            ethanol: 10.0,
            gallons: 20.0,
            ..Default::default()
        })
        .unwrap();
        log.save(&dir).unwrap();
        let mut elm = Elm::connect(Box::new(icarus_obd::sim::SimCar::new())).unwrap();
        let offered: Vec<u8> = j1979::supported(&mut elm)
            .unwrap()
            .into_iter()
            .flat_map(|s| s.2)
            .filter(|p| j1979::pid(*p).is_some())
            .collect();
        let how = RecordStart {
            gps: None,
            settings_error: None,
            watch_slow: vec![],
            quiet: true,
            watch: vec![],
        };
        let (mut r, _) = start_recording(
            &mut elm,
            &offered,
            &vehicles::builtin(),
            &how,
            Some(vin.into()),
            None,
            &[],
        )
        .unwrap();
        assert!(r.follows_fuel_log());
        // the first file is made with the first row (ICA-180)
        assert!(r.sweep(&mut elm, &[], 0.0).unwrap().row);
        let path = r.close().unwrap().remove(0);
        assert!(path.starts_with(&home.dir));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("\n# fuel: tank 87 E10; filled 2026-01-01, 20 gal; blend 87 E10"),
            "{text}"
        );
        // no calibration line was handed over, and none is read here: the connection reads it once (ICA-113)
        assert!(!text.contains("# calibration:"), "{text}");
        // the line the connection's read gave is written as it is, a part not read said, the vehicle not asked again
        let line = "# calibration: 7E8 MADE-UP-CAL (CVN not read); 7E9 (not read)";
        let (mut r, _) = start_recording(
            &mut elm,
            &offered,
            &vehicles::builtin(),
            &how,
            Some(vin.into()),
            Some(line.into()),
            &[],
        )
        .unwrap();
        assert!(r.sweep(&mut elm, &[], 0.0).unwrap().row);
        let text = std::fs::read_to_string(r.close().unwrap().remove(0)).unwrap();
        assert!(text.contains(&format!("\n{line}\n")), "{text}");
        assert!(!text.contains("ICARUS-SIM"), "{text}");
        drop(home);
    }

    /// ICA-208/112 through the window's worker: Record drive writes rows with standard and module columns, goes on when the
    /// adapter dies (opened again by the worker: the same file), and Stop closes it with its row count.
    #[test]
    fn a_recording_through_the_window_goes_on_after_the_adapter_drops() {
        let home = crate::TestHome::new("worker-record");
        let (ctx, crx) = mpsc::channel();
        let (etx, erx) = mpsc::channel();
        let opens = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let o = opens.clone();
        let worker = crate::TestWorker::start(ctx.clone(), move || {
            let open = move |spec: &str| -> Result<Elm, String> {
                assert_eq!(spec, "sim");
                let n = o.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                // the first connection dies a little into the recording
                let car = if n == 0 {
                    icarus_obd::sim::SimCar::new().dying_after(400)
                } else {
                    icarus_obd::sim::SimCar::new()
                };
                Elm::connect(Box::new(car)).map_err(|e| e.to_string())
            };
            run_with(
                crx,
                etx,
                icarus_obd::fence::Fence::default,
                || {},
                &open,
                &|| Ok(()),
            )
        });
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        until(&erx, "connection", &|e| matches!(e, Event::Connected(_)));
        ctx.send(Cmd::Record(Some(RecordStart {
            gps: None,
            settings_error: None,
            watch_slow: vec![],
            quiet: true,
            watch: icarus_obd::drive::WATCH_DEFAULT
                .iter()
                .map(|w| w.to_string())
                .collect(),
        })))
        .unwrap();
        let seen = until(&erx, "the start", &|e| {
            matches!(
                e,
                Event::Recording(Rec::Started { .. }) | Event::Recording(Rec::Failed(_))
            )
        });
        let Some(Event::Recording(Rec::Started { values, .. })) = seen.last() else {
            panic!("not started");
        };
        assert!(*values > 20, "{values}");
        // ICA-218: what is watched is said as it starts
        until(
            &erx,
            "the watched values said",
            &|e| matches!(e, Event::Recording(Rec::Said(l)) if l.contains("torque converter lock-up (701 22 1F11)")),
        );
        // the first file, made with the first row (ICA-180)
        let path = next_file(&erx);
        assert!(path.starts_with(&home.dir), "{path:?}");
        until(&erx, "a new connection", &|e| {
            matches!(e, Event::Connected(_))
        });
        until(
            &erx,
            "rows after it",
            &|e| matches!(e, Event::Recording(Rec::Rows(n)) if *n > 100),
        );
        ctx.send(Cmd::Record(None)).unwrap();
        let seen = until(&erx, "the end", &|e| {
            matches!(e, Event::Recording(Rec::Stopped { .. }))
        });
        let Some(Event::Recording(Rec::Stopped { rows, paths })) = seen.last() else {
            unreachable!()
        };
        assert_eq!(paths, &vec![path.clone()], "one file through the drop");
        let text = std::fs::read_to_string(&path).unwrap();
        let s = icarus_obd::drivelog::series(&text).unwrap();
        assert_eq!(s.t.len(), *rows);
        assert!(s.find(&["engine speed [rpm]"]).is_some());
        assert!(
            s.find(&["knock correction (700 22 1f01)"]).is_some()
                && s.find(&["700 22 1f01 answer [hex]"]).is_some(),
            "module values and their answers: {:?}",
            s.names
        );
        assert!(opens.load(std::sync::atomic::Ordering::SeqCst) >= 2);
        drop(ctx);
        worker.join().unwrap();
        drop(home);
    }

    /// The simulated vehicle that can fall asleep, for ICA-180's tests: every line sent kept with the counted clock's
    /// time, the clock moved 50 ms by each request to the vehicle. Asleep (`awake` off): NO DATA to every request.
    /// `rpm_quiet`: NO DATA to engine speed (01 0C) even awake. ATRV answers `volts`. `dead`: the link fails (an
    /// adapter gone), and opening it again fails until it is back.
    #[derive(Clone, Default)]
    struct Nap {
        awake: std::sync::Arc<std::sync::atomic::AtomicBool>,
        rpm_quiet: std::sync::Arc<std::sync::atomic::AtomicBool>,
        dead: std::sync::Arc<std::sync::atomic::AtomicBool>,
        /// Asleep, CAN ERROR in place of NO DATA (an adapter whose requests nothing acknowledges with the key off).
        can_error: std::sync::Arc<std::sync::atomic::AtomicBool>,
        volts: std::sync::Arc<std::sync::Mutex<f64>>,
        clock: std::sync::Arc<std::sync::Mutex<f64>>,
        /// How far each request to the vehicle moves the clock (seconds; 50 ms from `new`), and each of the worker's
        /// pauses, times its length (1 from `new`).
        step: std::sync::Arc<std::sync::Mutex<f64>>,
        pauses: std::sync::Arc<std::sync::Mutex<f64>>,
        /// Awake, service 07 is answered `pending` (the adapter's lines; P0301 from the engine from `new`) besides the
        /// engine's own P0171 stored (ICA-183's new code).
        new_code: std::sync::Arc<std::sync::atomic::AtomicBool>,
        pending: std::sync::Arc<std::sync::Mutex<String>>,
        /// No module gives a VIN (09 02 answered NO DATA).
        no_vin: std::sync::Arc<std::sync::atomic::AtomicBool>,
        /// Each adapter asked to be opened with the vehicle answering, in turn (`NOWHERE` never opens).
        specs: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        /// The vehicle connected to from now on has its engine off (`SimCar::engine_off`), so codes can be cleared.
        engine_off: std::sync::Arc<std::sync::atomic::AtomicBool>,
        sent: std::sync::Arc<std::sync::Mutex<Vec<(f64, String)>>>,
        /// The desktop the worker's notices go to.
        desk: TestDesk,
        /// The adapter opened with the vehicle answering (tried: the clock each time), and with nothing sent (ICA-237's
        /// `open_quiet`).
        opens: std::sync::Arc<std::sync::Mutex<Vec<f64>>>,
        quiet_opens: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        /// The adapter's CAN side stuck (ICA-237 review): once set, every request to the vehicle is answered CAN ERROR
        /// through an adapter opened before this time on the clock, or opened with nothing sent; one opened as a
        /// connection from then on answers.
        heals: std::sync::Arc<std::sync::Mutex<Option<f64>>>,
        /// The vehicle falls asleep at the first request after the on-board tests' (service 06), and when on the clock.
        sleep_after_tests: std::sync::Arc<std::sync::atomic::AtomicBool>,
        in_tests: std::sync::Arc<std::sync::atomic::AtomicBool>,
        slept: std::sync::Arc<std::sync::Mutex<Option<f64>>>,
        /// ICA-67: the adapter is a CAN interface (`can:vcan0`) on the simulated bus (`Dozing`), opened through
        /// `open_on` as the window opens one: no ATRV, no battery reading at all.
        can: std::sync::Arc<std::sync::atomic::AtomicBool>,
    }

    /// The simulated vehicle on a CAN bus that can fall asleep (ICA-67), for the Nap tests on a CAN interface: each
    /// request's payload kept as the ELM327 adapter's line would be ("010C"), the clock moved by each frame sent; asleep,
    /// nothing answers (the request goes out and no module hears it).
    struct Dozing {
        bus: icarus_obd::canlink::SimBus,
        nap: Nap,
    }

    impl Dozing {
        fn new(nap: &Nap) -> Dozing {
            Dozing {
                bus: icarus_obd::canlink::SimBus::new(icarus_obd::sim::SimCar::new()),
                nap: nap.clone(),
            }
        }
    }

    impl icarus_obd::canlink::Frames for Dozing {
        fn send(&mut self, f: &icarus_obd::bus::Frame) -> std::io::Result<()> {
            use std::sync::atomic::Ordering;
            let n = &self.nap;
            let mut clock = n.clock.lock().unwrap();
            // a single frame's payload, as the adapter's line is written ("010C"); flow control and the rest as "CAN"
            let line = match f.data.first() {
                Some(&pci) if pci >> 4 == 0 && (pci as usize) < f.data.len() => f.data
                    [1..=pci as usize]
                    .iter()
                    .map(|b| format!("{b:02X}"))
                    .collect(),
                _ => "CAN".to_string(),
            };
            n.sent.lock().unwrap().push((*clock, line));
            *clock += *n.step.lock().unwrap();
            if !n.awake.load(Ordering::SeqCst) {
                return Ok(());
            }
            icarus_obd::canlink::Frames::send(&mut self.bus, f)
        }
        fn recv(&mut self, timeout: Duration) -> std::io::Result<Option<icarus_obd::bus::Frame>> {
            icarus_obd::canlink::Frames::recv(&mut self.bus, timeout)
        }
    }

    struct Napping {
        car: icarus_obd::sim::SimCar,
        said: std::collections::VecDeque<u8>,
        nap: Nap,
        /// When it was opened, on the clock, and whether with nothing sent.
        born: f64,
        quiet: bool,
    }

    impl Napping {
        fn new(nap: &Nap, quiet: bool) -> Box<Napping> {
            use std::sync::atomic::Ordering;
            Box::new(Napping {
                car: if nap.engine_off.load(Ordering::SeqCst) {
                    icarus_obd::sim::SimCar::engine_off()
                } else {
                    icarus_obd::sim::SimCar::new()
                },
                said: Default::default(),
                nap: nap.clone(),
                born: *nap.clock.lock().unwrap(),
                quiet,
            })
        }
    }

    impl icarus_obd::port::Port for Napping {
        fn send(&mut self, d: &[u8]) -> std::io::Result<()> {
            use std::sync::atomic::Ordering;
            let n = &self.nap;
            if n.dead.load(Ordering::SeqCst) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "the adapter is gone",
                ));
            }
            let line: String = String::from_utf8_lossy(d)
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect::<String>()
                .to_uppercase();
            let mut clock = n.clock.lock().unwrap();
            if n.sleep_after_tests.load(Ordering::SeqCst)
                && !line.starts_with("AT")
                && !line.starts_with("ST")
            {
                if line.starts_with("06") {
                    n.in_tests.store(true, Ordering::SeqCst);
                } else if n.in_tests.load(Ordering::SeqCst) {
                    n.sleep_after_tests.store(false, Ordering::SeqCst);
                    n.awake.store(false, Ordering::SeqCst);
                    *n.slept.lock().unwrap() = Some(*clock);
                }
            }
            let awake = n.awake.load(Ordering::SeqCst);
            n.sent.lock().unwrap().push((*clock, line.clone()));
            if line == "ATRV" {
                let v = *n.volts.lock().unwrap();
                self.said.extend(format!("{v:.1}V\r\r>").bytes());
                return Ok(());
            }
            if line.starts_with("AT") || line.starts_with("ST") {
                return self.car.send(d);
            }
            *clock += *n.step.lock().unwrap();
            let stuck = n
                .heals
                .lock()
                .unwrap()
                .is_some_and(|h| self.quiet || self.born < h);
            if stuck || (!awake && n.can_error.load(Ordering::SeqCst)) {
                self.said.extend(b"CAN ERROR\r\r>".iter());
                return Ok(());
            }
            // service 07 from the engine (headers and spaces on, as the worker sets the adapter): the code pending
            if awake && line == "07" && n.new_code.load(Ordering::SeqCst) {
                let lines = n.pending.lock().unwrap().clone();
                self.said.extend(format!("{lines}\r\r>").bytes());
                return Ok(());
            }
            if line == "0902" && n.no_vin.load(Ordering::SeqCst) {
                self.said.extend(b"NO DATA\r\r>".iter());
                return Ok(());
            }
            if !awake || (line == "010C" && n.rpm_quiet.load(Ordering::SeqCst)) {
                self.said.extend(b"NO DATA\r\r>".iter());
                return Ok(());
            }
            self.car.send(d)
        }
        fn recv(&mut self, buf: &mut [u8], timeout: Duration) -> std::io::Result<usize> {
            if self.said.is_empty() {
                return self.car.recv(buf, timeout);
            }
            let n = buf.len().min(self.said.len());
            for (b, s) in buf.iter_mut().zip(self.said.drain(..n)) {
                *b = s;
            }
            Ok(n)
        }
        fn stand_in(&self) -> Option<icarus_obd::link::StandIn> {
            self.car.stand_in()
        }
    }

    impl Nap {
        /// Awake, the battery at 12.6 V.
        fn new() -> Nap {
            let n = Nap::default();
            n.awake.store(true, std::sync::atomic::Ordering::SeqCst);
            *n.volts.lock().unwrap() = 12.6;
            *n.step.lock().unwrap() = 0.05;
            *n.pauses.lock().unwrap() = 1.0;
            *n.pending.lock().unwrap() = "7E8 04 47 01 03 01".into();
            n
        }

        fn set(&self, awake: bool, volts: f64) {
            self.awake.store(awake, std::sync::atomic::Ordering::SeqCst);
            *self.volts.lock().unwrap() = volts;
        }

        /// The worker on this vehicle, on the counted clock (each pause moves it by its length).
        fn worker(&self) -> (mpsc::Sender<Cmd>, mpsc::Receiver<Event>, crate::TestWorker) {
            let (ctx, crx) = mpsc::channel();
            let (etx, erx) = mpsc::channel();
            let nap = self.clone();
            let worker = crate::TestWorker::start(ctx.clone(), move || {
                let (c1, c2) = (nap.clock.clone(), nap.clock.clone());
                let pauses = nap.pauses.clone();
                let n = nap.clone();
                let open = move |spec: &str| -> Result<Conn, String> {
                    n.specs.lock().unwrap().push(spec.to_string());
                    if n.dead.load(std::sync::atomic::Ordering::SeqCst) || spec == NOWHERE {
                        return Err("the adapter is gone".into());
                    }
                    let at = *n.clock.lock().unwrap();
                    n.opens.lock().unwrap().push(at);
                    // ICA-67: a CAN interface, opened the one way the command line opens it, on the dozing bus
                    if n.can.load(std::sync::atomic::Ordering::SeqCst) {
                        let bus = |_: &str| -> std::io::Result<(
                            Box<dyn icarus_obd::canlink::Frames>,
                            Option<u32>,
                        )> {
                            Ok((Box::new(Dozing::new(&n)), None))
                        };
                        let devices = Devices {
                            can: &bus,
                            serial: no_devices().serial,
                            lock: &icarus_obd::connect::no_lock,
                        };
                        return open_on(spec, &devices);
                    }
                    Elm::connect(Napping::new(&n, false))
                        .map(Conn::from)
                        .map_err(|e| e.to_string())
                };
                let q = nap.clone();
                let open_quiet = move |_: &str, protocol: u8| -> Result<Conn, String> {
                    if q.dead.load(std::sync::atomic::Ordering::SeqCst) {
                        return Err("the adapter is gone".into());
                    }
                    q.quiet_opens
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    Elm::listen(Napping::new(&q, true), protocol)
                        .map(Conn::from)
                        .map_err(|e| e.to_string())
                };
                let pace = Pace {
                    now: Box::new(move || *c1.lock().unwrap()),
                    sleep: Box::new(move |d| {
                        *c2.lock().unwrap() += d.as_secs_f64() * *pauses.lock().unwrap();
                        std::thread::sleep(Duration::from_millis(1));
                    }),
                };
                run_paced(
                    crx,
                    etx,
                    icarus_obd::fence::Fence::default,
                    || {},
                    Outside {
                        open: &open,
                        open_quiet: &open_quiet,
                        floor: &|| Ok(()),
                        pace,
                        desktop: Box::new(nap.desk.clone()),
                        devices: no_devices(),
                    },
                )
            });
            (ctx, erx, worker)
        }

        /// How many lines were sent so far.
        fn mark(&self) -> usize {
            self.sent.lock().unwrap().len()
        }

        /// Waits (a real 30 s at most) for `n` lines `line` sent since `from`.
        fn looks(&self, from: usize, line: &str, n: usize) {
            let end = Instant::now() + Duration::from_secs(30);
            while self.sent.lock().unwrap()[from..]
                .iter()
                .filter(|(_, l)| l == line)
                .count()
                < n
            {
                assert!(Instant::now() < end, "no looks at the battery");
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }

    fn record_start() -> Cmd {
        Cmd::Record(Some(RecordStart {
            gps: None,
            settings_error: None,
            watch_slow: vec![],
            quiet: true,
            watch: vec![],
        }))
    }

    /// The path of the next `Rec::Started` that names a file (a recording's first part begins with its first row).
    fn next_file(erx: &mpsc::Receiver<Event>) -> std::path::PathBuf {
        let seen = until(
            erx,
            "a file",
            &|e| matches!(e, Event::Recording(Rec::Started { path, .. }) if !path.as_os_str().is_empty()),
        );
        match seen.last() {
            Some(Event::Recording(Rec::Started { path, .. })) => path.clone(),
            _ => unreachable!(),
        }
    }

    /// Waits for the vehicle to park after it falls asleep (and, while recording, the file to close), with no reading
    /// meanwhile once parked.
    fn parks(erx: &mpsc::Receiver<Event>, recording: bool) {
        let (parked, closed) = (
            std::cell::Cell::new(false),
            std::cell::Cell::new(!recording),
        );
        until(erx, "parked", &|e| {
            match e {
                Event::Parked(true) => parked.set(true),
                Event::Recording(Rec::Said(l)) if l.contains("is closed") => closed.set(true),
                Event::Reading { .. } if parked.get() => panic!("a reading while parked"),
                _ => {}
            }
            parked.get() && closed.get()
        });
    }

    /// ICA-180's acceptance, on a counted clock (each request to the vehicle moves it 50 ms, each of the worker's pauses
    /// by its length): the simulated vehicle answers, is recorded and read live, then falls asleep (nothing answers, the
    /// battery at 12.4 V). After 30 s with no answer the worker parks: from its first look to the one that finds the
    /// engine running, nothing goes to the vehicle but the looks (ATRV and one engine speed request), 15 s apart, and
    /// the recording's file is closed as nothing answering. Once the battery reads 14.1 V the live values come back and
    /// a second file begins, headed as the vehicle answering again: two recordings.
    #[test]
    fn a_parked_vehicle_is_asked_nothing_until_its_engine_runs() {
        let home = crate::TestHome::new("worker-parked");
        let nap = Nap::new();
        let (ctx, erx, worker) = nap.worker();
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        until(&erx, "connection", &|e| matches!(e, Event::Connected(_)));
        ctx.send(Cmd::Live(vec![0x0C])).unwrap();
        ctx.send(record_start()).unwrap();
        let first = next_file(&erx);
        until(
            &erx,
            "rows",
            &|e| matches!(e, Event::Recording(Rec::Rows(n)) if *n >= 5),
        );
        nap.set(false, 12.4);
        let slept = nap.mark();
        parks(&erx, true);
        nap.looks(slept, "010C", 2);
        nap.set(true, 14.1);
        until(&erx, "read again", &|e| matches!(e, Event::Parked(false)));
        until(&erx, "a live value", &|e| {
            matches!(e, Event::Reading { pid: 0x0C, .. })
        });
        let second = next_file(&erx);
        until(&erx, "rows in it", &|e| {
            matches!(e, Event::Recording(Rec::Rows(_)))
        });
        ctx.send(Cmd::Record(None)).unwrap();
        let seen = until(&erx, "the end", &|e| {
            matches!(e, Event::Recording(Rec::Stopped { .. }))
        });
        let Some(Event::Recording(Rec::Stopped { paths, .. })) = seen.last() else {
            unreachable!()
        };
        assert_eq!(
            paths,
            &vec![first.clone(), second.clone()],
            "two recordings"
        );
        assert!(std::fs::read_to_string(&second)
            .unwrap()
            .contains("the vehicle answered again after a silence"));
        drop(ctx);
        worker.join().unwrap();
        // what went to the adapter: from the first look while asleep to the one that found the engine running, only
        // the looks: ATRV at least 2 s apart while a recording waits, and 01 0C at least 15 s apart, on the counted clock
        let sent = nap.sent.lock().unwrap();
        let from = slept + sent[slept..].iter().position(|(_, l)| l == "ATRV").unwrap();
        // the looks run on until the vehicle is read again: no other request among them
        let window: Vec<&(f64, String)> = sent[from..]
            .iter()
            .take_while(|(_, l)| l.starts_with("AT") || l == "010C")
            .collect();
        let at = |line: &str| -> Vec<f64> {
            window
                .iter()
                .filter(|(_, l)| l == line)
                .map(|(t, _)| *t)
                .collect()
        };
        let (looks, probes) = (at("ATRV"), at("010C"));
        assert!(
            looks.len() >= 3 && probes.len() >= 2,
            "{looks:?} {probes:?}"
        );
        assert!(
            looks
                .windows(2)
                .all(|w| w[1] - w[0] >= RECORDING_LOOK - 1e-6),
            "{looks:?}"
        );
        assert!(
            probes.windows(2).all(|w| w[1] - w[0] >= PARKED_LOOK - 1e-6),
            "{probes:?}"
        );
        // parked once nothing had answered for 30 s: the first look comes that long after the vehicle fell asleep
        assert!(looks[0] - sent[slept].0 >= PARKED_AFTER - 1.0, "{looks:?}");
        drop(home);
    }

    /// ICA-180 (review): a parked window reads the vehicle again without the battery reaching the charging level (a
    /// smart alternator, a clone's low ATRV, the key on with the engine off): when the look's engine speed request is
    /// answered; when a read I ask for is answered (the on-board tests here, the engine speed request kept silent);
    /// when I start live values or a recording; and the banner goes when I stop live values.
    #[test]
    fn a_parked_window_reads_again_when_anything_answers() {
        let _home = crate::TestHome::new("worker-unpark");
        let nap = Nap::new();
        let (ctx, erx, worker) = nap.worker();
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        until(&erx, "connection", &|e| matches!(e, Event::Connected(_)));
        let park = |erx: &mpsc::Receiver<Event>| {
            nap.set(false, 12.4);
            parks(erx, false);
        };
        let read_again = |erx: &mpsc::Receiver<Event>, why: &str| -> String {
            until(erx, why, &|e| matches!(e, Event::Parked(false)));
            let said = until(erx, "what it says", &|e| matches!(e, Event::Status(_)));
            match said.last() {
                Some(Event::Status(s)) => s.clone(),
                _ => unreachable!(),
            }
        };
        ctx.send(Cmd::Live(vec![0x0D])).unwrap();
        // the key on, the engine off (12.4 V): the look's engine speed request answers
        park(&erx);
        nap.set(true, 12.4);
        let said = read_again(&erx, "the look answered");
        assert!(said.contains("engine computer answered"), "{said}");
        // a read I ask for, answered (the look's engine speed request kept silent)
        park(&erx);
        nap.rpm_quiet
            .store(true, std::sync::atomic::Ordering::SeqCst);
        nap.set(true, 12.4);
        ctx.send(Cmd::SelfTests).unwrap();
        let said = read_again(&erx, "a read answered");
        assert!(said.contains("A module answered"), "{said}");
        nap.rpm_quiet
            .store(false, std::sync::atomic::Ordering::SeqCst);
        // a read I ask for ends the live values (as the window's do): they are asked for again
        ctx.send(Cmd::Live(vec![0x0D])).unwrap();
        // live values asked for again, the vehicle still asleep: tried at once
        park(&erx);
        ctx.send(Cmd::Live(vec![0x0D])).unwrap();
        until(&erx, "read again for live values", &|e| {
            matches!(e, Event::Parked(false))
        });
        // live values stopped: nothing is read, so nothing is parked
        parks(&erx, false);
        ctx.send(Cmd::Live(vec![])).unwrap();
        until(&erx, "the banner gone", &|e| {
            matches!(e, Event::Parked(false))
        });
        // a recording asked for: tried at once
        ctx.send(Cmd::Live(vec![0x0D])).unwrap();
        parks(&erx, false);
        ctx.send(record_start()).unwrap();
        until(&erx, "read again for a recording", &|e| {
            matches!(e, Event::Parked(false))
        });
        ctx.send(Cmd::Record(None)).unwrap();
        drop(ctx);
        worker.join().unwrap();
    }

    /// ICA-180 (second review): a key off that answers CAN ERROR to every request (nothing on the bus acknowledges it)
    /// is the vehicle asleep, not a dead link: the window parks, and does not let the adapter go and connect again all
    /// night; the recording goes on in a second file once the engine runs.
    #[test]
    fn a_key_off_that_answers_can_error_parks() {
        let _home = crate::TestHome::new("worker-can-error");
        let nap = Nap::new();
        nap.can_error
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let (ctx, erx, worker) = nap.worker();
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        until(&erx, "connection", &|e| matches!(e, Event::Connected(_)));
        ctx.send(record_start()).unwrap();
        let first = next_file(&erx);
        nap.set(false, 12.4);
        let seen = std::cell::Cell::new(0);
        let (parked, closed) = (std::cell::Cell::new(false), std::cell::Cell::new(false));
        until(&erx, "parked", &|e| {
            match e {
                Event::Parked(true) => parked.set(true),
                Event::Recording(Rec::Said(l)) if l.contains("is closed") => closed.set(true),
                Event::Connected(_) => seen.set(seen.get() + 1),
                Event::Status(s) if s.contains("stopped answering") => panic!("let go: {s}"),
                _ => {}
            }
            parked.get() && closed.get()
        });
        assert_eq!(seen.get(), 0, "not connected again");
        nap.set(true, 14.1);
        let second = next_file(&erx);
        ctx.send(Cmd::Record(None)).unwrap();
        let seen = until(&erx, "the end", &|e| {
            matches!(e, Event::Recording(Rec::Stopped { .. }))
        });
        let Some(Event::Recording(Rec::Stopped { paths, .. })) = seen.last() else {
            unreachable!()
        };
        assert_eq!(paths, &vec![first, second]);
        drop(ctx);
        worker.join().unwrap();
    }

    /// ICA-180 (third review): CAN ERROR to every request with the engine shown running (the battery at 14.1 V) is the
    /// adapter's trouble, not the vehicle asleep: after a few sweeps the adapter is let go and opened again, and the
    /// status says why; it does not park.
    #[test]
    fn can_error_with_the_engine_running_opens_the_adapter_again() {
        let _home = crate::TestHome::new("worker-can-error-running");
        let nap = Nap::new();
        nap.can_error
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let (ctx, erx, worker) = nap.worker();
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        until(&erx, "connection", &|e| matches!(e, Event::Connected(_)));
        ctx.send(record_start()).unwrap();
        next_file(&erx);
        nap.set(false, 14.1);
        let seen = until(&erx, "the adapter opened again", &|e| {
            if matches!(e, Event::Parked(true)) {
                panic!("parked with the engine running");
            }
            matches!(e, Event::Status(s) if s.contains("opening the adapter again"))
        });
        let Some(Event::Status(said)) = seen.last() else {
            unreachable!()
        };
        assert!(
            said.starts_with("The engine runs (14.1 V) but nothing answers (CAN ERROR)"),
            "{said}"
        );
        nap.set(true, 14.1);
        until(&erx, "connected again", &|e| {
            matches!(e, Event::Connected(_))
        });
        ctx.send(Cmd::Record(None)).unwrap();
        until(&erx, "the end", &|e| {
            matches!(e, Event::Recording(Rec::Stopped { .. }))
        });
        drop(ctx);
        worker.join().unwrap();
    }

    /// ICA-237's done: a battery charger or maintainer at 13.6 V with the key off, the bus answering CAN ERROR to every
    /// request. It is first taken for the engine running, as an adapter whose CAN side is stuck would be: the adapter is
    /// let go and opened again. After `CHARGER_REOPENS` openings with nothing answering it is taken as the vehicle asleep:
    /// the adapter is opened once more with nothing sent and held, the window parks and says a charger or maintainer is
    /// the likely cause. Through an hour of the charger the adapter is opened again only after the backed-off waits (30 s,
    /// then twice as long each time up to 5 minutes), and the window stays parked. Once the engine runs (the battery rising
    /// over the charger's) it is connected to again, and the recording goes on in a second file.
    #[test]
    fn a_charger_with_can_error_parks_after_the_reopens() {
        use std::sync::atomic::Ordering::SeqCst;
        let _home = crate::TestHome::new("worker-charger-can-error");
        let nap = Nap::new();
        *nap.pauses.lock().unwrap() = 4.0;
        nap.can_error.store(true, SeqCst);
        let (ctx, erx, worker) = nap.worker();
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        until(&erx, "connection", &|e| matches!(e, Event::Connected(_)));
        ctx.send(record_start()).unwrap();
        let first = next_file(&erx);
        let opens = || nap.opens.lock().unwrap().clone();
        let opened = opens().len();
        nap.set(false, 13.6);
        until(
            &erx,
            "the adapter let go",
            &|e| matches!(e, Event::Status(s) if s.contains("opening the adapter again")),
        );
        let seen = until(&erx, "parked", &|e| {
            if matches!(e, Event::Connected(_)) {
                panic!("connected with nothing answering");
            }
            matches!(e, Event::Parked(true))
        });
        let said: Vec<&String> = seen
            .iter()
            .filter_map(|e| match e {
                Event::Status(s) => Some(s),
                _ => None,
            })
            .collect();
        assert!(
            said.iter().any(|s| s.starts_with(
                "Nothing has answered (CAN ERROR) through 3 openings of the adapter with the battery at 13.6 V: a \
                 battery charger or maintainer is the likely cause"
            )),
            "{said:?}"
        );
        assert_eq!(
            opens().len() - opened,
            icarus_obd::drive::CHARGER_REOPENS as usize,
            "opened again that many times"
        );
        assert_eq!(nap.quiet_opens.load(SeqCst), 1);
        // an hour of the charger: opened again only after the backed-off waits, held again each time, still parked; the
        // engine speed looked at every 2 s for the first 5 minutes (13.6 V is at the running level), then every 15 s
        let held = *nap.clock.lock().unwrap();
        let from = nap.mark();
        clock_past(&nap, held + 600.0);
        let probes: Vec<f64> = nap.sent.lock().unwrap()[from..]
            .iter()
            .filter(|(_, l)| l == "010C")
            .map(|(t, _)| *t)
            .collect();
        let gaps = |lo: f64, hi: f64| -> Vec<f64> {
            probes
                .windows(2)
                .filter(|w| w[0] >= held + lo && w[1] <= held + hi)
                .map(|w| w[1] - w[0])
                .collect()
        };
        let early = gaps(0.0, 280.0);
        assert!(
            !early.is_empty() && early.iter().all(|g| *g <= 5.0),
            "{early:?}"
        );
        let late = gaps(QUICK_LOOKS + 20.0, 600.0);
        assert!(
            !late.is_empty() && late.iter().all(|g| *g >= PARKED_LOOK - 1.0),
            "{late:?}"
        );
        *nap.pauses.lock().unwrap() = 40.0;
        clock_past(&nap, held + 3600.0);
        *nap.pauses.lock().unwrap() = 4.0;
        let night: Vec<f64> =
            opens()[opened + icarus_obd::drive::CHARGER_REOPENS as usize..].to_vec();
        let mut at = held;
        let mut wait = icarus_obd::drive::HELD_FIRST.as_secs_f64();
        for t in &night {
            assert!(
                *t - at >= wait - 5.0 && *t - at <= wait + 25.0,
                "{wait} s after {at}: {night:?}"
            );
            at = *t;
            wait = (wait * 2.0).min(icarus_obd::drive::HELD_MOST.as_secs_f64());
        }
        assert!((11..=15).contains(&night.len()), "{night:?}");
        assert_eq!(nap.quiet_opens.load(SeqCst), 1 + night.len());
        while let Ok(e) = erx.try_recv() {
            assert!(
                !matches!(e, Event::Parked(false)),
                "unparked by the charger"
            );
            if let Event::Status(s) = e {
                assert!(!s.contains("opening the adapter again"), "{s}");
            }
        }
        // the engine started: connected again, and the recording goes on
        nap.set(true, 14.1);
        until(&erx, "connected again", &|e| {
            matches!(e, Event::Connected(_))
        });
        let second = next_file(&erx);
        ctx.send(Cmd::Record(None)).unwrap();
        let seen = until(&erx, "the end", &|e| {
            matches!(e, Event::Recording(Rec::Stopped { .. }))
        });
        let Some(Event::Recording(Rec::Stopped { paths, .. })) = seen.last() else {
            unreachable!()
        };
        assert_eq!(paths, &vec![first, second]);
        drop(ctx);
        worker.join().unwrap();
    }

    /// ICA-180 (third review): a battery held at the charging level by a charger or maintainer, with nothing answering,
    /// does not unpark the window at every look (said once); the battery falling under the level and rising to it again
    /// (the engine started) does.
    #[test]
    fn a_charger_does_not_unpark_the_window() {
        let _home = crate::TestHome::new("worker-charger");
        let nap = Nap::new();
        let (ctx, erx, worker) = nap.worker();
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        until(&erx, "connection", &|e| matches!(e, Event::Connected(_)));
        ctx.send(Cmd::Live(vec![0x0D])).unwrap();
        nap.set(false, 13.6);
        let from = nap.mark();
        parks(&erx, false);
        until(
            &erx,
            "the charger said",
            &|e| matches!(e, Event::Status(s) if s.contains("a charger or maintainer")),
        );
        nap.looks(from, "ATRV", 3);
        // three looks at 13.6 V: still parked, nothing more said of it
        while let Ok(e) = erx.try_recv() {
            assert!(!matches!(e, Event::Parked(false)), "unparked by a charger");
            if let Event::Status(s) = &e {
                assert!(!s.contains("a charger or maintainer"), "said twice");
            }
        }
        let low = nap.mark();
        nap.set(false, 12.4);
        nap.looks(low, "ATRV", 1);
        nap.set(true, 14.1);
        let seen = until(&erx, "read again", &|e| matches!(e, Event::Parked(false)));
        assert!(!seen.is_empty());
        drop(ctx);
        worker.join().unwrap();
    }

    /// ICA-180 (review): an adapter that dies while the vehicle is parked (a Bluetooth adapter dropping at a stop) is
    /// let go as a recording's sweeps let one go, and opened again (ICA-112) once it is back: the recording goes on in
    /// a second file.
    #[test]
    fn an_adapter_that_dies_while_parked_is_opened_again() {
        let _home = crate::TestHome::new("worker-parked-dead");
        let nap = Nap::new();
        let (ctx, erx, worker) = nap.worker();
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        until(&erx, "connection", &|e| matches!(e, Event::Connected(_)));
        ctx.send(record_start()).unwrap();
        let first = next_file(&erx);
        nap.set(false, 12.4);
        parks(&erx, true);
        nap.dead.store(true, std::sync::atomic::Ordering::SeqCst);
        until(
            &erx,
            "the adapter let go",
            &|e| matches!(e, Event::Status(s) if s.contains("stopped answering while parked")),
        );
        nap.set(true, 14.1);
        nap.dead.store(false, std::sync::atomic::Ordering::SeqCst);
        until(&erx, "opened again", &|e| matches!(e, Event::Connected(_)));
        let second = next_file(&erx);
        ctx.send(Cmd::Record(None)).unwrap();
        let seen = until(&erx, "the end", &|e| {
            matches!(e, Event::Recording(Rec::Stopped { .. }))
        });
        let Some(Event::Recording(Rec::Stopped { paths, .. })) = seen.last() else {
            unreachable!()
        };
        assert_eq!(paths, &vec![first, second]);
        drop(ctx);
        worker.join().unwrap();
    }

    /// Waits (a real 30 s at most) for the counted clock to reach `t`.
    fn clock_past(nap: &Nap, t: f64) {
        let end = Instant::now() + Duration::from_secs(30);
        while *nap.clock.lock().unwrap() < t {
            assert!(Instant::now() < end, "the clock stopped short of {t}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// ICA-183's done for the codes, on a counted clock (each request to the vehicle 5 s here): while live values are
    /// read, the codes are read again every `codecheck::EVERY`; a code that appears during the drive (P0301 pending) is said
    /// once, in the status line and as a notice with no tone, and the one the connection read (P0171 stored) never. While
    /// the vehicle is parked nothing is checked, and nothing through a device set to listen only.
    #[test]
    fn a_new_code_during_a_drive_is_said_once_and_an_old_one_never() {
        use std::sync::atomic::Ordering::SeqCst;
        let _home = crate::TestHome::new("worker-code-check");
        let nap = Nap::new();
        // the worker waits for commands between its turns while values are read (a real 20 ms): long steps keep the
        // test short
        *nap.step.lock().unwrap() = 5.0;
        *nap.pauses.lock().unwrap() = 20.0;
        let (ctx, erx, worker) = nap.worker();
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        until(&erx, "connection", &|e| matches!(e, Event::Connected(_)));
        let asked = |from: usize| -> Vec<f64> {
            nap.sent.lock().unwrap()[from..]
                .iter()
                .filter(|(_, l)| l == "07")
                .map(|(t, _)| *t)
                .collect()
        };
        let connected = *nap.clock.lock().unwrap();
        let from = nap.mark();
        nap.new_code.store(true, SeqCst);
        ctx.send(Cmd::Live(vec![0x0C])).unwrap();
        // two checks: the first finds P0301, the second finds it again
        nap.looks(from, "07", 2);
        let checks = asked(from);
        assert!(
            checks[0] - connected >= crate::codecheck::EVERY
                && checks[1] - checks[0] >= crate::codecheck::EVERY,
            "{connected} {checks:?}"
        );
        // what was said by then: P0301 once, P0171 never
        clock_past(&nap, checks[1] + 20.0);
        let mut said = Vec::new();
        while let Ok(e) = erx.try_recv() {
            if let Event::Status(s) = e {
                said.push(s);
            }
        }
        let new: Vec<&String> = said
            .iter()
            .filter(|s| s.starts_with("A new trouble code"))
            .collect();
        assert_eq!(new.len(), 1, "{said:?}");
        assert!(new[0].contains("P0301 (pending, "), "{new:?}");
        let shown = nap.desk.shown();
        assert_eq!(shown.len(), 1, "{shown:?}");
        assert_eq!(shown[0].0, "New trouble code");
        assert!(
            shown[0].1.starts_with("P0301 (pending, ") && !shown[0].1.contains("P0171"),
            "{shown:?}"
        );
        assert!(
            nap.desk
                .ran
                .lock()
                .unwrap()
                .iter()
                .all(|(p, _)| p == icarus_obd::notify::NOTIFIER),
            "no tone"
        );
        // parked: no check, though one has long been due
        nap.set(false, 12.4);
        let slept = nap.mark();
        parks(&erx, false);
        clock_past(&nap, checks[1] + 2.0 * crate::codecheck::EVERY);
        assert!(asked(slept).is_empty(), "a check while parked");
        // the adapter set to listen only (the Settings page) since it connected: let go, nothing checked through it
        let set = nap.mark();
        crate::devices::Roles {
            listen: vec!["sim".into()],
        }
        .save()
        .unwrap();
        until(&erx, "let go", &|e| matches!(e, Event::Disconnected));
        assert!(asked(set).is_empty(), "a check through a listening device");
        drop(ctx);
        worker.join().unwrap();
    }

    /// ICA-237 review: an adapter whose CAN side sticks with the engine running (14.1 V, CAN ERROR to every request
    /// through it, and through any connection made until it heals about 3 minutes later) is taken for a charger after the
    /// openings and held, the window parked; but it is opened again as a connection after the backed-off waits, so the
    /// first opening after it heals connects and the drive is recorded again, in a second file.
    #[test]
    fn a_stuck_adapter_is_still_opened_again_while_held() {
        let _home = crate::TestHome::new("worker-stuck");
        let nap = Nap::new();
        *nap.pauses.lock().unwrap() = 4.0;
        let (ctx, erx, worker) = nap.worker();
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        until(&erx, "connection", &|e| matches!(e, Event::Connected(_)));
        ctx.send(record_start()).unwrap();
        let first = next_file(&erx);
        nap.set(true, 14.1);
        let heals = *nap.clock.lock().unwrap() + 180.0;
        *nap.heals.lock().unwrap() = Some(heals);
        let seen = until(&erx, "parked", &|e| matches!(e, Event::Parked(true)));
        assert!(
            seen.iter().any(
                |e| matches!(e, Event::Status(s) if s.contains("a battery charger or maintainer"))
            ),
            "taken for a charger"
        );
        until(&erx, "connected again", &|e| {
            matches!(e, Event::Connected(_))
        });
        assert!(*nap.clock.lock().unwrap() >= heals);
        let second = next_file(&erx);
        ctx.send(Cmd::Record(None)).unwrap();
        let seen = until(&erx, "the end", &|e| {
            matches!(e, Event::Recording(Rec::Stopped { .. }))
        });
        let Some(Event::Recording(Rec::Stopped { paths, .. })) = seen.last() else {
            unreachable!()
        };
        assert_eq!(paths, &vec![first, second], "recorded again once reset");
        drop(ctx);
        worker.join().unwrap();
    }

    /// ICA-237 review: the live values' adapter, let go for the engine shown running, is opened again by the worker;
    /// one that does not come back (gone) is let go after a few tries and the window told the connection is gone, so its
    /// own tries, switching and unplug handling take over (ICA-233). And while another program records (the recording
    /// lock held), the worker does not open the adapter again at all, and lets it go saying why.
    #[test]
    fn a_live_adapter_that_does_not_come_back_is_let_go() {
        use std::sync::atomic::Ordering::SeqCst;
        let _home = crate::TestHome::new("worker-live-gone");
        let nap = Nap::new();
        nap.can_error.store(true, SeqCst);
        let (ctx, erx, worker) = nap.worker();
        // a made-up USB adapter's port: a real one as far as the recording lock goes (the harness opens the simulated
        // vehicle at it)
        let reading = |erx: &mpsc::Receiver<Event>| {
            ctx.send(Cmd::Connect(BARE_CHIP.into())).unwrap();
            until(erx, "connection", &|e| matches!(e, Event::Connected(_)));
            ctx.send(Cmd::Live(vec![0x0C])).unwrap();
            until(erx, "a value", &|e| matches!(e, Event::Reading { .. }));
            nap.set(false, 14.1);
            until(
                erx,
                "the adapter let go",
                &|e| matches!(e, Event::Status(s) if s.contains("opening the adapter again")),
            );
        };
        // gone: let go after the tries, the window told
        reading(&erx);
        nap.dead.store(true, SeqCst);
        let seen = until(&erx, "the window told", &|e| {
            matches!(e, Event::Disconnected)
        });
        assert!(
            seen.iter().any(
                |e| matches!(e, Event::Status(s) if s.starts_with("The adapter did not open again"))
            ),
            "said why"
        );
        assert_eq!(nap.quiet_opens.load(SeqCst), 0);
        // another program records now (it holds the recording lock): never opened again by the worker
        nap.dead.store(false, SeqCst);
        nap.set(true, 12.6);
        reading(&erx);
        let opened = nap.opens.lock().unwrap().len();
        let elsewhere = icarus_obd::reclock::take().unwrap();
        let seen = until(&erx, "the window told", &|e| {
            matches!(e, Event::Disconnected)
        });
        assert!(
            seen.iter().any(|e| matches!(e, Event::Status(s) if s.contains("another program records this vehicle"))),
            "said why"
        );
        assert_eq!(nap.opens.lock().unwrap().len(), opened, "not opened");
        assert_eq!(nap.quiet_opens.load(SeqCst), 0);
        drop(elsewhere);
        drop(ctx);
        worker.join().unwrap();
    }

    /// A made-up adapter's port, on a bare USB-serial chip whose product string names no OBD adapter: the window's gate
    /// (`devices::may_open_by_itself`) would not open it by itself, so it is connected only when I pick it.
    const BARE_CHIP: &str =
        "/dev/serial/by-id/usb-Silicon_Labs_CP2102_USB_to_UART_Bridge_Controller_0001-if00-port0";

    /// ICA-237 review: an adapter I picked, on a chip that does not name itself an OBD adapter (so the gate would not open
    /// it by itself), drops while a drive is recorded: the worker opens that same device again, as it opens any it
    /// connected to (the gate is for a device nobody chose, and the worker opens no other), and the recording goes on.
    #[test]
    fn a_picked_adapter_is_opened_again_mid_recording() {
        use std::sync::atomic::Ordering::SeqCst;
        let _home = crate::TestHome::new("worker-picked-reopen");
        let nap = Nap::new();
        let (ctx, erx, worker) = nap.worker();
        ctx.send(Cmd::Connect(BARE_CHIP.into())).unwrap();
        until(&erx, "connection", &|e| matches!(e, Event::Connected(_)));
        ctx.send(record_start()).unwrap();
        let first = next_file(&erx);
        let opened = nap.opens.lock().unwrap().len();
        nap.dead.store(true, SeqCst);
        until(
            &erx,
            "the adapter dropped",
            &|e| matches!(e, Event::Status(s) if s.contains("stopped answering")),
        );
        nap.dead.store(false, SeqCst);
        until(&erx, "opened again", &|e| matches!(e, Event::Connected(_)));
        assert!(nap.opens.lock().unwrap().len() > opened);
        until(&erx, "rows after it", &|e| {
            matches!(e, Event::Recording(Rec::Rows(_)))
        });
        ctx.send(Cmd::Record(None)).unwrap();
        let seen = until(&erx, "the end", &|e| {
            matches!(e, Event::Recording(Rec::Stopped { .. }))
        });
        let Some(Event::Recording(Rec::Stopped { paths, .. })) = seen.last() else {
            unreachable!()
        };
        assert_eq!(paths, &vec![first], "one recording through the drop");
        drop(ctx);
        worker.join().unwrap();
    }

    /// An adapter that never opens, for the tests.
    const NOWHERE: &str = "tcp:nowhere:35000";

    /// ICA-237 (second review): a connection I ask for during a recording that does not connect leaves the worker with
    /// the adapter it held: its drop is opened again on that one, not on the one that never connected.
    #[test]
    fn a_failed_connection_keeps_the_adapter_held() {
        use std::sync::atomic::Ordering::SeqCst;
        let _home = crate::TestHome::new("worker-failed-connect");
        let nap = Nap::new();
        let (ctx, erx, worker) = nap.worker();
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        until(&erx, "connection", &|e| matches!(e, Event::Connected(_)));
        ctx.send(record_start()).unwrap();
        next_file(&erx);
        ctx.send(Cmd::Connect(NOWHERE.into())).unwrap();
        until(&erx, "the failure", &|e| matches!(e, Event::Failed(_)));
        until(&erx, "the recording's adapter again", &|e| {
            matches!(e, Event::Connected(_))
        });
        let specs = nap.specs.lock().unwrap().clone();
        let after = specs.iter().position(|s| s == NOWHERE).unwrap();
        assert!(
            specs[after + 1..].iter().all(|s| s == "sim") && specs.len() > after + 1,
            "{specs:?}"
        );
        until(&erx, "rows", &|e| {
            matches!(e, Event::Recording(Rec::Rows(_)))
        });
        nap.dead.store(false, SeqCst);
        drop(ctx);
        worker.join().unwrap();
    }

    /// ICA-80 (second review): a device set to listen only by another program (its roles file written, not saved in
    /// this one) is noticed within `ROLES_LOOK` on the clock, and let go.
    #[test]
    fn an_adapter_set_to_listen_only_elsewhere_is_let_go() {
        let _home = crate::TestHome::new("worker-listen-elsewhere");
        let nap = Nap::new();
        let (ctx, erx, worker) = nap.worker();
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        until(&erx, "connection", &|e| matches!(e, Event::Connected(_)));
        ctx.send(Cmd::Live(vec![0x0C])).unwrap();
        until(&erx, "a value", &|e| matches!(e, Event::Reading { .. }));
        let path = icarus_obd::roles::Roles::path().unwrap();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let text = crate::devices::Roles {
            listen: vec!["sim".into()],
        }
        .text();
        let generation = icarus_obd::roles::Roles::generation();
        std::fs::write(&path, text).unwrap();
        assert_eq!(
            icarus_obd::roles::Roles::generation(),
            generation,
            "no save here"
        );
        let seen = until(&erx, "let go", &|e| matches!(e, Event::Disconnected));
        assert!(
            seen.iter().any(
                |e| matches!(e, Event::Status(s) if s.starts_with("The adapter is let go") && s.contains("listen only"))
            ),
            "said why"
        );
        drop(ctx);
        worker.join().unwrap();
    }

    /// ICA-80 (review): a device set to listen only after it connected is talked through no more: the worker lets go of
    /// it at once (it was reading live values), says why, and sends nothing more through it.
    #[test]
    fn an_adapter_set_to_listen_only_is_let_go() {
        let _home = crate::TestHome::new("worker-listen-later");
        let nap = Nap::new();
        let (ctx, erx, worker) = nap.worker();
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        until(&erx, "connection", &|e| matches!(e, Event::Connected(_)));
        ctx.send(Cmd::Live(vec![0x0C])).unwrap();
        until(&erx, "a value", &|e| matches!(e, Event::Reading { .. }));
        crate::devices::Roles {
            listen: vec!["sim".into()],
        }
        .save()
        .unwrap();
        let seen = until(&erx, "let go", &|e| matches!(e, Event::Disconnected));
        assert!(
            seen.iter()
                .any(|e| matches!(e, Event::Status(s) if s.starts_with("The adapter is let go") && s.contains("listen only"))),
            "said why"
        );
        let after = nap.mark();
        // live values asked for again: nothing to read them through (the battery's answer shows the commands were taken)
        ctx.send(Cmd::Live(vec![0x0C])).unwrap();
        ctx.send(Cmd::Battery).unwrap();
        until(&erx, "the battery", &|e| matches!(e, Event::Battery(None)));
        assert_eq!(nap.mark(), after, "nothing sent through it");
        drop(ctx);
        worker.join().unwrap();
    }

    /// ICA-180 (a bug found in review): a new adapter counts its answers from nothing, so the worker hears a read I ask
    /// for answered on it (the on-board test results, here longer than `PARKED_AFTER` on the clock) and a recording that
    /// falls silent right after parks `PARKED_AFTER` after those answers, as on the first connection, not at once.
    #[test]
    fn answers_on_a_new_connection_are_heard() {
        use std::sync::atomic::Ordering::SeqCst;
        let _home = crate::TestHome::new("worker-answers-seen");
        let nap = Nap::new();
        let (ctx, erx, worker) = nap.worker();
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        until(&erx, "connection", &|e| matches!(e, Event::Connected(_)));
        // many answers on the first adapter
        ctx.send(Cmd::Live(vec![0x0C])).unwrap();
        let count = std::cell::Cell::new(0);
        until(&erx, "many values", &|e| {
            if matches!(e, Event::Reading { .. }) {
                count.set(count.get() + 1);
            }
            count.get() >= 400
        });
        // a second adapter, recording; the on-board tests read through it, and the vehicle silent after them
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        until(&erx, "the second connection", &|e| {
            matches!(e, Event::Connected(_))
        });
        ctx.send(record_start()).unwrap();
        next_file(&erx);
        *nap.step.lock().unwrap() = 4.0;
        nap.sleep_after_tests.store(true, SeqCst);
        ctx.send(Cmd::SelfTests).unwrap();
        until(&erx, "the results", &|e| matches!(e, Event::SelfTests(_)));
        parks(&erx, true);
        let slept = nap.slept.lock().unwrap().expect("the tests read");
        let since = |(t, _): &(f64, String)| *t >= slept;
        let from = nap.sent.lock().unwrap().iter().position(since).unwrap();
        // the file is said closed just before the first look is sent: wait for it
        nap.looks(from, "ATRV", 1);
        let sent = nap.sent.lock().unwrap();
        let look = sent
            .iter()
            .find(|(t, l)| *t >= slept && l == "ATRV")
            .map(|(t, _)| *t)
            .expect("a look");
        assert!(look - slept >= PARKED_AFTER - 1.0, "{slept} {look}");
        drop(sent);
        drop(ctx);
        worker.join().unwrap();
    }

    /// ICA-183 (review): a code set while the adapter was let go and opened again (the live values unanswered with the
    /// engine shown running) is said as the adapter comes back on the same vehicle, from the new connection's own read,
    /// not five minutes later; the code the first connection read is not said.
    #[test]
    fn a_code_set_while_the_adapter_was_gone_is_said_when_it_comes_back() {
        use std::sync::atomic::Ordering::SeqCst;
        let _home = crate::TestHome::new("worker-code-reopen");
        let nap = Nap::new();
        nap.can_error.store(true, SeqCst);
        let (ctx, erx, worker) = nap.worker();
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        until(&erx, "connection", &|e| matches!(e, Event::Connected(_)));
        ctx.send(Cmd::Live(vec![0x0C])).unwrap();
        until(&erx, "a value", &|e| matches!(e, Event::Reading { .. }));
        let start = *nap.clock.lock().unwrap();
        nap.set(false, 14.1);
        until(
            &erx,
            "the adapter let go",
            &|e| matches!(e, Event::Status(s) if s.contains("opening the adapter again")),
        );
        nap.new_code.store(true, SeqCst);
        nap.set(true, 14.1);
        let seen = until(
            &erx,
            "the new code said",
            &|e| matches!(e, Event::Status(s) if s.starts_with("A new trouble code")),
        );
        assert!(seen.iter().any(|e| matches!(e, Event::Connected(_))));
        assert!(
            *nap.clock.lock().unwrap() - start < crate::codecheck::EVERY,
            "said as it came back, not by the next check"
        );
        let shown = nap.desk.shown();
        assert_eq!(shown.len(), 1, "{shown:?}");
        assert!(shown[0].1.starts_with("P0301 (pending, "), "{shown:?}");
        drop(ctx);
        worker.join().unwrap();
    }

    /// ICA-183 (second review): a vehicle that gives no VIN is the same vehicle when the worker opens its adapter again
    /// (the same adapter): a code set while the adapter was gone is said as it comes back, the old one not.
    #[test]
    fn a_vehicle_with_no_vin_keeps_its_codes_through_a_reopen() {
        use std::sync::atomic::Ordering::SeqCst;
        let _home = crate::TestHome::new("worker-code-no-vin");
        let nap = Nap::new();
        nap.no_vin.store(true, SeqCst);
        nap.can_error.store(true, SeqCst);
        let (ctx, erx, worker) = nap.worker();
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        let seen = until(&erx, "connection", &|e| matches!(e, Event::Connected(_)));
        let Some(Event::Connected(info)) = seen.last() else {
            unreachable!()
        };
        assert!(info.vin.is_none());
        ctx.send(Cmd::Live(vec![0x0C])).unwrap();
        until(&erx, "a value", &|e| matches!(e, Event::Reading { .. }));
        nap.set(false, 14.1);
        until(
            &erx,
            "the adapter let go",
            &|e| matches!(e, Event::Status(s) if s.contains("opening the adapter again")),
        );
        nap.new_code.store(true, SeqCst);
        nap.set(true, 14.1);
        until(
            &erx,
            "the new code said",
            &|e| matches!(e, Event::Status(s) if s.starts_with("A new trouble code")),
        );
        let shown = nap.desk.shown();
        assert_eq!(shown.len(), 1, "{shown:?}");
        assert!(shown[0].1.starts_with("P0301 (pending, "), "{shown:?}");
        drop(ctx);
        worker.join().unwrap();
    }

    /// ICA-183 (second review): a module that did not answer the connection's code read (asleep then) is learned from
    /// its first answer to a check, what it already had said as nothing new; a code it gives after that is said.
    #[test]
    fn a_module_first_heard_at_a_check_is_learned_not_said() {
        use std::sync::atomic::Ordering::SeqCst;
        let _home = crate::TestHome::new("worker-code-late-module");
        let nap = Nap::new();
        *nap.step.lock().unwrap() = 5.0;
        *nap.pauses.lock().unwrap() = 20.0;
        let (ctx, erx, worker) = nap.worker();
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        until(&erx, "connection", &|e| matches!(e, Event::Connected(_)));
        let from = nap.mark();
        *nap.pending.lock().unwrap() = "7E8 02 47 00\r7EA 04 47 01 07 00".into();
        nap.new_code.store(true, SeqCst);
        ctx.send(Cmd::Live(vec![0x0C])).unwrap();
        nap.looks(from, "07", 1);
        let first = nap.mark();
        *nap.pending.lock().unwrap() = "7E8 02 47 00\r7EA 06 47 02 07 00 07 01".into();
        nap.looks(first, "07", 1);
        let t = *nap.clock.lock().unwrap();
        clock_past(&nap, t + 20.0);
        let shown = nap.desk.shown();
        assert_eq!(shown.len(), 1, "{shown:?}");
        assert!(shown[0].1.starts_with("P0701 (pending, "), "{shown:?}");
        drop(ctx);
        worker.join().unwrap();
    }

    /// ICA-183 (review): after a clear the codes read again are the drive's start, so a cleared code that comes back
    /// (P0171, pending now) is said at the next check.
    #[test]
    fn a_cleared_code_that_comes_back_is_said() {
        use std::sync::atomic::Ordering::SeqCst;
        let _home = crate::TestHome::new("worker-code-clear");
        let nap = Nap::new();
        nap.engine_off.store(true, SeqCst);
        *nap.step.lock().unwrap() = 5.0;
        *nap.pauses.lock().unwrap() = 20.0;
        let (ctx, erx, worker) = nap.worker();
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        let seen = until(&erx, "connection", &|e| matches!(e, Event::Connected(_)));
        let Some(Event::Connected(info)) = seen.last() else {
            unreachable!()
        };
        assert!(
            info.codes
                .iter()
                .any(|(_, _, l)| l.contains(&"P0171".to_string())),
            "{:?}",
            info.codes
        );
        ctx.send(Cmd::Clear {
            target: None,
            on: info.connection.clone(),
        })
        .unwrap();
        let seen = until(&erx, "the clear", &|e| {
            matches!(
                e,
                Event::Cleared(..) | Event::ClearFailed(_) | Event::Failed(_)
            )
        });
        assert!(
            matches!(seen.last(), Some(Event::Cleared(..))),
            "not cleared"
        );
        *nap.pending.lock().unwrap() = "7E8 04 47 01 01 71".into();
        nap.new_code.store(true, SeqCst);
        ctx.send(Cmd::Live(vec![0x0D])).unwrap();
        let seen = until(
            &erx,
            "the code said",
            &|e| matches!(e, Event::Status(s) if s.starts_with("A new trouble code")),
        );
        let Some(Event::Status(said)) = seen.last() else {
            unreachable!()
        };
        assert!(said.contains("P0171 (pending, "), "{said}");
        drop(ctx);
        worker.join().unwrap();
    }

    /// ICA-113 through the window's worker: connecting to the simulated vehicle leaves its calibration ID and verification
    /// number in its folder (the test home's state folder, where its record is), and a drive recorded on that connection
    /// names them at its top.
    #[test]
    fn connecting_keeps_the_calibration_and_a_recording_names_it() {
        let home = crate::TestHome::new("worker-calibration");
        let (ctx, crx) = mpsc::channel();
        let (etx, erx) = mpsc::channel();
        let worker = crate::TestWorker::start(ctx.clone(), move || {
            let open = |_: &str| -> Result<Elm, String> {
                Elm::connect(Box::new(icarus_obd::sim::SimCar::new())).map_err(|e| e.to_string())
            };
            run_with(
                crx,
                etx,
                icarus_obd::fence::Fence::default,
                || {},
                &open,
                &|| Ok(()),
            )
        });
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        until(&erx, "connection", &|e| matches!(e, Event::Connected(_)));
        let dir = icarus_obd::calibration::folder(icarus_obd::sim::VIN).unwrap();
        assert!(dir.starts_with(&home.dir), "{dir:?}");
        let kept = icarus_obd::calibration::load(&dir).unwrap();
        assert_eq!(kept.seen.len(), 1, "{kept:?}");
        assert_eq!(
            icarus_obd::calibration::label(&kept.seen[0].modules),
            "7E8 ICARUS-SIM-CAL01 (CVN 1CA50F3E); 7E9 ICARUS-SIM-TCM01"
        );
        ctx.send(Cmd::Record(Some(RecordStart {
            gps: None,
            settings_error: None,
            watch_slow: vec![],
            quiet: true,
            watch: vec![],
        })))
        .unwrap();
        // the first file, made with the first row (ICA-180)
        let path = next_file(&erx);
        ctx.send(Cmd::Record(None)).unwrap();
        until(&erx, "the end", &|e| {
            matches!(e, Event::Recording(Rec::Stopped { .. }))
        });
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains(
                "\n# calibration: 7E8 ICARUS-SIM-CAL01 (CVN 1CA50F3E); 7E9 ICARUS-SIM-TCM01\n"
            ),
            "{text}"
        );
        assert!(!text.contains(icarus_obd::sim::VIN), "never the VIN");
        drop(ctx);
        worker.join().unwrap();
        drop(home);
    }

    /// Review of ICA-208: the adapter drops while recording and stays away; Stop then ends the recording and tells the window
    /// the connection is gone (Disconnected, before the rows are said), so it connects again by itself instead of showing
    /// a link with frozen values. Quit (the window closing) ends the worker.
    #[test]
    fn stopping_a_recording_whose_adapter_is_gone_says_disconnected() {
        let home = crate::TestHome::new("worker-lost");
        let (ctx, crx) = mpsc::channel();
        let (etx, erx) = mpsc::channel();
        let opens = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let o = opens.clone();
        let worker = crate::TestWorker::start(ctx.clone(), move || {
            let open = move |_: &str| -> Result<Elm, String> {
                if o.fetch_add(1, std::sync::atomic::Ordering::SeqCst) > 0 {
                    return Err("no adapter".into());
                }
                Elm::connect(Box::new(icarus_obd::sim::SimCar::new().dying_after(400)))
                    .map_err(|e| e.to_string())
            };
            run_with(
                crx,
                etx,
                icarus_obd::fence::Fence::default,
                || {},
                &open,
                &|| Ok(()),
            )
        });
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        until(&erx, "connection", &|e| matches!(e, Event::Connected(_)));
        ctx.send(Cmd::Record(Some(RecordStart {
            gps: None,
            settings_error: None,
            watch_slow: vec![],
            quiet: true,
            watch: icarus_obd::drive::WATCH_DEFAULT
                .iter()
                .map(|w| w.to_string())
                .collect(),
        })))
        .unwrap();
        until(
            &erx,
            "the drop",
            &|e| matches!(e, Event::Status(s) if s.contains("stopped answering")),
        );
        ctx.send(Cmd::Record(None)).unwrap();
        let seen = until(&erx, "the end", &|e| {
            matches!(e, Event::Recording(Rec::Stopped { .. }))
        });
        let at = |f: &dyn Fn(&Event) -> bool| seen.iter().position(f);
        let gone = at(&|e| matches!(e, Event::Disconnected)).expect("disconnected");
        let stopped = at(&|e| matches!(e, Event::Recording(Rec::Stopped { .. }))).unwrap();
        assert!(gone < stopped, "the link said gone first, then the rows");
        ctx.send(Cmd::Quit).unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        while !worker.is_finished() {
            assert!(Instant::now() < end, "Quit ends the worker");
            std::thread::sleep(Duration::from_millis(20));
        }
        worker.join().unwrap();
        drop(ctx);
        drop(home);
    }

    /// Another vehicle's VIN, made up: the adapter comes back on a different vehicle.
    pub(crate) const OTHER: &str = "5TFICARUSDONOR001";

    /// The adapters this worker test opens: the simulated vehicle (`sim`, engine off) and the same one giving another VIN
    /// (`other`).
    pub(crate) fn two_vehicles(spec: &str) -> Result<Elm, String> {
        let car = match spec {
            "sim" => icarus_obd::sim::SimCar::engine_off(),
            "other" => icarus_obd::sim::SimCar::engine_off().with_vin(OTHER),
            s => return Err(format!("no adapter {s} in this test")),
        };
        Elm::connect(Box::new(car)).map_err(|e| e.to_string())
    }

    /// The events up to the first one `ok` takes, that one last; panics after 30 s.
    fn until(erx: &mpsc::Receiver<Event>, what: &str, ok: &dyn Fn(&Event) -> bool) -> Vec<Event> {
        let end = Instant::now() + Duration::from_secs(30);
        let mut seen = Vec::new();
        while Instant::now() < end {
            if let Ok(e) = erx.recv_timeout(Duration::from_millis(200)) {
                let done = ok(&e);
                seen.push(e);
                if done {
                    return seen;
                }
            }
        }
        panic!("no {what}");
    }

    /// ICA-105: a clear (and a routine and a setting change) confirmed on the simulated vehicle, then the adapter connects
    /// again and the vehicle there gives another VIN. The window's dialogs close on that Connected event; the stale
    /// commands are each refused, with no request on the bus (not even the report's reads before a clear, or the settings
    /// read again after a change). The same change confirmed on the new connection goes.
    #[test]
    fn a_write_confirmed_on_an_earlier_connection_is_refused_with_nothing_sent() {
        use crate::confirm::{Asked, Confirms};
        let home = crate::TestHome::new("worker-ica105");
        let (ctx, crx) = mpsc::channel();
        let (etx, erx) = mpsc::channel();
        let worker = crate::TestWorker::start(ctx.clone(), move || {
            run_with(
                crx,
                etx,
                icarus_obd::fence::Fence::default,
                || {},
                &two_vehicles,
                &icarus_obd::lock::session_allows_changes,
            )
        });
        let connected = |erx: &mpsc::Receiver<Event>| -> Connection {
            let seen = until(erx, "connection", &|e| matches!(e, Event::Connected(_)));
            let Some(Event::Connected(info)) = seen.last() else {
                unreachable!()
            };
            let c = info.connection.clone();
            // what the connection read went out: reported once, before anything else is asked
            until(erx, "the connection's requests", &|e| {
                matches!(e, Event::Sent(_))
            });
            c
        };
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        let first = connected(&erx);
        assert_eq!(first.number, 1);
        assert_eq!(first.vin.as_deref(), Some(icarus_obd::sim::VIN));
        // the person says yes on the first connection: the commands as the window builds them, and its dialogs open
        let chime = icarus_obd::sim::settings().remove(0);
        let off = chime.values["off"].clone();
        let stale = || {
            [
                Cmd::Clear {
                    target: None,
                    on: first.clone(),
                },
                Cmd::Service {
                    def: icarus_obd::sim::services().remove(1),
                    on: first.clone(),
                },
                Cmd::SettingChange {
                    def: chime.clone(),
                    value: Some(off.clone()),
                    on: first.clone(),
                },
            ]
        };
        let mut dialogs = Confirms {
            clear: Some(Asked {
                what: (None, "every module".into()),
                on: first.clone(),
            }),
            ..Default::default()
        };
        // the adapter connects again, to another vehicle
        ctx.send(Cmd::Connect("other".into())).unwrap();
        let seen = until(&erx, "the second connection", &|e| {
            matches!(e, Event::Connected(_))
        });
        for e in &seen {
            dialogs.on_event(e);
        }
        assert!(dialogs.clear.is_none(), "the dialog closed on Connected");
        let Some(Event::Connected(info)) = seen.last() else {
            unreachable!()
        };
        let second = info.connection.clone();
        assert_eq!(second.number, 2);
        assert_eq!(second.vin.as_deref(), Some(OTHER));
        until(&erx, "the connection's requests", &|e| {
            matches!(e, Event::Sent(_))
        });
        // the stale yeses arrive: each refused, nothing sent
        for c in stale() {
            ctx.send(c).unwrap();
        }
        ctx.send(Cmd::Disconnect).unwrap();
        let after = until(&erx, "the disconnect", &|e| {
            matches!(e, Event::Disconnected)
        });
        let earlier = |m: &str| m.contains("earlier connection") && m.contains("nothing was sent");
        assert!(after.iter().any(
            |e| matches!(e, Event::ClearFailed(m) if m.starts_with("not cleared") && earlier(m))
        ));
        assert!(after
            .iter()
            .any(|e| matches!(e, Event::ServiceDone(Err(m)) if earlier(m))));
        assert!(after
            .iter()
            .any(|e| matches!(e, Event::SettingDone(Err(m)) if earlier(m))));
        for e in &after {
            assert!(
                !matches!(e, Event::Sent(_) | Event::Settings(_) | Event::Cleared(..)),
                "something went onto the bus for a stale yes"
            );
        }
        // once disconnected, a yes for the connection that was last open is refused too
        ctx.send(Cmd::SettingChange {
            def: chime.clone(),
            value: Some(off.clone()),
            on: second.clone(),
        })
        .unwrap();
        let ended = until(&erx, "the refusal", &|e| matches!(e, Event::SettingDone(_)));
        assert!(
            matches!(ended.last(), Some(Event::SettingDone(Err(m))) if m.contains("has ended")),
            "{:?}",
            ended.len()
        );
        // a change confirmed on the connection open now goes to that vehicle
        ctx.send(Cmd::Connect("other".into())).unwrap();
        let third = connected(&erx);
        assert_eq!(third.number, 3);
        ctx.send(Cmd::SettingChange {
            def: chime,
            value: Some(off),
            on: third,
        })
        .unwrap();
        let done = until(&erx, "the change", &|e| matches!(e, Event::SettingDone(_)));
        assert!(
            matches!(done.last(), Some(Event::SettingDone(Ok(_)))),
            "the change on the connection open now went"
        );
        let sent = until(&erx, "the change's requests", &|e| {
            matches!(e, Event::Sent(_))
        });
        let Some(Event::Sent(v)) = sent.last() else {
            unreachable!()
        };
        assert!(
            v.iter()
                .any(|(_, id, b)| *id == 0x7C0 && b.first() == Some(&0x2E)),
            "the write reached the cluster"
        );
        drop(ctx);
        worker.join().unwrap();
        drop(home);
    }

    /// ICA-200: on a simulated vehicle whose profile (a user file written for the test, picked by the VIN) names no airbag
    /// module, the window's clear of a module the sweep found and the profile does not name (the ABS module at 7B0) is
    /// refused with module data's reason, and nothing is sent (not even the report's reads); a listed airbag ID is refused
    /// too; the engine, which the profile names with a kind, still clears.
    #[test]
    fn a_bench_make_goes_with_its_connection_and_never_reaches_a_friends_car() {
        // ICA-222 review: toyota named for a bench ECM (blank VIN), then the adapter disconnected and a friend's car of a
        // make with no profile connected: it gets no bench make (no Toyota profile, its tests or settings), and a clear of
        // its engine is refused by the caution with nothing sent. A reconnect of the bench ECM starts without it too, and
        // a bench make named for a well-formed VIN is not used (and said).
        const FRIEND: &str = "ZZFICARUSFRND0001";
        let _home = crate::TestHome::new("worker-ica222");
        let (ctx, crx) = mpsc::channel();
        let (etx, erx) = mpsc::channel();
        let worker = crate::TestWorker::start(ctx.clone(), move || {
            run_with(
                crx,
                etx,
                icarus_obd::fence::Fence::default,
                || {},
                &|spec: &str| {
                    let vin = match spec {
                        "bench" => "",
                        "friend" => FRIEND,
                        s => return Err(format!("no adapter {s} in this test")),
                    };
                    Elm::connect(Box::new(
                        icarus_obd::sim::SimCar::engine_off().with_vin(vin),
                    ))
                    .map_err(|e| e.to_string())
                },
                &icarus_obd::lock::session_allows_changes,
            )
        });
        let connect = |spec: &str| {
            ctx.send(Cmd::Connect(spec.into())).unwrap();
            let seen = until(&erx, "the connection", &|e| {
                matches!(e, Event::Connected(_))
            });
            let Some(Event::Connected(info)) = seen.into_iter().last() else {
                unreachable!()
            };
            info
        };
        ctx.send(Cmd::BenchMake(Some("toyota".into()))).unwrap();
        let bench = connect("bench");
        let made = bench.make.as_ref().unwrap();
        assert!(made.chosen, "{made:?}");
        assert_eq!(made.words(), "make chosen by me: toyota, VIN blank");
        assert_eq!(
            bench.profile.as_ref().map(|p| p.id.as_str()),
            Some("toyota")
        );
        // the same bench ECM connected again (as an auto-connect or a reconnect does): no make
        let again = connect("bench");
        assert!(!again.make.as_ref().unwrap().chosen);
        assert!(again.profile.is_none());
        // named again, disconnected before connecting: forgotten
        ctx.send(Cmd::BenchMake(Some("toyota".into()))).unwrap();
        ctx.send(Cmd::Disconnect).unwrap();
        until(&erx, "the disconnect", &|e| {
            matches!(e, Event::Disconnected)
        });
        let friend = connect("friend");
        let made = friend.make.as_ref().unwrap();
        assert_eq!((made.make.as_deref(), made.chosen), (None, false));
        assert!(friend.profile.is_none());
        assert!(
            friend.tests.is_empty() && friend.settings.is_empty() && friend.services.is_empty()
        );
        until(&erx, "the connection's requests", &|e| {
            matches!(e, Event::Sent(_))
        });
        ctx.send(Cmd::Clear {
            target: Some((0x7E0, 0x7E8, Dialect::Uds)),
            on: friend.connection.clone(),
        })
        .unwrap();
        // a bench make named for the friend's car itself: not used, and why said
        ctx.send(Cmd::BenchMake(Some("toyota".into()))).unwrap();
        ctx.send(Cmd::Connect("friend".into())).unwrap();
        let seen = until(&erx, "the second connection", &|e| {
            matches!(e, Event::Connected(_))
        });
        let refused = seen.iter().find_map(|e| match e {
            Event::ClearFailed(m) => Some(m.clone()),
            _ => None,
        });
        let refused = refused.expect("the clear was refused");
        assert!(refused.contains("could be the airbag module"), "{refused}");
        assert!(
            !seen
                .iter()
                .any(|e| matches!(e, Event::Cleared(..) | Event::ReportSaved(_))),
            "nothing cleared"
        );
        assert!(seen.iter().any(|e| matches!(e, Event::Status(s) if s.starts_with("Bench make not used") && s.contains("names no profile"))));
        let Some(Event::Connected(info)) = seen.last() else {
            unreachable!()
        };
        assert!(info.make.is_err());
        ctx.send(Cmd::Quit).unwrap();
        worker.join().unwrap();
    }

    /// ICA-222, second review. (1) The window's clear reads the VIN again on the live link: a bench ECM kept toyota on a
    /// blank VIN, then reads a well-formed VIN of a make with no profile; its engine's clear is refused, the VIN read
    /// again the only thing sent. (2) The link keeps a bench make only when the window uses it: blank for the binding,
    /// Toyota's VIN for the Vehicle page, blank again at a test's start; the window said the make was not used, and the
    /// test is refused by the caution (the make is not known), not let through on a make the link kept.
    #[test]
    fn a_bench_make_follows_the_vin_on_the_live_link() {
        const FRIEND: &str = "ZZFICARUSFRND0001";
        let _home = crate::TestHome::new("worker-ica222-live");
        let (ctx, crx) = mpsc::channel();
        let (etx, erx) = mpsc::channel();
        let worker = crate::TestWorker::start(ctx.clone(), move || {
            run_with(
                crx,
                etx,
                icarus_obd::fence::Fence::default,
                || {},
                &|spec: &str| {
                    // each VIN read in turn: the binding's, the Vehicle page's, then the write's
                    let vins: &[&str] = match spec {
                        "later-friend" => &["", "", FRIEND],
                        "flapping" => &["", icarus_obd::sim::VIN, ""],
                        s => return Err(format!("no adapter {s} in this test")),
                    };
                    Elm::connect(Box::new(
                        icarus_obd::sim::SimCar::engine_off().with_vins(vins),
                    ))
                    .map_err(|e| e.to_string())
                },
                &icarus_obd::lock::session_allows_changes,
            )
        });
        ctx.send(Cmd::BenchMake(Some("toyota".into()))).unwrap();
        ctx.send(Cmd::Connect("later-friend".into())).unwrap();
        let seen = until(&erx, "the connection", &|e| {
            matches!(e, Event::Connected(_))
        });
        let Some(Event::Connected(info)) = seen.last() else {
            unreachable!()
        };
        assert!(info.make.as_ref().unwrap().chosen);
        until(&erx, "the connection's requests", &|e| {
            matches!(e, Event::Sent(_))
        });
        ctx.send(Cmd::Clear {
            target: Some((0x7E0, 0x7E8, Dialect::Uds)),
            on: info.connection.clone(),
        })
        .unwrap();
        let seen = until(&erx, "the refusal", &|e| matches!(e, Event::ClearFailed(_)));
        let Some(Event::ClearFailed(why)) = seen.last() else {
            unreachable!()
        };
        assert!(why.contains("reads differently now"), "{why}");
        // (2) a VIN that flaps between the binding and the Vehicle page's read
        ctx.send(Cmd::BenchMake(Some("toyota".into()))).unwrap();
        ctx.send(Cmd::Connect("flapping".into())).unwrap();
        let seen = until(&erx, "the second connection", &|e| {
            matches!(e, Event::Connected(_))
        });
        assert!(
            seen.iter()
                .any(|e| matches!(e, Event::Status(s) if s.starts_with("Bench make not used"))),
            "the window says it is not used"
        );
        let Some(Event::Connected(info)) = seen.last() else {
            unreachable!()
        };
        assert!(!info.make.as_ref().unwrap().chosen);
        let def = icarus_obd::sim::tests().remove(0);
        ctx.send(Cmd::TestStart { def, value: 0.0 }).unwrap();
        let seen = until(&erx, "the test's end", &|e| {
            matches!(e, Event::TestStopped { .. } | Event::TestStarted(_))
        });
        let Some(Event::TestStopped { why, .. }) = seen.last() else {
            panic!("the test started on a make the window said it was not using")
        };
        assert!(why.contains("could be the airbag module"), "{why}");
        ctx.send(Cmd::Quit).unwrap();
        worker.join().unwrap();
    }

    #[test]
    fn a_clear_of_a_module_of_unknown_kind_is_refused_where_the_profile_names_no_airbag_module() {
        const KART: &str = "ZZKICARUSKART0001";
        let home = crate::TestHome::new("worker-ica200");
        let vehicles = home.dir.join("config/icarus/vehicles");
        std::fs::create_dir_all(&vehicles).unwrap();
        std::fs::write(
            vehicles.join("kart.toml"),
            "name = \"Kart\"\nwmi = [\"ZZK\"]\n[[module]]\ntx = 0x7E0\nname = \"engine\"\nkind = \"engine\"\n",
        )
        .unwrap();
        let (ctx, crx) = mpsc::channel();
        let (etx, erx) = mpsc::channel();
        let worker = crate::TestWorker::start(ctx.clone(), move || {
            run_with(
                crx,
                etx,
                icarus_obd::fence::Fence::default,
                || {},
                &|spec: &str| match spec {
                    "kart" => Elm::connect(Box::new(
                        icarus_obd::sim::SimCar::engine_off().with_vin(KART),
                    ))
                    .map_err(|e| e.to_string()),
                    s => Err(format!("no adapter {s} in this test")),
                },
                &icarus_obd::lock::session_allows_changes,
            )
        });
        ctx.send(Cmd::Connect("kart".into())).unwrap();
        let seen = until(&erx, "the connection", &|e| {
            matches!(e, Event::Connected(_))
        });
        let Some(Event::Connected(info)) = seen.last() else {
            unreachable!()
        };
        assert_eq!(info.profile.as_ref().map(|p| p.id.as_str()), Some("kart"));
        let on = info.connection.clone();
        until(&erx, "the connection's requests", &|e| {
            matches!(e, Event::Sent(_))
        });
        for target in [(0x7B0, 0x7B8, Dialect::Kwp), (0x780, 0x788, Dialect::Uds)] {
            ctx.send(Cmd::Clear {
                target: Some(target),
                on: on.clone(),
            })
            .unwrap();
        }
        ctx.send(Cmd::Disconnect).unwrap();
        let after = until(&erx, "the disconnect", &|e| {
            matches!(e, Event::Disconnected)
        });
        let refusals: Vec<&String> = after
            .iter()
            .filter_map(|e| match e {
                Event::ClearFailed(m) => Some(m),
                _ => None,
            })
            .collect();
        assert_eq!(refusals.len(), 2, "{refusals:?}");
        assert!(
            refusals[0].starts_with("not cleared")
                && refusals[0].contains("what 7B0 is, is not known")
                && refusals[0].contains("could be the airbag module"),
            "{}",
            refusals[0]
        );
        assert!(refusals[1].contains("is an airbag"), "{}", refusals[1]);
        for e in &after {
            // only the VIN read again (ICA-222 review: the make is the one the VIN on the link picks now)
            let only_vin = |sent: &[(f64, u32, Vec<u8>)]| sent.iter().all(|s| s.2 == [0x09, 0x02]);
            assert!(
                !matches!(e, Event::Cleared(..) | Event::ReportSaved(_))
                    && !matches!(e, Event::Sent(s) if !only_vin(s)),
                "something went onto the bus for a refused clear"
            );
        }
        // the engine, named with a kind in the profile: cleared
        ctx.send(Cmd::Connect("kart".into())).unwrap();
        let seen = until(&erx, "the connection", &|e| {
            matches!(e, Event::Connected(_))
        });
        let Some(Event::Connected(info)) = seen.last() else {
            unreachable!()
        };
        ctx.send(Cmd::Clear {
            target: Some((0x7E0, 0x7E8, Dialect::Uds)),
            on: info.connection.clone(),
        })
        .unwrap();
        let done = until(&erx, "the clear", &|e| {
            matches!(e, Event::Cleared(..) | Event::ClearFailed(_))
        });
        assert!(
            matches!(done.last(), Some(Event::Cleared(m, _)) if m.starts_with("Cleared module 7E0")),
            "{:?}",
            done.iter()
                .filter_map(|e| match e {
                    Event::ClearFailed(m) => Some(m.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
        );
        drop(ctx);
        worker.join().unwrap();
        drop(home);
    }

    /// A session floor of the test's own that refuses, as `lock::session_allows_changes` does in a read-only run (the floor
    /// for the whole run would be every test's in this process, so it is not turned on here).
    fn read_only_floor() -> Result<(), String> {
        Err("session read-only: this test's own floor".into())
    }

    /// ICA-192 in the window's worker: the session floor on, a donor VIN on the port and no vehicle switched to Read-Only.
    /// A clear (every module and one), a service routine, a setting change and its undo, each confirmed on the connection
    /// open now, and an actuator test are refused with "session read-only" before anything goes out: not the clear's
    /// report reads, not the settings read again after a change. Reads still go, and only reads went onto the bus.
    #[test]
    fn the_session_floor_stops_the_windows_writes_before_anything_is_sent() {
        let home = crate::TestHome::new("worker-ica192");
        let (ctx, crx) = mpsc::channel();
        let (etx, erx) = mpsc::channel();
        let worker = crate::TestWorker::start(ctx.clone(), move || {
            run_with(
                crx,
                etx,
                icarus_obd::fence::Fence::default,
                || {},
                &two_vehicles,
                &read_only_floor,
            )
        });
        ctx.send(Cmd::Connect("other".into())).unwrap();
        let seen = until(&erx, "the connection", &|e| {
            matches!(e, Event::Connected(_))
        });
        let Some(Event::Connected(info)) = seen.last() else {
            unreachable!()
        };
        let on = info.connection.clone();
        assert_eq!(on.vin.as_deref(), Some(OTHER));
        until(&erx, "the connection's requests", &|e| {
            matches!(e, Event::Sent(_))
        });
        let chime = icarus_obd::sim::settings().remove(0);
        let off = chime.values["off"].clone();
        for c in [
            Cmd::Clear {
                target: None,
                on: on.clone(),
            },
            Cmd::Clear {
                target: Some((0x7E0, 0x7E8, Dialect::Uds)),
                on: on.clone(),
            },
            Cmd::Service {
                def: icarus_obd::sim::services().remove(1),
                on: on.clone(),
            },
            Cmd::SettingChange {
                def: chime.clone(),
                value: Some(off),
                on: on.clone(),
            },
            Cmd::SettingChange {
                def: chime,
                value: None,
                on,
            },
            Cmd::TestStart {
                def: icarus_obd::sim::tests().remove(0),
                value: 30.0,
            },
            // reads: they go (this VIN has no settings to read; the on-board test results are asked)
            Cmd::SettingsRead,
            Cmd::SelfTests,
            Cmd::Disconnect,
        ] {
            ctx.send(c).unwrap();
        }
        let after = until(&erx, "the disconnect", &|e| {
            matches!(e, Event::Disconnected)
        });
        let floor = |m: &str| m.contains("session read-only");
        let count = |f: &dyn Fn(&Event) -> bool| after.iter().filter(|e| f(e)).count();
        assert_eq!(
            count(
                &|e| matches!(e, Event::ClearFailed(m) if m.starts_with("not cleared") && floor(m))
            ),
            2,
            "both clears refused"
        );
        assert_eq!(
            count(&|e| matches!(e, Event::ServiceDone(Err(m)) if floor(m))),
            1
        );
        assert_eq!(
            count(&|e| matches!(e, Event::SettingDone(Err(m)) if floor(m))),
            2,
            "the change and the undo refused"
        );
        assert_eq!(
            count(
                &|e| matches!(e, Event::TestStopped { why, .. } if why.starts_with("not started") && floor(why))
            ),
            1
        );
        assert_eq!(
            count(&|e| matches!(
                e,
                Event::Cleared(..)
                    | Event::TestStarted(_)
                    | Event::SettingDone(Ok(_))
                    | Event::ServiceDone(Ok(_))
            )),
            0,
            "nothing was carried out"
        );
        // the settings were read once, for SettingsRead: never again after a refused change
        assert_eq!(count(&|e| matches!(e, Event::Settings(_))), 1);
        assert_eq!(
            count(&|e| matches!(e, Event::SelfTests(r) if !r.is_empty())),
            1,
            "the on-board test results were read"
        );
        let sent: Vec<&Vec<u8>> = after
            .iter()
            .filter_map(|e| match e {
                Event::Sent(v) => Some(v.iter().map(|(_, _, b)| b)),
                _ => None,
            })
            .flatten()
            .collect();
        assert!(!sent.is_empty(), "the reads went out");
        for b in sent {
            assert!(
                !icarus_obd::lock::changes_vehicle(b),
                "{b:02X?} went onto the bus"
            );
        }
        drop(ctx);
        worker.join().unwrap();
        drop(home);
    }

    /// ICA-225: this crate's tests build icarus-obd with its `test-home` feature (the dev-dependency), so its files are
    /// found only in a test's own home. Without it a test of the window wrote the real home's action log.
    #[test]
    fn the_tests_keep_out_of_the_real_home() {
        assert!(
            icarus_obd::test_home_active(),
            "icarus-obd was built for these tests without its test-home feature: they would write the real home"
        );
        let _home = crate::TestHome::new("worker-ica225-guard");
        // HOME outside the temporary folder (as the real one is) is never taken; the run's own test home is
        std::env::set_var("HOME", "/nonexistent-real-home");
        std::env::remove_var("XDG_STATE_HOME");
        let log = icarus_obd::audit::path().unwrap();
        assert!(log.starts_with(std::env::temp_dir()), "{log:?}");
        assert!(!log.starts_with("/nonexistent-real-home"), "{log:?}");
    }

    /// ICA-225: an actuator test the window's worker ends (the window closed) writes its line to the action log in the
    /// test's own home, never the real one.
    #[test]
    fn an_actuator_test_ended_by_the_worker_logs_into_the_test_home() {
        let home = crate::TestHome::new("worker-ica225");
        let log = icarus_obd::audit::path().unwrap();
        assert!(log.starts_with(&home.dir), "{log:?}");
        let (ctx, crx) = mpsc::channel();
        let (etx, erx) = mpsc::channel();
        let worker = crate::TestWorker::start(ctx.clone(), move || {
            run_with(
                crx,
                etx,
                icarus_obd::fence::Fence::default,
                || {},
                &two_vehicles,
                &icarus_obd::lock::session_allows_changes,
            )
        });
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        until(&erx, "the connection", &|e| {
            matches!(e, Event::Connected(_))
        });
        let def = icarus_obd::sim::tests().remove(0);
        assert_eq!(def.name, "Cooling fan: run");
        ctx.send(Cmd::TestStart { def, value: 0.0 }).unwrap();
        let seen = until(&erx, "the test's start", &|e| {
            matches!(e, Event::TestStopped { .. } | Event::TestStarted(_))
        });
        if let Some(Event::TestStopped { why, .. }) = seen.last() {
            panic!("the test did not start: {why}");
        }
        // the window closes: the worker hands control back and ends
        drop(ctx);
        worker.join().unwrap();
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(
            text.lines()
                .any(|l| l.contains("test stop 7E0 \"Cooling fan: run\"")
                    && l.contains("the window closed")),
            "{text}"
        );
        drop(home);
    }

    /// A friend's vehicle, with a VIN of its own (made up): running (`friend`), or parked with the engine off
    /// (`parked`); and the simulated vehicle itself (`sim`), whose files go to the state folder.
    pub(crate) const FRIEND: &str = "1ABCDEFGH12345678";
    /// Another vehicle's VIN, made up (`second`).
    pub(crate) const SECOND: &str = "2ABCDEFGH12345678";

    pub(crate) fn a_friends_vehicle(spec: &str) -> Result<Elm, String> {
        let car = match spec {
            "friend" => icarus_obd::sim::SimCar::new().with_vin(FRIEND),
            "parked" => icarus_obd::sim::SimCar::engine_off().with_vin(FRIEND),
            "second" => icarus_obd::sim::SimCar::new().with_vin(SECOND),
            "sim" => icarus_obd::sim::SimCar::new(),
            s => return Err(format!("no adapter {s} in this test")),
        };
        Elm::connect(Box::new(car)).map_err(|e| e.to_string())
    }

    /// Every file and folder under `root`, with each file's bytes.
    fn tree(root: &std::path::Path) -> Vec<(std::path::PathBuf, Option<Vec<u8>>)> {
        let mut out = Vec::new();
        let mut todo = vec![root.to_path_buf()];
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    out.push((p.clone(), None));
                    todo.push(p);
                } else {
                    out.push((p.clone(), std::fs::read(&p).ok()));
                }
            }
        }
        out.sort();
        out
    }

    /// ICA-172: a whole guest session through the window's worker, on a friend's vehicle and on the simulated one:
    /// connected, every module scanned, a report (shown, not saved), a health check (not kept), each module's own
    /// values, a recording tried (refused), a learning watch (not saved), and a clear, a routine, a setting change and
    /// an actuator test each refused as in a read-only session. Afterwards the home is as it was (my own vehicle's
    /// folder and files untouched, nothing under Vehicles, Documents or the state folder for the guest's) but for the
    /// action log, which has one line a guest connection, with no VIN. The switch does not go off while connected; off
    /// after the disconnect, the same vehicle is kept as any other and its codes are cleared.
    #[test]
    fn a_whole_guest_session_leaves_the_home_as_it_was() {
        let home = crate::TestHome::new("worker-guest");
        assert!(icarus_obd::test_home_active());
        // my own vehicle, there before: its folder and its fuel log
        let mine = icarus_obd::garage::ensure("5TFICARUSOWNER001").unwrap();
        assert!(mine.starts_with(&home.dir));
        icarus_obd::fuel::FuelLog::default().save(&mine).unwrap();
        let before = tree(&home.dir);
        let (ctx, crx) = mpsc::channel();
        let (etx, erx) = mpsc::channel();
        let worker = crate::TestWorker::start(ctx.clone(), move || {
            run_with(
                crx,
                etx,
                icarus_obd::fence::Fence::default,
                || {},
                &a_friends_vehicle,
                &icarus_obd::lock::session_allows_changes,
            )
        });
        let guest_now = |erx: &mpsc::Receiver<Event>| -> bool {
            match until(erx, "the Guest switch's answer", &|e| {
                matches!(e, Event::Guest(_))
            })
            .last()
            {
                Some(Event::Guest(on)) => *on,
                _ => unreachable!(),
            }
        };
        let said_guest = |m: &str| m.starts_with(icarus_obd::guest::SAID);
        ctx.send(Cmd::Guest(true)).unwrap();
        assert!(guest_now(&erx));
        let mut lines = 0;
        for spec in ["friend", "sim"] {
            ctx.send(Cmd::Connect(spec.into())).unwrap();
            let seen = until(&erx, "the guest connection", &|e| {
                matches!(e, Event::Connected(_) | Event::Failed(_))
            });
            let Some(Event::Connected(info)) = seen.last() else {
                panic!("{spec}: not connected");
            };
            lines += 1;
            let on = info.connection.clone();
            assert!(on.vin.is_some(), "{spec}: the VIN is read and shown");
            assert!(
                matches!(&info.history, Err(why) if said_guest(why)),
                "{spec}: no code history"
            );
            // the Guest switch does not go off while connected
            ctx.send(Cmd::Guest(false)).unwrap();
            assert!(guest_now(&erx), "{spec}: a guest's to its end");
            ctx.send(Cmd::Scan {
                profile: None,
                sweep: false,
            })
            .unwrap();
            let seen = until(&erx, "the scan", &|e| {
                matches!(e, Event::ScanDone { .. } | Event::Failed(_))
            });
            assert!(
                matches!(seen.last(), Some(Event::ScanDone { found, .. }) if *found > 0),
                "{spec}: modules found"
            );
            // what the scan reads besides the codes (ICA-175, ICA-176: the misfire summary, the modules' snapshot
            // records, whose set is chosen through module data's state) is read in a guest session too, and is
            // part of what must leave the home as it was
            assert!(
                seen.iter().any(|e| matches!(e, Event::Misfire(_))),
                "{spec}: the misfire summary"
            );
            assert!(
                seen.iter()
                    .any(|e| matches!(e, Event::Module(m) if !m.snapshots.is_empty())),
                "{spec}: a module's snapshot records, or why it gives none"
            );
            ctx.send(Cmd::Report(true)).unwrap();
            let seen = until(&erx, "the report", &|e| {
                matches!(
                    e,
                    Event::ReportShown(_) | Event::ReportSaved(_) | Event::Failed(_)
                )
            });
            let Some(Event::ReportShown(text)) = seen.last() else {
                panic!("{spec}: the report was not shown");
            };
            assert!(text.contains("P0171"), "{spec}: the report's own text");
            ctx.send(Cmd::Health).unwrap();
            let seen = until(&erx, "the health check", &|e| matches!(e, Event::Health(_)));
            let Some(Event::Health(Ok(h))) = seen.last() else {
                panic!("{spec}: no health check");
            };
            assert!(
                matches!(&h.kept, Err(why) if said_guest(why)),
                "{spec}: shown, not kept: {:?}",
                h.kept
            );
            ctx.send(Cmd::ModuleData).unwrap();
            until(&erx, "the module data", &|e| {
                matches!(e, Event::ModuleData(_))
            });
            ctx.send(Cmd::SettingsRead).unwrap();
            until(&erx, "the settings", &|e| matches!(e, Event::Settings(_)));
            ctx.send(Cmd::Record(Some(RecordStart {
                gps: None,
                settings_error: None,
                watch_slow: vec![],
                quiet: true,
                watch: vec![],
            })))
            .unwrap();
            let seen = until(&erx, "the recording's refusal", &|e| {
                matches!(e, Event::Recording(_))
            });
            assert!(
                matches!(seen.last(), Some(Event::Recording(Rec::Failed(why))) if said_guest(why)),
                "{spec}: no recording"
            );
            // a learning watch: watched, and its session not saved
            ctx.send(Cmd::BusStart(None, true)).unwrap();
            ctx.send(Cmd::BusStop).unwrap();
            let seen = until(
                &erx,
                "the watch's end",
                &|e| matches!(e, Event::Bus(v) if !v.running),
            );
            let Some(Event::Bus(last)) = seen.last() else {
                unreachable!()
            };
            assert!(
                matches!(&last.saved, Some(Err(why)) if said_guest(why)),
                "{spec}: the session is not saved: {:?}",
                last.saved
            );
            // every write: refused as in a read-only session, each naming the guest session
            let chime = icarus_obd::sim::settings().remove(0);
            let off = chime.values["off"].clone();
            for c in [
                Cmd::Clear {
                    target: None,
                    on: on.clone(),
                },
                Cmd::Service {
                    def: icarus_obd::sim::services().remove(1),
                    on: on.clone(),
                },
                Cmd::SettingChange {
                    def: chime,
                    value: Some(off),
                    on: on.clone(),
                },
                Cmd::TestStart {
                    def: icarus_obd::sim::tests().remove(0),
                    value: 30.0,
                },
                Cmd::Disconnect,
            ] {
                ctx.send(c).unwrap();
            }
            let after = until(&erx, "the disconnect", &|e| {
                matches!(e, Event::Disconnected)
            });
            let refused = |m: &str| m.contains("session read-only") && m.contains("guest session");
            let count = |f: &dyn Fn(&Event) -> bool| after.iter().filter(|e| f(e)).count();
            assert_eq!(
                count(&|e| matches!(e, Event::ClearFailed(m) if refused(m))),
                1,
                "{spec}: the clear"
            );
            assert_eq!(
                count(&|e| matches!(e, Event::ServiceDone(Err(m)) if refused(m))),
                1,
                "{spec}: the routine"
            );
            assert_eq!(
                count(&|e| matches!(e, Event::SettingDone(Err(m)) if refused(m))),
                1,
                "{spec}: the setting"
            );
            assert_eq!(
                count(&|e| matches!(e, Event::TestStopped { why, .. } if refused(why))),
                1,
                "{spec}: the test"
            );
            assert_eq!(
                count(&|e| matches!(
                    e,
                    Event::Cleared(..)
                        | Event::TestStarted(_)
                        | Event::SettingDone(Ok(_))
                        | Event::ServiceDone(Ok(_))
                        | Event::ReportSaved(_)
                )),
                0,
                "{spec}: nothing was carried out"
            );
        }
        // the home: as it was, but for the action log: one line a guest connection, and one fixed line a refused write
        // (the clear, the routine, the setting and the test of each connection)
        let log = home.dir.join("state/icarus/actions.log");
        let kept = std::fs::read_to_string(&log).expect("the action log");
        let after: Vec<_> = tree(&home.dir)
            .into_iter()
            .filter(|(p, _)| !log.starts_with(p))
            .collect();
        assert_eq!(after, before, "nothing else was written");
        assert!(!home
            .dir
            .join("Documents/Icarus/Vehicles")
            .join(FRIEND)
            .exists());
        assert!(!home.dir.join("state/icarus/sim").exists());
        let session = "guest session: a connection in the window: nothing of the vehicle is kept";
        let count = |what: &str| kept.lines().filter(|l| l.contains(what)).count();
        assert_eq!(count(session), lines, "{kept}");
        assert_eq!(
            kept.lines()
                .filter(|l| l.ends_with(icarus_obd::audit::GUEST_REFUSED))
                .count(),
            4 * lines,
            "{kept}"
        );
        assert_eq!(kept.lines().count(), 5 * lines, "and no other line: {kept}");
        for l in kept.lines() {
            for private in [
                FRIEND,
                &FRIEND[11..],
                icarus_obd::sim::VIN,
                "P0171",
                "7E0",
                "Cooling",
            ] {
                assert!(!l.contains(private), "{l}");
            }
        }
        // the switch off, between connections: the same vehicle is one like any other again
        ctx.send(Cmd::Guest(false)).unwrap();
        assert!(!guest_now(&erx));
        ctx.send(Cmd::Connect("parked".into())).unwrap();
        let seen = until(&erx, "the connection", &|e| {
            matches!(e, Event::Connected(_) | Event::Failed(_))
        });
        let Some(Event::Connected(info)) = seen.last() else {
            panic!("not connected");
        };
        assert!(info.history.is_ok(), "{:?}", info.history.as_ref().err());
        ctx.send(Cmd::Clear {
            target: None,
            on: info.connection.clone(),
        })
        .unwrap();
        let seen = until(&erx, "the clear", &|e| {
            matches!(
                e,
                Event::Cleared(..) | Event::ClearFailed(_) | Event::Failed(_)
            )
        });
        assert!(
            matches!(seen.last(), Some(Event::Cleared(..))),
            "cleared once the switch is off"
        );
        let folder = home.dir.join("Documents/Icarus/Vehicles").join(FRIEND);
        assert!(folder.join("Logs/codes-history.tsv").exists());
        assert_eq!(
            icarus_obd::garage::files(&folder, "Reports").len(),
            1,
            "the report before the clear"
        );
        drop(ctx);
        worker.join().unwrap();
        drop(home);
    }

    /// Review of ICA-182: the cranking test is refused while Record drive is on, with why, and nothing of it is read.
    #[test]
    fn the_cranking_test_waits_for_a_recording_to_stop() {
        let _home = crate::TestHome::new("worker-crank-recording");
        let (ctx, crx) = mpsc::channel();
        let (etx, erx) = mpsc::channel();
        let worker = crate::TestWorker::start(ctx.clone(), move || {
            let open = |_: &str| -> Result<Elm, String> {
                Elm::connect(Box::new(icarus_obd::sim::SimCar::new())).map_err(|e| e.to_string())
            };
            run_with(
                crx,
                etx,
                icarus_obd::fence::Fence::default,
                || {},
                &open,
                &|| Ok(()),
            )
        });
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        until(&erx, "connection", &|e| matches!(e, Event::Connected(_)));
        ctx.send(Cmd::Record(Some(RecordStart {
            gps: None,
            settings_error: None,
            watch_slow: vec![],
            quiet: true,
            watch: vec![],
        })))
        .unwrap();
        until(&erx, "the start", &|e| {
            matches!(e, Event::Recording(Rec::Started { .. }))
        });
        ctx.send(Cmd::Crank(icarus_obd::crank::Setup::new(
            icarus_obd::charging::Battery::Agm,
        )))
        .unwrap();
        let seen = until(&erx, "the refusal", &|e| matches!(e, Event::Crank(_)));
        let Some(Event::Crank(Err(why))) = seen.last() else {
            panic!("not refused");
        };
        assert!(why.contains("a recording is on"), "{why}");
        ctx.send(Cmd::Record(None)).unwrap();
        until(&erx, "the end", &|e| {
            matches!(e, Event::Recording(Rec::Stopped { .. }))
        });
        drop(ctx);
        worker.join().unwrap();
    }

    /// ICA-111 through the window's worker: the battery is measured when a confirmation is about to be asked (the
    /// advice is in the confirmation, before the yes), a read that ends nothing and puts nothing on the bus; with
    /// nothing connected there is no reading.
    #[test]
    fn the_battery_is_measured_for_a_confirmation() {
        let _home = crate::TestHome::new("worker-battery");
        let (ctx, crx) = mpsc::channel();
        let (etx, erx) = mpsc::channel();
        let worker = crate::TestWorker::start(ctx.clone(), move || {
            run_with(
                crx,
                etx,
                icarus_obd::fence::Fence::default,
                || {},
                &two_vehicles,
                &icarus_obd::lock::session_allows_changes,
            )
        });
        let battery = |erx: &mpsc::Receiver<Event>| -> (Option<f64>, Vec<Event>) {
            let seen = until(erx, "the battery", &|e| matches!(e, Event::Battery(_)));
            match seen.last() {
                Some(Event::Battery(v)) => (*v, seen),
                _ => unreachable!(),
            }
        };
        ctx.send(Cmd::Battery).unwrap();
        assert_eq!(battery(&erx).0, None, "nothing connected");
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        until(&erx, "the connection", &|e| {
            matches!(e, Event::Connected(_))
        });
        until(&erx, "the connection's requests", &|e| {
            matches!(e, Event::Sent(_))
        });
        ctx.send(Cmd::Battery).unwrap();
        let (volts, seen) = battery(&erx);
        assert_eq!(volts, Some(12.6), "the simulated adapter's reading");
        assert!(
            !seen.iter().any(|e| matches!(e, Event::Sent(_))),
            "nothing went onto the bus for it"
        );
        // what the confirmation then says: nothing at 12.6 V, the advice at 12.2 V, nothing in place of a refusal
        assert_eq!(icarus_obd::settings::battery_advice_at(12.6), None);
        assert!(icarus_obd::service::battery_advice_at(12.2)
            .is_some_and(|a| a.contains("a charger on the battery is safer")));
        assert_eq!(icarus_obd::settings::battery_advice_at(11.9), None);
        drop(ctx);
        worker.join().unwrap();
    }

    /// ICA-258: the check before a flash takes its six seconds without holding the worker: a battery reading asked for
    /// meanwhile is answered at once, and the report comes after, through the same read-only guard as the command's.
    #[test]
    fn the_flash_check_does_not_hold_the_worker_for_its_wait() {
        let _home = crate::TestHome::new("worker-flash-wait");
        let (ctx, crx) = mpsc::channel();
        let (etx, erx) = mpsc::channel();
        let worker = crate::TestWorker::start(ctx.clone(), move || {
            run_with(
                crx,
                etx,
                icarus_obd::fence::Fence::default,
                || {},
                &|_: &str| -> Result<Elm, String> {
                    Elm::connect(Box::new(icarus_obd::sim::SimCar::new()))
                        .map_err(|e| e.to_string())
                },
                &icarus_obd::lock::session_allows_changes,
            )
        });
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        until(&erx, "the connection", &|e| {
            matches!(e, Event::Connected(_))
        });
        let t0 = Instant::now();
        ctx.send(Cmd::Task(icarus_core::tasks::TaskKind::BeforeAfterFlash))
            .unwrap();
        ctx.send(Cmd::Battery).unwrap();
        let seen = until(&erx, "the battery", &|e| matches!(e, Event::Battery(_)));
        assert!(
            !seen.iter().any(|e| matches!(e, Event::Task(..))),
            "the report is not out yet"
        );
        assert!(
            t0.elapsed() < Duration::from_secs(3),
            "answered while the check was waiting, not after its six seconds"
        );
        let seen = until(&erx, "the report", &|e| matches!(e, Event::Task(..)));
        let Some(Event::Task(_, lines)) = seen.last() else {
            unreachable!()
        };
        let said = lines.join("\n");
        assert!(said.contains("battery level and steadiness"), "{said}");
        assert!(said.contains("permits nothing"), "{said}");
        assert!(
            t0.elapsed() >= Duration::from_secs(6),
            "the six seconds were taken"
        );
        drop(ctx);
        worker.join().unwrap();
    }

    /// ICA-258: connecting again during the check before a flash ends it with a note, not a report from the new link.
    #[test]
    fn a_new_connection_ends_the_flash_check() {
        let _home = crate::TestHome::new("worker-flash-reconnect");
        let (ctx, crx) = mpsc::channel();
        let (etx, erx) = mpsc::channel();
        let worker = crate::TestWorker::start(ctx.clone(), move || {
            run_with(
                crx,
                etx,
                icarus_obd::fence::Fence::default,
                || {},
                &|_: &str| -> Result<Elm, String> {
                    Elm::connect(Box::new(icarus_obd::sim::SimCar::new()))
                        .map_err(|e| e.to_string())
                },
                &icarus_obd::lock::session_allows_changes,
            )
        });
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        until(&erx, "the connection", &|e| {
            matches!(e, Event::Connected(_))
        });
        ctx.send(Cmd::Task(icarus_core::tasks::TaskKind::BeforeAfterFlash))
            .unwrap();
        ctx.send(Cmd::Connect("sim".into())).unwrap();
        let seen = until(&erx, "the note", &|e| matches!(e, Event::Task(..)));
        let Some(Event::Task(_, lines)) = seen.last() else {
            unreachable!()
        };
        assert!(lines.join("\n").contains("connection changed"), "{lines:?}");
        until(&erx, "the new connection", &|e| {
            matches!(e, Event::Connected(_))
        });
        // no report follows from the old check
        std::thread::sleep(Duration::from_millis(300));
        let rest: Vec<Event> = erx.try_iter().collect();
        assert!(!rest.iter().any(|e| matches!(e, Event::Task(..))));
        drop(ctx);
        worker.join().unwrap();
    }

    /// ICA-127: the window connects to a capture played back (`replay:FILE`) as to any adapter, and shows what the
    /// capture holds: the adapter named as a replay, the module's light and codes, the live values it offers, the VIN
    /// masked (so no make and no vehicle), and a live value read in recorded order. Nothing of it is kept as a
    /// vehicle's, and the file is not the adapter to start with next time. The capture is written by hand, made up.
    #[test]
    fn the_window_connects_to_a_replayed_capture_and_keeps_nothing_of_it() {
        let home = crate::TestHome::new("replay");
        let file = home.dir.join("capture.txt");
        std::fs::write(
            &file,
            "# made up for the test\n>ATH1\nOK\n\
             >0902\n7E8 10 14 49 02 01 31 4D 38\n7E8 21 47 44 4D 39 41 58 4B\n7E8 22 50 30 34 32 37 38 38\n\
             >0100\n7E8 06 41 00 08 18 00 00\n\
             >0101\n7E8 06 41 01 82 07 65 00\n\
             >0103\n7E8 04 41 03 02 00\n\
             >010C\n7E8 04 41 0C 1F 40\n>010C\n7E8 04 41 0C 2E E0\n",
        )
        .unwrap();
        let spec = format!("replay:{}", file.display());
        let (mut elm, info) = connect(&open, &spec, &vehicles::builtin(), None).unwrap();
        assert_eq!(info.adapter, icarus_obd::replay::ADAPTER);
        assert_eq!(info.vin.as_deref(), Some("*****************"));
        assert!(info.wired && info.voltage.is_none());
        assert!(info.profile.is_none() && info.vin_info.is_none() && info.vehicle.is_none());
        assert_eq!(info.live, [0x05, 0x0C, 0x0D]);
        assert_eq!(info.monitors.len(), 1);
        assert!(info.monitors[0].1.mil && info.monitors[0].1.codes == 2);
        assert!(info.tests.is_empty() && info.settings.is_empty());
        let rpm: Vec<f64> = (0..3)
            .map(|_| j1979::read(&mut elm, 0x0C).unwrap()[0].value)
            .collect();
        assert_eq!(rpm, [2000.0, 3000.0, 2000.0]);
        // nothing of it in the home: no vehicle folder, no record, and it is not remembered as the adapter
        crate::autoconn::remember(&spec);
        assert_eq!(crate::autoconn::remembered(), None);
        let chosen = crate::autoconn::choose(Some(spec.clone()), None, || (Vec::new(), Vec::new()));
        assert_eq!((chosen.spec, chosen.auto), (spec, false));
        assert!(!home.dir.join("Documents/Icarus/Vehicles").exists());
        assert!(!home.dir.join("state/icarus/sim").exists());
    }

    /// A CAN test's frames (ICA-67): the simulated vehicle on a simulated bus of its own, for each CAN interface opened.
    type CanOpen = std::io::Result<(Box<dyn icarus_obd::canlink::Frames>, Option<u32>)>;

    /// ICA-67's done: the window's worker connects through `can:vcan0`, opened the one way the command line opens it
    /// (`connect::adapter_or_can`, `canlink::CanLink` on the simulated bus): it reads the VIN, the adapter is named by the
    /// interface and its bit rate, no battery voltage is shown (a CAN interface has no ATRV), live values come, and a short
    /// drive is recorded through it. The battery asked for a confirmation is not measured.
    #[test]
    fn the_window_connects_through_a_can_interface_and_records_a_drive() {
        let home = crate::TestHome::new("worker-can");
        let (ctx, crx) = mpsc::channel();
        let (etx, erx) = mpsc::channel();
        let opened = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let o = opened.clone();
        let worker = crate::TestWorker::start(ctx.clone(), move || {
            let bus = move |ifn: &str| -> CanOpen {
                o.lock().unwrap().push(ifn.to_string());
                Ok((
                    Box::new(icarus_obd::canlink::SimBus::new(
                        icarus_obd::sim::SimCar::new(),
                    )),
                    Some(500_000),
                ))
            };
            let devices = Devices {
                can: &bus,
                serial: no_devices().serial,
                lock: &icarus_obd::connect::no_lock,
            };
            let open = |spec: &str| open_on(spec, &devices);
            run_with_links(
                crx,
                etx,
                icarus_obd::fence::Fence::default,
                || {},
                &open,
                &|| Ok(()),
                Devices {
                    can: &bus,
                    serial: no_devices().serial,
                    lock: &icarus_obd::connect::no_lock,
                },
            )
        });
        ctx.send(Cmd::Connect("can:vcan0".into())).unwrap();
        let seen = until(&erx, "the connection", &|e| {
            matches!(e, Event::Connected(_) | Event::Failed(_))
        });
        let Some(Event::Connected(info)) = seen.last() else {
            panic!(
                "not connected: {:?}",
                seen.last().map(std::mem::discriminant)
            )
        };
        assert_eq!(info.vin.as_deref(), Some(icarus_obd::sim::VIN));
        assert_eq!(info.adapter, "SocketCAN vcan0 (500 kbit/s)");
        assert_eq!(info.voltage, None, "a CAN interface reads no battery");
        assert_eq!(
            info.protocol,
            icarus_obd::elm::Protocol::Can11At500.describe()
        );
        assert!(info.live.contains(&0x0C), "{:?}", info.live);
        ctx.send(Cmd::Live(vec![0x0C, 0x0D])).unwrap();
        until(
            &erx,
            "a live value",
            &|e| matches!(e, Event::Reading { pid: 0x0C, value, .. } if *value > 0.0),
        );
        ctx.send(Cmd::Battery).unwrap();
        let seen = until(&erx, "the battery", &|e| matches!(e, Event::Battery(_)));
        assert!(matches!(seen.last(), Some(Event::Battery(None))));
        ctx.send(record_start()).unwrap();
        let path = next_file(&erx);
        assert!(path.starts_with(&home.dir), "{path:?}");
        until(
            &erx,
            "rows",
            &|e| matches!(e, Event::Recording(Rec::Rows(n)) if *n >= 5),
        );
        ctx.send(Cmd::Record(None)).unwrap();
        let seen = until(&erx, "the end", &|e| {
            matches!(e, Event::Recording(Rec::Stopped { .. }))
        });
        let Some(Event::Recording(Rec::Stopped { rows, paths })) = seen.last() else {
            unreachable!()
        };
        assert_eq!(paths, &vec![path.clone()]);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("# adapter: SocketCAN vcan0 (500 kbit/s)"),
            "{text}"
        );
        let s = icarus_obd::drivelog::series(&text).unwrap();
        assert_eq!(s.t.len(), *rows);
        assert!(s.find(&["engine speed [rpm]"]).is_some(), "{:?}", s.names);
        assert_eq!(*opened.lock().unwrap(), ["vcan0"], "opened once, by name");
        drop(ctx);
        worker.join().unwrap();
        drop(home);
    }

    /// ICA-67: the Bus page watches through an SLCAN adapter (`slcan:/dev/ttyACM0`, a recorded session here): opened
    /// listen-only, never `O`, its frames shown, and its channel closed when the watch stops. Connected through a CAN
    /// interface, "the connected adapter" is that interface, opened again for reading beside the connection.
    #[test]
    fn the_bus_page_watches_through_slcan() {
        let _home = crate::TestHome::new("worker-slcan");
        use icarus_obd::slcan::recorded::Session;
        let (session, sent) = Session::new(&[
            "t2C48031AF8001C000000",
            "t3B750100500000",
            "T18DAF1103410D00",
            "t2C48031AF9001C000000",
        ]);
        let (ctx, crx) = mpsc::channel();
        let (etx, erx) = mpsc::channel();
        let opened = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let o = opened.clone();
        let worker = crate::TestWorker::start(ctx.clone(), move || {
            let session = std::cell::RefCell::new(Some(session));
            let serial =
                |path: &str, baud: u32| -> std::io::Result<Box<dyn icarus_obd::port::Port>> {
                    assert_eq!((path, baud), ("/dev/ttyACM0", 115_200));
                    session
                        .borrow_mut()
                        .take()
                        .map(|s| Box::new(s) as Box<dyn icarus_obd::port::Port>)
                        .ok_or_else(|| std::io::Error::other("the session was used"))
                };
            let bus = move |ifn: &str| -> CanOpen {
                o.lock().unwrap().push(ifn.to_string());
                Ok((
                    Box::new(icarus_obd::canlink::SimBus::new(
                        icarus_obd::sim::SimCar::new(),
                    )),
                    None,
                ))
            };
            let devices = Devices {
                can: &bus,
                serial: &serial,
                lock: &icarus_obd::connect::no_lock,
            };
            let open = |spec: &str| open_on(spec, &devices);
            run_with_links(
                crx,
                etx,
                icarus_obd::fence::Fence::default,
                || {},
                &open,
                &|| Ok(()),
                Devices {
                    can: &bus,
                    serial: &serial,
                    lock: &icarus_obd::connect::no_lock,
                },
            )
        });
        // the Bus page's choice as written: an SLCAN adapter, nothing connected
        ctx.send(Cmd::BusStart(Some("slcan:/dev/ttyACM0".into()), false))
            .unwrap();
        until(
            &erx,
            "the frames",
            &|e| matches!(e, Event::Bus(v) if v.running && v.frames >= 4),
        );
        ctx.send(Cmd::BusStop).unwrap();
        let seen = until(
            &erx,
            "the end",
            &|e| matches!(e, Event::Bus(v) if !v.running),
        );
        let Some(Event::Bus(v)) = seen.last() else {
            unreachable!()
        };
        assert_eq!(v.ended.as_deref(), Some("stopped"));
        for id in [0x2C4, 0x3B7, 0x18DA_F110] {
            assert!(v.rows.iter().any(|r| r.0 == id), "{id:X}");
        }
        let sent = sent.lock().unwrap().clone();
        assert!(sent.iter().any(|c| c == "L\r"), "listen-only: {sent:?}");
        assert!(!sent.iter().any(|c| c == "O\r"), "never O: {sent:?}");
        assert_eq!(sent.last().map(String::as_str), Some("C\r"), "closed");
        // connected through a CAN interface: the connected adapter is watched through that interface, read only
        ctx.send(Cmd::Connect("can:vcan0".into())).unwrap();
        until(&erx, "the connection", &|e| {
            matches!(e, Event::Connected(_))
        });
        ctx.send(Cmd::BusStart(None, false)).unwrap();
        until(
            &erx,
            "the watch",
            &|e| matches!(e, Event::Bus(v) if v.running),
        );
        ctx.send(Cmd::BusStop).unwrap();
        let seen = until(
            &erx,
            "the end",
            &|e| matches!(e, Event::Bus(v) if !v.running),
        );
        let Some(Event::Bus(v)) = seen.last() else {
            unreachable!()
        };
        assert_eq!(v.ended.as_deref(), Some("stopped"));
        assert_eq!(*opened.lock().unwrap(), ["vcan0", "vcan0"]);
        // anything else is no bus to watch, said
        ctx.send(Cmd::BusStart(Some("bt:AA:BB:CC:DD:EE:01".into()), false))
            .unwrap();
        let seen = until(
            &erx,
            "the refusal",
            &|e| matches!(e, Event::Bus(v) if !v.running),
        );
        let Some(Event::Bus(v)) = seen.last() else {
            unreachable!()
        };
        assert!(
            v.ended
                .as_deref()
                .is_some_and(|e| e.contains("not a CAN interface or an SLCAN adapter")),
            "{:?}",
            v.ended
        );
        drop(ctx);
        worker.join().unwrap();
    }

    /// ICA-67: a CAN interface reads no battery voltage, so no reading is never taken for the engine off or a charger.
    /// The vehicle on `can:vcan0` falls asleep during a recording (the battery that an ATRV would read at a charger's
    /// 13.6 V): the window parks on the silence alone and says so, asks nothing but the engine speed look, never sends
    /// ATRV, never holds the adapter for a charger or lets it go; once the engine answers, the recording goes on in a
    /// second file.
    #[test]
    fn a_can_interface_parks_on_silence_and_never_for_a_charger() {
        use std::sync::atomic::Ordering::SeqCst;
        let _home = crate::TestHome::new("worker-can-parked");
        let nap = Nap::new();
        nap.can.store(true, SeqCst);
        let (ctx, erx, worker) = nap.worker();
        ctx.send(Cmd::Connect("can:vcan0".into())).unwrap();
        let seen = until(&erx, "the connection", &|e| {
            matches!(e, Event::Connected(_))
        });
        let Some(Event::Connected(info)) = seen.last() else {
            unreachable!()
        };
        assert_eq!(info.voltage, None);
        ctx.send(Cmd::Live(vec![0x0C])).unwrap();
        ctx.send(record_start()).unwrap();
        let first = next_file(&erx);
        until(
            &erx,
            "rows",
            &|e| matches!(e, Event::Recording(Rec::Rows(n)) if *n >= 5),
        );
        nap.set(false, 13.6);
        let slept = nap.mark();
        let said = std::cell::RefCell::new(Vec::<String>::new());
        let (parked, closed) = (std::cell::Cell::new(false), std::cell::Cell::new(false));
        until(&erx, "parked", &|e| {
            match e {
                Event::Parked(true) => parked.set(true),
                Event::Recording(Rec::Said(l)) if l.contains("is closed") => closed.set(true),
                Event::Connected(_) => panic!("connected again with nothing answering"),
                Event::Status(s) => said.borrow_mut().push(s.clone()),
                _ => {}
            }
            parked.get() && closed.get()
        });
        let said = said.into_inner();
        assert!(
            said.iter()
                .any(|s| s.starts_with("Parked:") && s.contains("parks on the silence alone")),
            "{said:?}"
        );
        nap.looks(slept, "010C", 2);
        let after: Vec<String> = erx
            .try_iter()
            .filter_map(|e| match e {
                Event::Status(s) => Some(s),
                _ => None,
            })
            .collect();
        for s in said.iter().chain(&after) {
            assert!(!s.contains("charger"), "taken for a charger: {s}");
            assert!(!s.contains("opening the adapter again"), "let go: {s}");
            assert!(!s.contains("engine runs"), "{s}");
        }
        assert_eq!(nap.quiet_opens.load(SeqCst), 0, "never held for a charger");
        assert!(
            !nap.sent
                .lock()
                .unwrap()
                .iter()
                .any(|(_, l)| l.starts_with("AT")),
            "no adapter command on a CAN interface"
        );
        assert_eq!(nap.opens.lock().unwrap().len(), 1, "never opened again");
        nap.set(true, 14.1);
        until(&erx, "read again", &|e| matches!(e, Event::Parked(false)));
        let second = next_file(&erx);
        ctx.send(Cmd::Record(None)).unwrap();
        let seen = until(&erx, "the end", &|e| {
            matches!(e, Event::Recording(Rec::Stopped { .. }))
        });
        let Some(Event::Recording(Rec::Stopped { paths, .. })) = seen.last() else {
            unreachable!()
        };
        assert_eq!(paths, &vec![first, second]);
        drop(ctx);
        worker.join().unwrap();
    }

    /// ICA-67: what the window says when it parks: an ELM327 adapter's looks read the battery (ATRV); a link that reads
    /// none parks on the silence alone and names no charging level.
    #[test]
    fn parking_without_a_battery_reading_says_so() {
        let agm = icarus_obd::charging::Battery::Agm;
        let elm = parked_words(agm, Some("NO DATA"), true);
        assert!(elm.contains("reads the battery (ATRV"), "{elm}");
        let can = parked_words(agm, None, false);
        assert!(can.contains("parks on the silence alone"), "{can}");
        assert!(
            !can.contains("charging level") && !can.contains("ATRV;"),
            "{can}"
        );
    }
}
