//! `icarus record`: a drive recorded with no window (ICA-208), by hand (`icarus record --adapter A`, until Ctrl+C or
//! SIGTERM) or by itself (`--auto`, what the `icarus-record` user service runs: it waits for the adapter and the engine,
//! and ends each drive once the engine has been off for a while). The recorder is the window's (`icarus_obd::drive`); the
//! sounds and notifications are `icarus_obd::notify`'s (ICA-209). `icarus record redecode` decodes a recording's module
//! values again from the answers it kept (ICA-44).

use super::{open_link, parse_args, Args};
use icarus_obd::drive::{self, Config, Driver, Modules, Plan};
use icarus_obd::link::Link;
use icarus_obd::moddata::{self, Pacer, State};
use icarus_obd::notify::{self, Notifier};
use icarus_obd::port::Target;
use icarus_obd::recsettings::{self, RecSettings, WatchList, WatchSettings};
use icarus_obd::{actuator, drivelog, j1979, vehicledata, vehicles};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const USAGE: &str = "usage: icarus record [--adapter A] [--auto [--off-after SECS]] [--quiet] [--gps SOURCE|none] [--accel phyphox[:HOST[:PORT]] [--mount x=right,y=forward,z=up]] [--no-modules] [--watch-list NAME] [--watch NAME]...\n       \
icarus record redecode FILE.csv [--set SET] [--year YYYY] [--out NEW.csv]";

pub fn cmd_record(a: &[String]) -> Result<(), String> {
    if a.first().map(String::as_str) == Some("redecode") {
        return redecode(&parse_args(&a[1..], &["set", "year", "out"])?);
    }
    let args = parse_args(
        a,
        &[
            "adapter",
            "off-after",
            "gps",
            "accel",
            "mount",
            "watch",
            "watch-list",
        ],
    )?;
    if !args.pos.is_empty() {
        return Err(USAGE.into());
    }
    // a guest's drive is not recorded (ICA-172): said before the adapter is opened (obd live --csv FILE writes the
    // values where I say)
    icarus_obd::guest::writes("a recording")?;
    let auto = args.opt("auto").is_some();
    // the adapter named, else ICARUS_ADAPTER, else the one the window used last
    let named = args.opt("adapter").map(str::to_string).or_else(|| {
        std::env::var("ICARUS_ADAPTER")
            .ok()
            .filter(|s| !s.trim().is_empty())
    });
    // the remembered adapter is opened by itself, so only while the device there names itself an OBD adapter
    let by_itself = named.is_none();
    let spec = match named.or_else(drive::remembered_adapter) {
        Some(s) => s,
        // by itself (the service), no real adapter to use yet: it waits quietly for one rather than end, which would
        // have the service started again every few seconds
        None if auto => {
            drive::catch_stop_signals();
            match wait_for_adapter(
                drive::remembered_adapter,
                actuator::interrupted,
                || std::thread::sleep(Duration::from_secs(5)),
                |l| eprintln!("icarus record: {l}"),
            ) {
                Some(s) => s,
                None => return Ok(()),
            }
        }
        None => {
            return Err(
                "which adapter? --adapter /dev/serial/by-id/...@115200 | bt:AA:BB:CC:DD:EE:FF | sim:drive ... (or set \
                 ICARUS_ADAPTER; --auto also takes the one the window remembers)"
                    .into(),
            )
        }
    };
    let target = Target::parse(&spec)?;
    let mut cfg = Config {
        auto,
        lock: lock_for(&spec),
        ..Config::default()
    };
    if let Some(s) = args.opt("off-after") {
        let secs: u64 = s
            .parse()
            .ok()
            .filter(|n| *n >= 5)
            .ok_or("--off-after takes seconds, 5 or more")?;
        cfg.off_after = Duration::from_secs(secs);
    }
    let quiet = args.opt("quiet").is_some() || notify::quiet_from_env();
    // ICA-234: the GPS the window's setting records with, unless --gps names one (or none) for this run
    let (saved, unread) = match RecSettings::load() {
        Ok(s) => (s, None),
        Err(e) => {
            eprintln!(
                "icarus record: Note: the recording settings were not read ({e}): no GPS unless --gps names one, and \
                 the built-in watch lists."
            );
            (RecSettings::default(), Some(e))
        }
    };
    let gps = recsettings::gps_for_run(args.opt("gps"), &saved);
    // the recording says the settings did not read, unless --gps named the GPS for this run
    let settings_error = unread.filter(|_| args.opt("gps").is_none());
    let accel = crate::accel::wanted(&args)?;
    // the watch list (--watch-list, else the one marked for every recording), and --watch's names besides
    let (watch, watching) = watch_of(&args, &saved.watch)?;
    let dir = drivelog::folders()
        .into_iter()
        .next()
        .ok_or("no home folder")?;
    drive::catch_stop_signals();
    let mut cli = Cli {
        spec: spec.clone(),
        target,
        gps,
        accel,
        settings_error,
        modules: args.opt("no-modules").is_none(),
        watch,
        profiles: vehicles::load(vehicles::user_dir().as_deref()).0,
        dir,
        pending: Vec::new(),
        how: None,
        by_itself,
        gate: icarus_obd::devices::may_open_by_itself,
    };
    let mut n = Notifier::system(quiet);
    cli.say(&format!(
        "{} on {spec}{}; Ctrl+C or SIGTERM stops, closing the file.",
        if auto {
            "Recording each drive by itself"
        } else {
            "Recording a drive"
        },
        if quiet { " (silent)" } else { "" }
    ));
    cli.say(&watching);
    let r = drive::run(&cfg, &mut cli, &mut n);
    cli.keep_outcomes();
    let files = r?;
    for f in &files {
        if let Ok(s) = drivelog::summarize_file(f) {
            // the summary's first lines: readings, minutes, top speed in mph and km/h
            if let Some(l) = s.lines().nth(2) {
                eprintln!("{}: {l}", f.display());
            }
        }
    }
    Ok(())
}

