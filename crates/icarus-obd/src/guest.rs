//! Guest mode (ICA-172): a friend's vehicle on the port leaves nothing on this computer. Started with `--guest` (any
//! command, or the window), or with the window's Guest switch on before connecting. While it is on:
//!
//! - nothing of the vehicle is written: no vehicle folder, no code history, no health history, no record of what its
//!   modules answered, no module-data state, no recording, no report (one is shown instead; `obd report --out FILE` and
//!   `obd live --csv FILE` still write the file I name by hand), no fuel or maintenance log, no experiment, no name,
//!   details or tires, no learned test, setting, routine or session, no change to the Read-Only list, and the adapter is
//!   not remembered. Each writer asks `writes` (or `on`) itself, so the command and the window are covered alike;
//! - the session is read-only (`lock::session_allows_changes`, and so `lock::writes_allowed` and every link, refuse as
//!   for `--read-only`): a guest's vehicle is never cleared, tested or changed.
//!
//! Guest mode only ever adds a refusal: it lifts no check, no fence and no caution. The one thing kept is a line in the
//! action log that a guest session ran (`audit::guest_session`), with no VIN and no adapter address; nothing else is
//! logged while it is on. Icarus's own settings (the window's level, which devices only listen, the watched values) are
//! not the vehicle's and are saved as always.
//!
//! `--guest` holds for the whole run (`hold`: nothing turns it off). The window's switch (`switch`) can be turned off
//! again, but only between connections (the worker refuses it while one is open), so a connection made as a guest stays
//! one to its end.

/// The flag that starts a guest session, on the command line and in the window.
pub const FLAG: &str = "--guest";

/// How every refusal and note of a guest session begins.
pub const SAID: &str = "guest session";

#[cfg(not(any(test, feature = "test-home")))]
mod state {
    use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
    static HELD: AtomicBool = AtomicBool::new(false);
    static SWITCH: AtomicBool = AtomicBool::new(false);

    pub fn held() -> bool {
        HELD.load(SeqCst)
    }
    pub fn switched() -> bool {
        SWITCH.load(SeqCst)
    }
    pub fn hold() {
        HELD.store(true, SeqCst)
    }
    pub fn switch(on: bool) {
        SWITCH.store(on, SeqCst)
    }
}

/// In tests (this crate's, and the window's and the command's through the `test-home` feature): a guest session of the
/// test's own thread, since tests run side by side in one process and one test's guest must not be another's. (So a
/// thread a test starts is no guest until it says so itself; the run's own state covers every thread.)
#[cfg(any(test, feature = "test-home"))]
mod state {
    use std::cell::Cell;
    thread_local! {
        static HELD: Cell<bool> = const { Cell::new(false) };
        static SWITCH: Cell<bool> = const { Cell::new(false) };
    }

    pub fn held() -> bool {
        HELD.with(|s| s.get())
    }
    pub fn switched() -> bool {
        SWITCH.with(|s| s.get())
    }
    pub fn hold() {
        HELD.with(|s| s.set(true))
    }
    pub fn switch(on: bool) {
        SWITCH.with(|s| s.set(on))
    }
}

/// Starts a guest session for the rest of this run (`--guest`). Nothing turns it off.
pub fn hold() {
    state::hold();
}

/// Whether `--guest` holds this run a guest session (the window's switch cannot turn that off).
pub fn held() -> bool {
    state::held()
}

/// The window's Guest switch, on or off; whether a guest session is on afterwards (a run started with `--guest` stays
/// one). The window's worker calls it only between connections.
pub fn switch(on: bool) -> bool {
    state::switch(on);
    self::on()
}

/// Whether this is a guest session now.
pub fn on() -> bool {
    state::held() || state::switched()
}

/// Whether a start's line asks for a guest session (`--guest` anywhere on it).
pub fn asked(args: &[String]) -> bool {
    args.iter().any(|a| a == FLAG)
}

/// Why `what` ("a recording", "the code history") is not written, when this is a guest session; Ok otherwise. Every
/// place that writes something of a vehicle into the home asks this (or `on`) first.
pub fn writes(what: &str) -> Result<(), String> {
    if on() {
        Err(format!(
            "{SAID}: {what} is not written (a guest's vehicle leaves nothing on this computer)"
        ))
    } else {
        Ok(())
    }
}

