//! ICA-172: guest mode through the command itself, `--guest`, on the simulated vehicle. Each test gets a home of its own
//! (HOME and the XDG folders in a temp folder, removed after), so nothing of the real home is read or written, and what a
//! guest run leaves there can be looked at whole.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A home of the test's own, removed when dropped.
struct Home(PathBuf);

impl Home {
    fn new(tag: &str) -> Home {
        let dir = std::env::temp_dir().join(format!(
            "icarus-guest-{tag}-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Home(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    /// `icarus ARGS` in this home, with no default adapter and no read-only variable.
    fn icarus(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_icarus"))
            .args(args)
            .env("HOME", self.path())
            .env("XDG_CONFIG_HOME", self.path().join("config"))
            .env("XDG_STATE_HOME", self.path().join("state"))
            .env("XDG_DATA_HOME", self.path().join("data"))
            .env_remove("ICARUS_ADAPTER")
            .env_remove("ICARUS_READ_ONLY")
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap()
    }

    /// Every file and folder in this home, as paths from it, sorted.
    fn tree(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut todo = vec![self.0.clone()];
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                out.push(
                    p.strip_prefix(&self.0)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                );
                if p.is_dir() {
                    todo.push(p);
                }
            }
        }
        out.sort();
        out
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// The simulated vehicle's VIN, which no line of the action log may hold.
const SIM_VIN: &str = icarus_obd::sim::VIN;

/// A whole guest session with the command: every reading command works on the simulated vehicle with `--guest` (before
/// the command or after it), `obd info` says so, the report is shown and not saved; a recording, a learning session, a
/// vehicle's name and every write are refused, the writes before the adapter is opened. Afterwards the home holds the
/// action log and nothing else: nothing under Documents (no vehicle folder, no report, no recording), no state folder
/// of the simulated vehicle's, no config. The log has one line for each run that reached for a vehicle and one fixed
/// line for each write refused, with no VIN, no code, no module and no name. The same read without `--guest` then
/// leaves its trail, and the clear goes.
#[test]
fn a_guest_session_with_the_command_leaves_only_the_action_logs_lines() {
    let home = Home::new("session");
    let reads: [&[&str]; 15] = [
        &["obd", "info"],
        &["obd", "codes"],
        &["obd", "pids"],
        &["obd", "live", "0C", "0D", "--count", "2", "--every", "100"],
        &["obd", "scan"],
        &["obd", "module", "7E0"],
        // the discovery reads (ICA-125): what a module has is shown, and nothing of it kept
        &["obd", "module", "7E0", "--discover"],
        &["obd", "asbuilt", "7C0"],
        &["obd", "selftests"],
        &["obd", "health"],
        &["obd", "tests"],
        &["obd", "settings"],
        &["obd", "data"],
        &["obd", "report", "--scan"],
        // the adapter's logging rate (ICA-118): it reads standard values and keeps nothing
        &["obd", "bench", "--secs", "1"],
    ];
    let mut runs = 0;
    for (i, r) in reads.iter().enumerate() {
        // the flag wherever it stands on the line
        let args: Vec<&str> = if i % 2 == 0 {
            r.iter()
                .copied()
                .chain(["--adapter", "sim", "--guest"])
                .collect()
        } else {
            std::iter::once("--guest")
                .chain(r.iter().copied())
                .chain(["--adapter", "sim"])
                .collect()
        };
        let out = home.icarus(&args);
        runs += 1;
        let (said, err) = (text(&out.stdout), text(&out.stderr));
        assert!(out.status.success(), "{args:?}: {said}{err}");
        match r[1] {
            "info" => assert!(said.contains("Writes:    none: a guest session"), "{said}"),
            "report" => {
                assert!(said.contains("P0171"), "the report is shown: {said}");
                assert!(
                    err.contains("Report shown, not saved (guest session)"),
                    "{err}"
                );
            }
            "asbuilt" => assert!(said.contains("not saved (guest session)"), "{said}"),
            "module" if r.contains(&"--discover") => {
                assert!(said.contains("listed: 03 05 25 A7 C2"), "{said}")
            }
            "health" => assert!(said.contains("guest session"), "not kept, said: {said}"),
            _ => {}
        }
    }
    // refused before the adapter is opened: a recording, a learning session, and every write
    let refused: [(&[&str], &str); 8] = [
        (
            &["record", "--adapter", "sim:drive"],
            "guest session: a recording is not written",
        ),
        (
            &["learn", "--adapter", "sim"],
            "guest session: a learning session is not written",
        ),
        (
            &["obd", "clear", "--adapter", "sim:off", "--yes"],
            "session read-only: this is a guest session",
        ),
        (
            &[
                "obd",
                "clear",
                "--module",
                "7E0",
                "--adapter",
                "sim:off",
                "--yes",
            ],
            "session read-only: this is a guest session",
        ),
        (
            &[
                "obd",
                "test",
                "Cooling fan",
                "--adapter",
                "sim:off",
                "--yes",
            ],
            "session read-only: this is a guest session",
        ),
        (
            &[
                "obd",
                "setting",
                "Cluster: seat belt chime",
                "off",
                "--adapter",
                "sim:off",
                "--yes",
            ],
            "session read-only: this is a guest session",
        ),
        (
            &[
                "obd",
                "setting-undo",
                "Cluster: seat belt chime",
                "--adapter",
                "sim:off",
                "--yes",
            ],
            "session read-only: this is a guest session",
        ),
        (
            &[
                "obd",
                "service",
                "Oil life reset (simulated)",
                "--adapter",
                "sim:off",
                "--yes",
            ],
            "session read-only: this is a guest session",
        ),
    ];
    for (r, why) in refused {
        let args: Vec<&str> = r.iter().copied().chain(["--guest"]).collect();
        let out = home.icarus(&args);
        runs += 1;
        let err = text(&out.stderr);
        assert!(!out.status.success(), "{args:?} went: {err}");
        assert!(err.contains(why), "{args:?}: {err}");
        assert!(
            !err.contains("connecting to"),
            "{args:?} opened the adapter: {err}"
        );
    }
    // a vehicle's name and its Read-Only switch: not written either (and no line: they reach for no vehicle)
    for r in [
        &["garage", SIM_VIN, "2017 Toyota Tacoma", "--guest"][..],
        &["garage", "read-only", SIM_VIN, "on", "--guest"],
        // the gearing entered for a vehicle (ICA-119): not saved, not forgotten, no folder made for it (a made-up VIN,
        // the textbook example from the check-digit rules)
        &[
            "garage",
            "gears",
            "1M8GDM9AXKP042788",
            "3.5",
            "2.0",
            "1.0",
            "--axle",
            "4.0",
            "--guest",
        ],
        &["garage", "gears", "1M8GDM9AXKP042788", "off", "--guest"],
    ] {
        let out = home.icarus(r);
        assert!(!out.status.success(), "{r:?}");
        assert!(
            text(&out.stderr).contains("guest session: "),
            "{r:?}: {}",
            text(&out.stderr)
        );
    }
    // the home: the action log, and nothing else
    assert_eq!(
        home.tree(),
        ["state", "state/icarus", "state/icarus/actions.log"],
        "nothing else was written"
    );
    // one line for each run that reached for a vehicle, and one fixed line for each of the six writes refused
    let log = std::fs::read_to_string(home.path().join("state/icarus/actions.log")).unwrap();
    let session = |l: &str| {
        l.contains("guest session: icarus ") && l.contains(": nothing of the vehicle is kept")
    };
    let refused = |l: &str| l.ends_with("write refused: guest session");
    assert_eq!(log.lines().filter(|l| session(l)).count(), runs, "{log}");
    assert_eq!(log.lines().filter(|l| refused(l)).count(), 6, "{log}");
    assert_eq!(log.lines().count(), runs + 6, "and no other line: {log}");
    for l in log.lines() {
        for private in [
            SIM_VIN,
            &SIM_VIN[11..],
            "P0171",
            "sim",
            "7E0",
            "Cooling",
            "chime",
        ] {
            assert!(!l.contains(private), "{l}");
        }
    }
    assert!(
        log.contains("guest session: icarus obd codes: nothing of the vehicle is kept"),
        "{log}"
    );
    assert!(
        log.contains("guest session: icarus record: nothing of the vehicle is kept"),
        "{log}"
    );
    // a report saved by hand goes where it is told, and only there
    let by_hand = home.path().join("by-hand.md");
    let out = home.icarus(&[
        "obd",
        "report",
        "--adapter",
        "sim",
        "--guest",
        "--out",
        &by_hand.display().to_string(),
    ]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(std::fs::read_to_string(&by_hand).unwrap().contains("P0171"));
    assert_eq!(
        home.tree(),
        [
            "by-hand.md",
            "state",
            "state/icarus",
            "state/icarus/actions.log"
        ]
    );
    // without --guest: the same read keeps the simulated vehicle's history in the state folder, and the clear goes
    let out = home.icarus(&["obd", "codes", "--adapter", "sim"]);
    assert!(out.status.success());
    assert!(
        home.path()
            .join("state/icarus/sim/codes-history.tsv")
            .exists(),
        "{:?}",
        home.tree()
    );
    let out = home.icarus(&["obd", "clear", "--adapter", "sim:off", "--yes"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(
        text(&out.stdout).contains("Cleared"),
        "{}",
        text(&out.stdout)
    );
}