/// With no adapter named and none remembered that is a real one (`--auto`, the service): says so once, then looks again
/// for the remembered adapter after each `wait` until there is one, or `stop` says to end (None).
fn wait_for_adapter(
    mut adapter: impl FnMut() -> Option<String>,
    stop: impl Fn() -> bool,
    mut wait: impl FnMut(),
    mut say: impl FnMut(&str),
) -> Option<String> {
    say(
        "no adapter to record from yet (none named, and none remembered that is a real adapter): waiting for one \
         (connect to it once in the window, or set ICARUS_ADAPTER)",
    );
    loop {
        if stop() {
            return None;
        }
        wait();
        if let Some(a) = adapter() {
            return Some(a);
        }
    }
}

/// The command line's side of the loop: the real adapter, the vehicle's set, the terminal (or the journal).
struct Cli {
    spec: String,
    target: Target,
    gps: Option<String>,
    /// The accelerometer source and how it is mounted (--accel, --mount).
    accel: Option<(String, Option<icarus_obd::accel::Mount>)>,
    /// Why the recording settings did not read, when the GPS was not named for this run and they did not.
    settings_error: Option<String>,
    modules: bool,
    /// The module values watched (ICA-218): every sweep, and the slower ones.
    watch: WatchList,
    profiles: Vec<vehicles::Profile>,
    dir: PathBuf,
    /// What the modules did with each request, to keep in the vehicle's record (ICA-70): (VIN, outcomes).
    pending: Vec<icarus_obd::record::Outcome>,
    /// The VIN, adapter and protocol they were asked through.
    how: Option<(String, String, String)>,
    /// The adapter is the remembered one, opened by itself (`gate` asked before each open: the device at a remembered
    /// port must name itself an OBD adapter, `devices::may_open_by_itself`), not one named for this run.
    by_itself: bool,
    gate: fn(&str) -> Result<(), String>,
}

impl Cli {
    fn keep_outcomes(&mut self) {
        if let Some((vin, adapter, protocol)) = &self.how {
            if !self.pending.is_empty() {
                if let Err(e) = icarus_obd::record::merge(vin, &self.pending, adapter, protocol) {
                    self.say(&format!("Note: the vehicle's record was not kept: {e}"));
                }
            }
        }
        self.pending.clear();
    }
}

