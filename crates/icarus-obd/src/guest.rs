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
//!
//! What it does not reach: it is this process's session only. Another Icarus running beside it (the `icarus-record`
//! service, an `icarus mcp` started without `--guest`, an `icarus obd ...` in a terminal) keeps what it always keeps;
//! and the gate is the whole session's, so nothing is saved for my own vehicles either while it is on (`writes` says so).
//! The VIN is not sent to NHTSA in one (`sends`).

/// The flag that starts a guest session, on the command line and in the window.
pub const FLAG: &str = "--guest";

/// How every refusal and note of a guest session begins.
pub const SAID: &str = "guest session";

/// A guest session's state: held for the run (`--guest`), and the window's switch. One of these for the whole run; the
/// same type, one a test, in tests.
#[derive(Debug, Default)]
struct State {
    held: std::sync::atomic::AtomicBool,
    switch: std::sync::atomic::AtomicBool,
}

impl State {
    const fn new() -> State {
        State {
            held: std::sync::atomic::AtomicBool::new(false),
            switch: std::sync::atomic::AtomicBool::new(false),
        }
    }
    fn held(&self) -> bool {
        self.held.load(std::sync::atomic::Ordering::SeqCst)
    }
    fn hold(&self) {
        self.held.store(true, std::sync::atomic::Ordering::SeqCst)
    }
    fn set_switch(&self, on: bool) {
        self.switch.store(on, std::sync::atomic::Ordering::SeqCst)
    }
    fn on(&self) -> bool {
        self.held() || self.switch.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// The run's guest session: every thread of the process asks this one.
#[cfg(not(any(test, feature = "test-home")))]
static RUN: State = State::new();

// In tests (this crate's, and the window's and the command's through the `test-home` feature) tests run side by side in
// one process, and one test's guest session must not be another's: each thread starts with a state of its own, and a
// thread a test (or the code under test) starts joins its starter's through `Session::enter`, as every thread of a real
// run shares the one `RUN`.
#[cfg(any(test, feature = "test-home"))]
thread_local! {
    static MINE: std::cell::RefCell<std::sync::Arc<State>> =
        std::cell::RefCell::new(std::sync::Arc::new(State::new()));
}

fn state<T>(f: impl FnOnce(&State) -> T) -> T {
    #[cfg(not(any(test, feature = "test-home")))]
    return f(&RUN);
    #[cfg(any(test, feature = "test-home"))]
    return MINE.with(|s| f(&s.borrow()));
}

/// The guest session a thread belongs to, to take into a thread it starts (`enter`): the window's worker, a listening
/// device's thread. In a real run there is one session for the whole process and this carries nothing; in tests it is
/// what makes a started thread share its starter's session instead of beginning with its own.
#[derive(Clone, Debug)]
pub struct Session {
    #[cfg(any(test, feature = "test-home"))]
    of: std::sync::Arc<State>,
}

/// The guest session of the thread that asks.
pub fn session() -> Session {
    Session {
        #[cfg(any(test, feature = "test-home"))]
        of: MINE.with(|s| s.borrow().clone()),
    }
}

impl Session {
    /// Makes the thread that calls this part of the session (first thing in a thread started by one that is).
    pub fn enter(&self) {
        #[cfg(any(test, feature = "test-home"))]
        MINE.with(|s| *s.borrow_mut() = self.of.clone());
    }
}

/// Starts a guest session for the rest of this run (`--guest`). Nothing turns it off.
pub fn hold() {
    state(State::hold);
}

/// Whether `--guest` holds this run a guest session (the window's switch cannot turn that off).
pub fn held() -> bool {
    state(State::held)
}

/// The window's Guest switch, on or off; whether a guest session is on afterwards (a run started with `--guest` stays
/// one). The window's worker calls it only between connections.
pub fn switch(on: bool) -> bool {
    state(|s| {
        s.set_switch(on);
        s.on()
    })
}

/// Whether this is a guest session now.
pub fn on() -> bool {
    state(State::on)
}

/// Whether a start's line asks for a guest session (`--guest` anywhere on it).
pub fn asked(args: &[String]) -> bool {
    args.iter().any(|a| a == FLAG)
}

/// Why `what` ("a recording", "the code history") is not written, when this is a guest session; Ok otherwise. Every
/// place that writes something of a vehicle into the home asks this (or `on`) first. The gate is the whole session's,
/// not one vehicle's, and the reason says so: nothing is saved for my own vehicles either while it is on.
pub fn writes(what: &str) -> Result<(), String> {
    if on() {
        Err(format!(
            "{SAID}: {what} is not written (while a guest session is on, Icarus saves nothing for any vehicle, mine \
             included)"
        ))
    } else {
        Ok(())
    }
}

/// `writes`, for the writers that answer with an I/O error.
pub fn writes_io(what: &str) -> std::io::Result<()> {
    writes(what).map_err(std::io::Error::other)
}

/// Why `what` ("the VIN, to NHTSA") is not sent to an outside service, when this is a guest session; Ok otherwise: a
/// guest's vehicle is named to nobody.
pub fn sends(what: &str) -> Result<(), String> {
    if on() {
        Err(format!(
            "{SAID}: {what} is not sent (a guest's vehicle is named to no outside service)"
        ))
    } else {
        Ok(())
    }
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
            why.starts_with("guest session: a report is not written")
                && why.contains("nothing for any vehicle, mine included"),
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
        let log_dir = crate::TestDir::new("guest-log");
        let log = log_dir.join("log");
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
        let lib = crate::TestDir::new("guest-lib");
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
        guest(garage::set_cards_in(
            &lib.join("cards.toml"),
            FRIEND,
            &[0x0C],
        ));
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
            sum: None,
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
            stand_in: None,
            modules: None,
            gps: None,
            accel: None,
            settings_error: None,
            dir: lib.join("logs"),
            keep_awake: false,
            vin: Some(FRIEND.into()),
            vehicle: None,
            fuel: None,
            calibration: None,
        };
        guest(crate::drive::Recorder::start(plan).map(|_| ()));
        // the calibration history (ICA-113): refused where it writes, skipped quietly where a connection keeps it, the
        // line for a recording still read from the vehicle (reads only), and nothing said of it at each connect
        let read = crate::calibration::read(&mut car);
        assert!(!read.modules.is_empty());
        guest(crate::calibration::keep_in(&mine, &read, "2026-11-29 14:30:05").map(|_| ()));
        assert_eq!(crate::calibration::keep(Some(FRIEND), &read), Ok(None));
        assert_eq!(
            crate::calibration::keep(Some(crate::sim::VIN), &read),
            Ok(None)
        );
        let connected = crate::calibration::read_and_keep(&mut car, Some(FRIEND));
        assert_eq!(connected.said, None, "skipped, not an error");
        assert!(connected.line.is_some());
        // the gearing entered for a vehicle (ICA-119)
        guest(
            crate::derived::update(&mine, |g| {
                g.transmission = vec![3.5, 2.0, 1.0];
                Ok(())
            })
            .map(|_| ()),
        );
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

    /// A learned entry is refused in a guest session, by the guest session itself and before the entry is even read:
    /// a good entry and one that would be refused for its own sake get the same answer, and no user file is made.
    #[test]
    fn nothing_learned_is_added_in_a_guest_session() {
        let t = crate::sim::tests().remove(0);
        let good = crate::bus::to_toml(&t);
        let said = "guest session: a learned entry is not written";
        switch(true);
        for (make, entry) in [
            ("generic", good.as_str()),
            ("toyota", good.as_str()),
            ("generic", "not an entry at all ["),
            ("../etc", good.as_str()),
        ] {
            let why = crate::vehicles::add_test_to_user_file(make, entry).unwrap_err();
            assert!(why.starts_with(said), "{make}: {why}");
        }
        let why = crate::vehicles::add_setting_to_user_file("generic", &good).unwrap_err();
        assert!(why.starts_with(said), "{why}");
        let srv = crate::sim::services().remove(0);
        let why = crate::vehicles::add_service_to_user_file("generic", &srv).unwrap_err();
        assert!(why.starts_with(said), "{why}");
        let why = crate::vehicles::add_test_to_user_file("guest-test-make", &good).unwrap_err();
        assert!(why.starts_with(said), "{why}");
        assert!(
            !crate::vehicles::user_dir().is_some_and(|d| d.join("guest-test-make.toml").exists())
        );
        // without the guest session the bad ones are refused for their own sake
        switch(false);
        let why = crate::vehicles::add_test_to_user_file("../etc", &good).unwrap_err();
        assert!(why.starts_with("bad profile name"), "{why}");
    }

    /// The state a real run keeps (`RUN` is one of these, shared by every thread of the process): held for good, the
    /// switch on and off, and seen at once from another thread.
    #[test]
    fn the_runs_own_state_is_one_for_every_thread() {
        static OF_A_RUN: State = State::new();
        assert!(!OF_A_RUN.on() && !OF_A_RUN.held());
        std::thread::spawn(|| OF_A_RUN.set_switch(true))
            .join()
            .unwrap();
        assert!(
            OF_A_RUN.on() && !OF_A_RUN.held(),
            "switched on another thread"
        );
        std::thread::scope(|s| {
            s.spawn(|| assert!(OF_A_RUN.on(), "and seen on a third"));
        });
        OF_A_RUN.set_switch(false);
        assert!(!OF_A_RUN.on());
        std::thread::spawn(|| OF_A_RUN.hold()).join().unwrap();
        assert!(OF_A_RUN.held() && OF_A_RUN.on());
        OF_A_RUN.set_switch(false);
        assert!(OF_A_RUN.on(), "held: the switch does not end it");
    }

    /// In tests a thread joins its starter's guest session through `Session::enter`, as the window's worker and a
    /// listening device's thread do: the switch thrown on one is the other's too, and a thread that did not enter keeps
    /// a session of its own.
    #[test]
    fn a_started_thread_joins_its_starters_session() {
        let mine = session();
        let joined = mine.clone();
        std::thread::spawn(move || {
            joined.enter();
            assert!(!on());
            switch(true);
        })
        .join()
        .unwrap();
        assert!(on(), "the worker's switch is this thread's too");
        assert!(writes("a report").is_err());
        std::thread::spawn(|| assert!(!on(), "a thread that did not enter"))
            .join()
            .unwrap();
        let again = mine.clone();
        std::thread::spawn(move || {
            again.enter();
            assert!(on() && sends("the VIN, to NHTSA").is_err());
            switch(false);
        })
        .join()
        .unwrap();
        assert!(!on() && sends("the VIN, to NHTSA").is_ok());
    }

    /// A guest's VIN is not sent to NHTSA: refused before any request is made.
    #[test]
    fn a_guests_vin_is_not_sent_to_nhtsa() {
        switch(true);
        let why = crate::nhtsa::decode_vin(FRIEND).unwrap_err();
        assert!(
            why.starts_with("guest session: the VIN is not sent"),
            "{why}"
        );
    }
}