/// `writes`, for the writers that answer with an I/O error.
pub fn writes_io(what: &str) -> std::io::Result<()> {
    writes(what).map_err(std::io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::Elm;
    use crate::sim::SimCar;

    /// A made-up VIN for the guest's vehicle (not the simulated vehicle's own, which never gets a folder).
    const FRIEND: &str = "1ABCDEFGH12345678";

    /// Every file and folder under `root`, with each file's bytes: what a guest session must leave as it was.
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

    #[test]
    fn the_switch_goes_on_and_off_and_a_guest_held_for_the_run_stays() {
        assert!(!on() && !held(), "every test starts as no guest");
        assert!(writes("a report").is_ok());
        assert!(switch(true));
        let why = writes("a report").unwrap_err();
        assert!(
            why.starts_with("guest session: a report is not written"),
            "{why}"
        );
        assert_eq!(writes_io("a report").unwrap_err().to_string(), why);
        assert!(!switch(false), "the switch off again");
        hold();
        assert!(held() && on());
        assert!(switch(false), "--guest holds whatever the switch says");
        assert!(asked(&["obd".into(), "--guest".into()]));
        assert!(!asked(&["--guests".into(), "guest".into()]));
    }

    /// A guest session refuses every write path, with 'session read-only' and nothing sent, whatever VIN the vehicle
    /// gives and with no vehicle switched to Read-Only; reads go. The switch off again, the same vehicle takes a clear.
    #[test]
    fn a_guest_session_is_read_only_until_the_switch_is_off() {
        crate::lock::switch_for_test(&[]);
        let mut c = Elm::connect(Box::new(SimCar::engine_off().with_vin(FRIEND))).unwrap();
        switch(true);
        assert!(crate::lock::session_read_only());
        c.take_sent();
        let refused = |c: &mut Elm, r: Result<(), String>| {
            let e = r.unwrap_err();
            assert!(
                e.starts_with("session read-only") && e.contains("guest session"),
                "{e}"
            );
            assert!(c.take_sent().is_empty(), "{e}: nothing went out");
        };
        let r = crate::clear::clear_obd(&mut c).map(|_| ());
        refused(&mut c, r);
        let r = crate::clear::clear_module(
            &mut c,
            0x7E0,
            0x7E8,
            crate::uds::Dialect::Uds,
            &crate::vehicles::builtin(),
            Some("toyota"),
        );
        refused(&mut c, r);
        let t = crate::sim::tests().remove(0);
        let r = crate::actuator::start(&mut c, &t, 30.0).map(|_| ());
        refused(&mut c, r);
        let s = crate::sim::settings().remove(0);
        let v = s.values.values().next().unwrap().clone();
        let log = std::env::temp_dir().join(format!("icarus-guest-log-{}", std::process::id()));
        let r = crate::settings::change(&mut c, &s, &v, &log).map(|_| ());
        refused(&mut c, r);
        assert!(!log.exists());
        let srv = crate::sim::services().remove(0);
        let r = crate::service::run(&mut c, &srv, true).map(|_| ());
        refused(&mut c, r);
        // the link itself, under the write paths
        let e = crate::link::Link::request(&mut c, &[0x04]).unwrap_err();
        assert!(matches!(e, crate::elm::ObdError::ReadOnly(_)), "{e}");
        assert!(c.take_sent().is_empty());
        assert_eq!(
            crate::j1979::vin(&mut c).unwrap().as_deref(),
            Some(FRIEND),
            "reads go"
        );
        // the switch off (between connections, in the window): the clear goes
        switch(false);
        assert!(crate::lock::session_allows_changes().is_ok());
        assert!(crate::clear::clear_obd(&mut c).is_ok());
    }

    /// The same on the other links (SocketCAN and the Mongoose's CanLink, J2534 and so the OpenPort): a change is
    /// refused before any frame, a read goes.
    #[test]
    fn a_guest_session_is_read_only_on_every_link() {
        use crate::canlink::{CanLink, SimBus};
        use crate::elm::ObdError;
        use crate::link::Link;
        use crate::passthru::{PassThruLink, SimPassThru};
        crate::lock::switch_for_test(&[]);
        let friend = || SimCar::engine_off().with_vin(FRIEND);
        let mut can = CanLink::connect(SimBus::new(friend()), "vcan0").unwrap();
        let mut j2534 = PassThruLink::connect(SimPassThru::new(friend())).unwrap();
        switch(true);
        let before = (can.frames().sent.len(), j2534.device().sent.len());
        for change in [
            &[0x04][..],
            &[0x14, 0xFF, 0xFF, 0xFF],
            &[0x2E, 0xA0, 0x01, 0x00],
        ] {
            for e in [
                can.request(change).unwrap_err(),
                can.request_to(0x7E0, 0x7E8, change).unwrap_err(),
                j2534.request(change).unwrap_err(),
                j2534.request_to(0x7E0, 0x7E8, change).unwrap_err(),
            ] {
                assert!(
                    matches!(&e, ObdError::ReadOnly(m) if m.contains("guest session")),
                    "{change:02X?}: {e}"
                );
            }
        }
        assert_eq!(
            (can.frames().sent.len(), j2534.device().sent.len()),
            before,
            "nothing went onto the bus"
        );
        assert_eq!(
            crate::j1979::vin(&mut can).unwrap().as_deref(),
            Some(FRIEND)
        );
        assert_eq!(
            crate::j1979::vin(&mut j2534).unwrap().as_deref(),
            Some(FRIEND)
        );
    }

    /// Guest mode adds a refusal and lifts none: a vehicle switched to Read-Only stays refused with the guest switch off
    /// again, and the session floor (`--read-only`) holds whatever the guest switch says.
    #[test]
    fn guest_mode_never_lifts_another_refusal() {
        crate::lock::switch_for_test(&[FRIEND]);
        let mut c = Elm::connect(Box::new(SimCar::engine_off().with_vin(FRIEND))).unwrap();
        switch(true);
        assert!(crate::clear::clear_obd(&mut c).is_err());
        switch(false);
        let why = crate::clear::clear_obd(&mut c).unwrap_err();
        assert!(why.starts_with("read-only:"), "{why}");
        crate::lock::switch_for_test(&[]);
        crate::lock::hold_session_read_only();
        switch(true);
        switch(false);
        let why = crate::lock::session_allows_changes().unwrap_err();
        assert!(
            why.starts_with("session read-only") && !why.contains("guest"),
            "{why}"
        );
        assert!(crate::clear::clear_obd(&mut c).is_err());
    }

    /// Every writer of this crate, asked in a guest session: each refuses (or skips, where a refusal would only be
    /// noise), and the home and the library are as they were: no vehicle folder, no history, no record, no report, no
    /// recording, no log. A report saved by hand goes where it is told.
    #[test]
    fn no_writer_writes_anything_in_a_guest_session() {
        use crate::{fuel, garage, health, history, maintenance, record, report, settings};
        let home = crate::test_home();
        let lib = std::env::temp_dir().join(format!("icarus-guest-lib-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&lib);
        std::fs::create_dir_all(&lib).unwrap();
        // a vehicle of my own, there before the guest session: its files stay as they are
        let mine = garage::ensure_in(&lib, "5TFICARUSOWNER001", Some("My truck")).unwrap();
        let mut car = Elm::connect(Box::new(SimCar::new().with_vin(FRIEND))).unwrap();
        let d = report::collect(&mut car, &crate::vehicles::builtin(), false).unwrap();
        let offered: Vec<u8> = crate::j1979::supported(&mut car)
            .unwrap()
            .into_iter()
            .flat_map(|s| s.2)
            .filter(|p| crate::j1979::pid(*p).is_some())
            .collect();
        // what other tests of this run keep in the shared test home is not this test's: only the guest's own traces
        // are looked for there
        let traces = |home: &std::path::Path| -> Vec<std::path::PathBuf> {
            tree(home)
                .into_iter()
                .map(|(p, _)| p)
                .filter(|p| p.to_string_lossy().contains(FRIEND))
                .collect()
        };
        assert!(traces(&home).is_empty());
        let before = tree(&lib);
        switch(true);
        let guest = |r: Result<(), String>| {
            let e = r.unwrap_err();
            assert!(e.starts_with(SAID), "{e}");
        };
        let io = |r: std::io::Result<std::path::PathBuf>| r.map(|_| ()).map_err(|e| e.to_string());
        // the vehicle's folder and what goes into it
        guest(io(garage::ensure_in(&lib, FRIEND, None)));
        guest(io(garage::ensure(FRIEND)));
        guest(garage::logs_dir(Some(FRIEND)).map(|_| ()));
        guest(garage::logs_dir(Some(crate::sim::VIN)).map(|_| ()));
        guest(garage::logs_dir(None).map(|_| ()));
        guest(io(garage::import(&mine, &mine.join("vehicle.toml"), false)));
        guest(garage::set(FRIEND, "2019 Subaru Outback"));
        guest(garage::set_details_in(
            &lib.join("details.toml"),
            FRIEND,
            &garage::Details {
                nickname: "a friend's".into(),
                ..Default::default()
            },
        ));
        guest(garage::set_tires_in(&lib.join("tires.toml"), FRIEND, None));
        // the code history, the health history, the record of what its modules answered
        guest(history::append(
            &mine.join("Logs").join(history::FILE),
            "now",
            &[],
        ));
        assert!(
            history::record(Some(FRIEND), &[("stored".into(), vec![])]).is_ok(),
            "skipped, not an error"
        );
        guest(history::path(FRIEND).map(|_| ()));
        assert!(history::load(FRIEND).is_empty());
        guest(health::append_in(
            &mine.join("Logs/health-history.jsonl"),
            &health::Entry::default(),
        ));
        let kept = health::keep(health::Check {
            vin: Some(FRIEND.into()),
            ..Default::default()
        });
        assert!(kept.kept.unwrap_err().starts_with(SAID));
        guest(record::path(FRIEND).map(|_| ()));
        guest(record::path(crate::sim::VIN).map(|_| ()));
        let outcome = record::Outcome {
            tx: 0x7E0,
            ext: None,
            request: vec![0x22, 0xF1, 0x90],
            got: record::Got::Data(20),
        };
        assert!(
            record::merge(FRIEND, std::slice::from_ref(&outcome), "sim", "CAN").is_ok(),
            "skipped"
        );
        guest(record::merge_in(
            &mine.join("record.json"),
            &[outcome],
            "sim",
            "CAN",
            1,
        ));
        assert_eq!(crate::moddata::state_path(Some(FRIEND)).unwrap(), None);
        assert!(
            crate::moddata::State::default()
                .save(&mine.join("Definitions/module-data.toml"))
                .is_ok(),
            "skipped"
        );
        // a report: never saved by itself
        guest(io(report::save(&d, None)));
        // a recording: no file, no folder
        let plan = crate::drive::Plan {
            offered,
            adapter: "sim".into(),
            modules: None,
            gps: None,
            gps_optional: false,
            dir: lib.join("logs"),
            keep_awake: false,
            vin: Some(FRIEND.into()),
            vehicle: None,
            fuel: None,
        };
        guest(crate::drive::Recorder::start(plan).map(|_| ()));
        // logs kept per vehicle, and what is learned
        guest(fuel::FuelLog::default().save(&mine).map(|_| ()));
        guest(fuel::FuelLog::update(&mine, |_| Ok(())).map(|_| ()));
        guest(maintenance::save(&mine, &maintenance::Log::default()));
        guest(maintenance::set_interval(
            &mine,
            maintenance::Kind::Oil,
            Some(5000),
            None,
        ));
        let side = crate::drivelog::experiment::Side::Tag("87 E10".into());
        guest(
            crate::drivelog::experiment::save(
                &mine,
                "x",
                &crate::drivelog::experiment::Experiment {
                    a: side.clone(),
                    b: side,
                    min_seconds: 60.0,
                },
            )
            .map(|_| ()),
        );
        guest(crate::learning::save(&mine.join("Logs"), "a session").map(|_| ()));
        guest(crate::vehicles::write_replacing(&mine.join("x.toml"), "x"));
        guest(settings::log_for(Some(FRIEND)).map(|_| ()));
        guest(crate::asbuilt::save(Some(FRIEND), 0x7E0, &Vec::new()).map(|_| ()));
        guest(
            crate::asbuilt::save_in(&mine.join("Definitions"), 0x7E0, "now", &Vec::new())
                .map(|_| ()),
        );
        // the Read-Only list is not changed either way (the session is read-only already, and it keeps no VIN)
        guest(crate::lock::set_in(
            &lib.join("read-only.toml"),
            FRIEND,
            true,
        ));
        assert_eq!(tree(&lib), before, "nothing was written in the library");
        assert!(
            traces(&home).is_empty(),
            "nor in the home: {:?}",
            traces(&home)
        );
        // by hand: the report where I say, and still no folder for the vehicle
        let by_hand = lib.join("by-hand.md");
        assert_eq!(report::save(&d, Some(by_hand.clone())).unwrap(), by_hand);
        assert!(std::fs::metadata(&by_hand).unwrap().len() > 0);
        assert!(traces(&home).is_empty() && !lib.join(FRIEND).exists());
        // the switch off: the writers write again
        switch(false);
        assert!(garage::ensure_in(&lib, FRIEND, None).is_ok());
        let _ = std::fs::remove_dir_all(&lib);
    }

    /// A learned entry is refused in a guest session before the user's file is looked for.
    #[test]
    fn nothing_learned_is_added_in_a_guest_session() {
        let (t, _, _) = (
            crate::sim::tests().remove(0),
            crate::sim::settings(),
            crate::sim::services(),
        );
        let entry = crate::bus::to_toml(&t);
        switch(true);
        let why = crate::vehicles::add_test_to_user_file("generic", &entry).unwrap_err();
        // (an entry refused for another reason first is refused all the same: nothing is written either way)
        assert!(
            why.starts_with(SAID) || why.starts_with("the new entry"),
            "{why}"
        );
        assert!(!crate::vehicles::user_dir().is_some_and(|d| d.join("generic.toml").exists()));
    }
}