/// The module values to watch (ICA-218), and what they are in words: the watch list `--watch-list NAME` names (one there
/// is, or an error naming the lists), with every `--watch NAME` given besides; `--watch` alone, its names alone (`none`
/// alone: nothing); neither, the list marked for every recording (the window's Settings, else everyday).
fn watch_of(args: &Args, lists: &WatchSettings) -> Result<(WatchList, String), String> {
    // as given: no comment stripping (a name may hold a #)
    let given: Vec<String> = args
        .opts
        .iter()
        .filter(|o| o.0 == "watch")
        .map(|o| o.1.trim().to_string())
        .collect();
    let named = match args.opt("watch-list") {
        Some(n) => Some(lists.find(n).ok_or_else(|| {
            format!(
                "--watch-list: no watch list named \"{n}\" (there are {})",
                lists.names()
            )
        })?),
        None => None,
    };
    let words = |what: String, l: &WatchList| {
        let mut said = format!(
            "Module values watched: {what}: {}",
            if l.values.is_empty() {
                "none every sweep".to_string()
            } else {
                l.values.join(", ")
            }
        );
        if !l.slow.is_empty() {
            said.push_str(&format!(
                "; more slowly (one every {} s or so, in turn among them, so each about every {} s): {}",
                drive::SLOW_EVERY.as_secs(),
                drive::SLOW_EVERY.as_secs() * l.slow.len() as u64,
                l.slow.join(", ")
            ));
        }
        said + "."
    };
    Ok(match (named, given.is_empty()) {
        (Some(l), true) => {
            let said = words(format!("the list \"{}\"", l.name), &l);
            (l, said)
        }
        (Some(mut l), false) => {
            l.values.extend(given);
            let said = words(format!("the list \"{}\" and --watch", l.name), &l);
            (l, said)
        }
        (None, false) => {
            let l = WatchList {
                name: "--watch".into(),
                values: drive::watch_names(given),
                slow: Vec::new(),
            };
            let said = words("--watch".into(), &l);
            (l, said)
        }
        (None, true) => {
            let l = lists.default_list();
            let said = words(
                format!("the list \"{}\" (the one for every recording)", l.name),
                &l,
            );
            (l, said)
        }
    })
}

/// Module data's pacer, stopping on Ctrl+C or SIGTERM only (a recording owns the adapter: it is this one).
fn pacer() -> Pacer {
    fn stop() -> Option<String> {
        actuator::interrupted().then(|| "stopped".to_string())
    }
    let gap = std::env::var("ICARUS_DATA_GAP_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .map(Duration::from_millis)
        .unwrap_or(moddata::MIN_GAP);
    Pacer::new(Instant::now, std::thread::sleep, stop).with_gap(gap)
}

/// The recording lock a run on `spec` holds while it records (ICA-233 review), so the window keeps off the vehicle and
/// another recording waits: none for a simulated vehicle or a capture played back (`port::is_simulated`), which keeps
/// nobody off a real adapter.
fn lock_for(spec: &str) -> Option<PathBuf> {
    (!icarus_obd::port::is_simulated(spec))
        .then(icarus_obd::reclock::path)
        .flatten()
}

impl Driver for Cli {
    fn open(&mut self) -> Result<Box<dyn Link>, String> {
        // a device set to listen only (the window's Settings) is never talked through, whoever opens it (ICA-80)
        icarus_obd::roles::Roles::load().may_talk(&self.spec)?;
        // ICA-233 review: the remembered adapter is a port path that another device can take after a replug (a J2534
        // flasher, a microcontroller board): opened by itself only while the device there names itself an OBD adapter
        if self.by_itself {
            (self.gate)(&self.spec)?;
        }
        let (link, note) = open_link(&self.spec, &self.target, icarus_obd::elm::Search::ObdIi)?;
        if let Some(n) = note {
            self.say(&format!("Note: {n}"));
        }
        Ok(link)
    }

    fn open_quiet(&mut self, protocol: u8) -> Result<Box<dyn Link>, String> {
        // the same rules as `open`: never a device set to listen only, and by itself only one that names itself an
        // adapter
        icarus_obd::roles::Roles::load().may_talk(&self.spec)?;
        if self.by_itself {
            (self.gate)(&self.spec)?;
        }
        let elm = icarus_obd::elm::open_quiet(&self.target, protocol)
            .map_err(|e| format!("{}: {e}", self.spec))?;
        super::recorded(Box::new(elm))
    }

    fn plan(&mut self, link: &mut dyn Link) -> Result<Plan, String> {
        let mut offered: Vec<u8> = j1979::supported(link)
            .map_err(|e| e.to_string())?
            .into_iter()
            .flat_map(|s| s.2)
            .filter(|p| j1979::pid(*p).is_some())
            .collect();
        offered.sort();
        offered.dedup();
        let vin = j1979::vin(link).ok().flatten();
        let modules = if self.modules {
            match vehicledata::choose_for(link, &self.profiles) {
                Ok(c) => {
                    for n in &c.notes {
                        self.say(&format!("Module data: {n}"));
                    }
                    // a module none of whose files is picked (ICA-184) is not recorded: said, with where to choose
                    for n in vehicledata::unrecorded(&c.asks) {
                        self.say(&format!("Module data: {n}"));
                    }
                    self.say(&format!(
                        "Module data from the set {} (the watched values every sweep, the rest in turn, its answers kept).",
                        c.set.set.name
                    ));
                    if !c.set.set.source.attribution.is_empty() {
                        self.say(&c.set.set.source.attribution);
                    }
                    Some(
                        Modules::new(c.set, c.scope, pacer())
                            .checked_on(&c.state)
                            .watching(&self.watch.values)
                            .watching_slow(&self.watch.slow),
                    )
                }
                Err(e) => {
                    self.say(&format!("Module data: {e}. Standard values only."));
                    None
                }
            }
        } else {
            None
        };
        self.how = vin
            .clone()
            .map(|v| (v, link.adapter(), link.protocol().describe().to_string()));
        // ICA-113: the calibrations it runs, read as it connects, kept in the vehicle's folder and named in the recording
        let calibration = icarus_obd::calibration::read_and_keep(link, vin.as_deref());
        if let Some(c) = &calibration.said {
            self.say(c);
        }
        Ok(Plan {
            offered,
            adapter: link.adapter(),
            stand_in: link.stand_in(),
            modules,
            gps: self.gps.clone(),
            accel: self.accel.clone(),
            settings_error: self.settings_error.clone(),
            // a GPS left unplugged, or without a fix, does not hold the drive up: recorded without positions, said
            dir: self.dir.clone(),
            keep_awake: true,
            vehicle: vin.as_deref().and_then(icarus_obd::garage::folder_label),
            // the tank it runs on, from the vehicle's fuel log as each part begins (ICA-211)
            fuel: Some(icarus_obd::fuel::source(vin.clone())),
            calibration: calibration.line,
            vin,
        })
    }

    fn stop(&self) -> Option<String> {
        actuator::interrupted().then(|| "stopped (Ctrl+C, SIGTERM or SIGHUP)".to_string())
    }

    fn say(&mut self, line: &str) {
        eprintln!("icarus record: {line}");
    }

    fn outcomes(
        &mut self,
        _vin: Option<&str>,
        _link: &dyn Link,
        o: Vec<icarus_obd::record::Outcome>,
    ) {
        self.pending.extend(o);
        if self.pending.len() >= 500 {
            self.keep_outcomes();
        }
    }
}

/// `icarus record redecode FILE`: the file's module values decoded again with the set as it is now, into a new file beside
/// it (never over one).
fn redecode(args: &Args) -> Result<(), String> {
    let [file] = args.pos.as_slice() else {
        return Err(USAGE.into());
    };
    let path = Path::new(file);
    let text = std::fs::read_to_string(path).map_err(|e| format!("{file}: {e}"))?;
    let named = drive::module_data_of(&text);
    let set = args
        .opt("set")
        .map(str::to_string)
        .or_else(|| named.as_ref().map(|n| n.0.clone()))
        .ok_or("the recording names no module-data set: --set SET")?;
    let year = match args.opt("year") {
        Some(y) => Some(y.parse::<u16>().map_err(|_| "--year takes a model year")?),
        None => named.and_then(|n| n.1),
    };
    let profiles = vehicles::load(vehicles::user_dir().as_deref()).0;
    let loaded = moddata::load_set(&set, moddata::user_dir().as_deref(), &profiles)?;
    // what I marked as checked on the vehicle the recording is from, when its folder is known (ICA-277)
    let checked = match drivelog::trip::vehicle_dir_of(Some(path), &text) {
        Some(d) => State::load(&d.join("Definitions/module-data.toml"))?,
        None => State::default(),
    };
    let out_text = drive::redecode(&text, &loaded.modules, year, &checked)?;
    let out = match args.opt("out") {
        Some(o) => PathBuf::from(o),
        None => path.with_file_name(format!(
            "{}-redecoded.csv",
            path.file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "drive".into())
        )),
    };
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&out)
        .map_err(|e| format!("{}: {e} (a new file only, never over one)", out.display()))?;
    f.write_all(out_text.as_bytes())
        .map_err(|e| format!("{}: {e}", out.display()))?;
    println!(
        "{}: decoded again with the set {set}{} into {}",
        path.display(),
        year.map(|y| format!(" for {y}")).unwrap_or_default(),
        out.display()
    );
    if !loaded.set.source.attribution.is_empty() {
        println!("{}", loaded.set.source.attribution);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ICA-233's third review: `icarus record` never talks through a listen-only device, also when it is named by a
    /// link to the port set to listen only, or the reverse (a port and a link made up in the temporary folder, the roles
    /// in this test run's own home).
    #[cfg(unix)]
    #[test]
    fn a_listen_only_device_is_not_recorded_through_by_its_link() {
        let d = icarus_obd::TestDir::new("cli-listen");
        let port = d.join("ttyUSB0");
        std::fs::write(&port, "").unwrap();
        let link = d.join("usb-made-up-OBDLink_EX-if00-port0");
        std::os::unix::fs::symlink(&port, &link).unwrap();
        let (by_port, by_id) = (
            format!("{}@115200", port.display()),
            format!("{}@115200", link.display()),
        );
        for (listen, adapter) in [(&by_port, &by_id), (&by_id, &by_port)] {
            let mut roles = icarus_obd::roles::Roles::default();
            roles.set_listen(listen, true);
            roles.save().unwrap();
            let mut cli = Cli {
                spec: adapter.clone(),
                target: Target::parse(adapter).unwrap(),
                gps: None,
                accel: None,
                modules: false,
                settings_error: None,
                watch: WatchList::default(),
                profiles: vehicles::builtin(),
                dir: std::env::temp_dir(),
                pending: vec![],
                how: None,
                by_itself: false,
                gate: icarus_obd::devices::may_open_by_itself,
            };
            let e = cli.open().err().unwrap();
            assert!(e.contains("set to listen only"), "{e}");
        }
        let _ = std::fs::remove_file(icarus_obd::roles::Roles::path().unwrap());
    }

    /// ICA-233 review: the service's remembered adapter is opened only while the device at it names itself an OBD
    /// adapter (`gate`, here one of the test's own refusing what it is asked); an adapter named for the run is opened
    /// whatever it is.
    #[test]
    fn the_remembered_adapter_is_opened_only_when_it_is_an_obd_adapter() {
        fn bare_chip(spec: &str) -> Result<(), String> {
            Err(format!(
                "{spec} is now CP2102 USB to UART Bridge Controller, which does not name itself an OBD adapter"
            ))
        }
        let mut cli = Cli {
            spec: "sim".into(),
            target: Target::parse("sim").unwrap(),
            gps: None,
            accel: None,
            modules: false,
            settings_error: None,
            watch: WatchList::default(),
            profiles: vehicles::builtin(),
            dir: std::env::temp_dir(),
            pending: vec![],
            how: None,
            by_itself: true,
            gate: bare_chip,
        };
        let e = cli.open().err().unwrap();
        assert!(e.contains("does not name itself an OBD adapter"), "{e}");
        cli.by_itself = false;
        assert!(cli.open().is_ok(), "named for the run: opened");
    }

    /// ICA-211: a recording by itself follows the vehicle's fuel log (the simulated vehicle has none, so no line).
    #[test]
    fn a_recording_by_itself_follows_the_fuel_log() {
        let mut cli = Cli {
            spec: "sim".into(),
            target: Target::parse("sim").unwrap(),
            gps: None,
            accel: None,
            modules: false,
            settings_error: None,
            watch: WatchList::default(),
            profiles: vehicles::builtin(),
            dir: std::env::temp_dir(),
            pending: vec![],
            how: None,
            by_itself: false,
            gate: icarus_obd::devices::may_open_by_itself,
        };
        let mut link =
            icarus_obd::elm::Elm::connect(Box::new(icarus_obd::sim::SimCar::new())).unwrap();
        let plan = cli.plan(&mut link).unwrap();
        assert_eq!(plan.vin.as_deref(), Some(icarus_obd::sim::VIN));
        let fuel = plan.fuel.expect("the fuel log followed");
        assert_eq!(fuel(), None, "the simulated vehicle has no folder");
        assert_eq!(icarus_obd::fuel::line_for(Some(icarus_obd::sim::VIN)), None);
    }

    fn line(a: &[&str]) -> Args {
        let a: Vec<String> = a.iter().map(|s| s.to_string()).collect();
        parse_args(&a, &["adapter", "off-after", "gps", "watch", "watch-list"]).unwrap()
    }

    fn watched(a: &[&str], lists: &WatchSettings) -> Result<Vec<String>, String> {
        watch_of(&line(a), lists).map(|w| w.0.values)
    }

    /// ICA-218: `--watch` again for each name, `none` for nothing (given names never take the saved list).
    #[test]
    fn watch_names_come_from_the_line() {
        let lists = WatchSettings::default();
        assert_eq!(
            watched(
                &[
                    "--watch",
                    "Knock feedback",
                    "--adapter",
                    "sim",
                    "--watch",
                    "gear"
                ],
                &lists
            )
            .unwrap(),
            vec!["Knock feedback", "gear"]
        );
        assert!(watched(&["--watch", "none"], &lists).unwrap().is_empty());
        // a # is part of a name on the line, and none among names is kept (watching says it was ignored)
        assert_eq!(
            watched(
                &["--watch", "Cylinder #1 misfire count", "--watch", "none"],
                &lists
            )
            .unwrap(),
            vec!["Cylinder #1 misfire count", "none"]
        );
    }

    /// ICA-233's fourth review: `icarus record` on the simulated vehicle (or a capture) holds no recording lock, so a
    /// drive recorded on `sim:drive` in a terminal never has the window let go of a real adapter or refuse a recording;
    /// a real adapter's run holds it (a local emulator's too: it may be bridged to a real adapter). The run itself:
    /// `icarus record`'s own Cli on `sim:drive`, its file in a temporary folder, ended once it records.
    #[test]
    fn a_simulated_recording_holds_no_lock() {
        for sim in ["sim", "sim:drive", "sim:j1939", "replay:/tmp/made-up.icap"] {
            assert_eq!(lock_for(sim), None, "{sim}");
        }
        for real in [
            "/dev/serial/by-id/usb-made-up-OBDLink_EX-if00-port0@115200",
            "bt:AA:BB:CC:DD:EE:01",
            "tcp:127.0.0.1:35000",
        ] {
            assert_eq!(lock_for(real), icarus_obd::reclock::path(), "{real}");
        }
        struct Until(Cli, bool);
        impl Driver for Until {
            fn open(&mut self) -> Result<Box<dyn Link>, String> {
                self.0.open()
            }
            fn plan(&mut self, link: &mut dyn Link) -> Result<Plan, String> {
                self.0.plan(link)
            }
            fn stop(&self) -> Option<String> {
                self.1.then(|| "recording".into())
            }
            fn say(&mut self, line: &str) {
                self.1 |= line.starts_with("Recording ");
            }
        }
        let dir = icarus_obd::TestDir::new("cli-simlock");
        let spec = "sim:drive".to_string();
        let cfg = Config {
            lock: lock_for(&spec),
            ..Config::default()
        };
        assert!(cfg.lock.is_none());
        let mut run = Until(
            Cli {
                target: Target::parse(&spec).unwrap(),
                spec,
                gps: None,
                accel: None,
                modules: false,
                settings_error: None,
                watch: WatchList::default(),
                profiles: vehicles::builtin(),
                dir: dir.to_path_buf(),
                pending: vec![],
                how: None,
                by_itself: false,
                gate: icarus_obd::devices::may_open_by_itself,
            },
            false,
        );
        // no desktop: nothing shown or played on this computer
        struct Nowhere;
        impl notify::Desktop for Nowhere {
            fn has(&self, _: &str) -> bool {
                false
            }
            fn exists(&self, _: &Path) -> bool {
                false
            }
            fn run(&mut self, _: &str, _: &[String]) {}
        }
        let mut n = Notifier::new(true, Box::new(Nowhere));
        let files = drive::run(&cfg, &mut run, &mut n).unwrap();
        assert_eq!(files.len(), 1, "recorded on the simulated vehicle");
    }

    /// The third review: with no real adapter to use (none named, none remembered, or only a stand-in remembered), the
    /// service says so once and waits for one, rather than end and be started again every 15 s; Ctrl+C or SIGTERM ends
    /// the wait. Counted looks, no clock.
    #[test]
    fn the_service_waits_quietly_for_an_adapter() {
        let looks = std::cell::Cell::new(0);
        let said = std::cell::RefCell::new(Vec::new());
        let found = wait_for_adapter(
            || {
                looks.set(looks.get() + 1);
                (looks.get() == 3).then(|| "bt:AA:BB:CC:DD:EE:01".to_string())
            },
            || false,
            || {},
            |l| said.borrow_mut().push(l.to_string()),
        );
        assert_eq!(found.as_deref(), Some("bt:AA:BB:CC:DD:EE:01"));
        assert_eq!(said.borrow().len(), 1, "said once");
        assert!(said.borrow()[0].starts_with("no adapter to record from yet"));
        assert_eq!(
            wait_for_adapter(|| None, || true, || {}, |_| {}),
            None,
            "stopped"
        );
    }

    /// Watch lists: none named, the one marked for every recording (everyday when none is); `--watch-list` picks one
    /// for the run (any case), `--watch` adds to it, and a list there is not is an error naming the lists; what is
    /// watched is said.
    #[test]
    fn a_watch_list_is_picked_for_a_run() {
        let mut lists = WatchSettings::default();
        let everyday = lists.find(recsettings::EVERYDAY).unwrap();
        let (list, said) = watch_of(&line(&[]), &lists).unwrap();
        assert_eq!(list, everyday);
        assert!(
            said.starts_with(
                "Module values watched: the list \"everyday\" (the one for every recording): knock feedback"
            ),
            "{said}"
        );
        assert!(
            said.ends_with(
                "; more slowly (one every 2 s or so, in turn among them, so each about every 2 s): all cylinders \
                 misfire count."
            ),
            "{said}"
        );
        lists.set_default(recsettings::HILLS).unwrap();
        assert_eq!(
            watch_of(&line(&[]), &lists)
                .unwrap()
                .0
                .slow
                .last()
                .map(String::as_str),
            Some("transmission fluid temperature")
        );
        let snow = watched(&["--watch-list", "SNOW"], &lists).unwrap();
        assert!(snow.contains(&"rr wheel speed".to_string()));
        let more = watched(&["--watch-list", "snow", "--watch", "oil pressure"], &lists).unwrap();
        assert_eq!(more.len(), snow.len() + 1);
        assert_eq!(more.last().map(String::as_str), Some("oil pressure"));
        let e = watched(&["--watch-list", "towing"], &lists).unwrap_err();
        assert!(
            e.contains("no watch list named \"towing\" (there are everyday, hills, snow)"),
            "{e}"
        );
    }
}
