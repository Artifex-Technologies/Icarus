//! ICA-127: a capture played back through the command itself (`--adapter replay:FILE`), a session recorded with
//! `--record FILE` and played back, and a drive recording played through the simulated vehicle (`sim:replay=FILE`).
//! Each test gets a home of its own (HOME and the XDG folders in a temp folder, removed after), so nothing of the real
//! home is read or written. Every capture and recording here is written by hand for the test, with made-up values.

use std::path::Path;
use std::process::{Command, Output};

/// A home of the test's own, removed when dropped.
struct Home(icarus_obd::TestDir);

impl Home {
    fn new(tag: &str) -> Home {
        let dir = icarus_obd::TestDir::new(&format!("replay-{tag}"));
        Home(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    /// A file in this home with `text` in it; its path as a command line takes it.
    fn file(&self, name: &str, text: &str) -> String {
        let p = self.0.join(name);
        std::fs::write(&p, text).unwrap();
        p.to_string_lossy().into_owned()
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

    /// The command's output, which must have ended well.
    fn ok(&self, args: &[&str]) -> String {
        let o = self.icarus(args);
        assert!(
            o.status.success(),
            "icarus {args:?} failed:\n{}\n{}",
            text(&o.stdout),
            text(&o.stderr)
        );
        text(&o.stdout)
    }

    /// Every file under this home, as paths from it.
    fn files(&self) -> Vec<String> {
        fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, root, out);
                } else {
                    out.push(
                        p.strip_prefix(root)
                            .unwrap()
                            .to_string_lossy()
                            .replace('\\', "/"),
                    );
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.0, &self.0, &mut out);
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

/// A VIN for the tests: the textbook example of a check digit, no vehicle's.
const VIN: &str = "1M8GDM9AXKP042788";

/// A capture written by hand (an adapter transcript, the form `--record` writes): one made-up engine computer that
/// names itself ECM-TestEngine, with two confirmed codes behind its check-engine light, 2000 then 3000 rpm, two
/// made-up identifiers (22 1234: 0B B8, and 22 1235: 2A after a "response pending"), one it refuses, its serial number,
/// and another tool's clear with the module's "done". The VIN is in it unmasked, as a capture of another tool has it.
const CAPTURE: &str = "\
# a hand-written capture for a test: every value is made up
>ATZ
ELM327 v1.5
>ATH1
OK
>ATSP6
OK
>0902
7E8 10 14 49 02 01 31 4D 38
7E8 21 47 44 4D 39 41 58 4B
7E8 22 50 30 34 32 37 38 38
>090A
7E8 10 16 49 0A 01 45 43 4D
7E8 21 00 2D 54 65 73 74 45
7E8 22 6E 67 69 6E 65 00 00
7E8 23 00 00
>0100
7E8 06 41 00 08 18 00 00
>010C
7E8 04 41 0C 1F 40
>010C
7E8 04 41 0C 2E E0
>0105
7E8 03 41 05 7B
>010D
7E8 03 41 0D 58
>0101
7E8 06 41 01 82 07 65 00
>0103
7E8 04 41 03 02 00
>04
7E8 01 44
>ATSH 7E0
OK
>ATCRA 7E8
OK
>22 12 34
7E8 05 62 12 34 0B B8
>22 12 35
7E8 03 7F 22 78
7E8 04 62 12 35 2A
>22 F1 8C
7E8 10 0B 62 F1 8C 53 4E 31
7E8 21 32 33 34 35 36
>22 12 36
7E8 03 7F 22 31
";

/// `obd info` over a replay of the hand-written capture gives that capture's values (its module's name, its light and
/// codes, its fuel system) with the VIN masked; the live view reads its engine speed in recorded order, starting
/// over; and `obd data --set`, with a set learned from the same capture, gives its identifiers' bytes. Nothing about
/// the replay is kept as a vehicle's.
#[test]
fn obd_info_and_obd_data_give_a_hand_written_captures_values() {
    let home = Home::new("info");
    let capture = home.file("capture.txt", CAPTURE);
    let adapter = format!("replay:{capture}");
    let info = home.ok(&["obd", "info", "--adapter", &adapter]);
    for line in [
        "Adapter:   ELM327 v1.5 (Icarus replay)",
        "Protocol:  ISO 15765-4 CAN, 11-bit IDs",
        "VIN:       *****************",
        "7E8  engine (ECM/PCM): ECM-TestEngine",
        "check-engine light ON, 2 confirmed code(s)",
        "Fuel system: closed loop",
    ] {
        assert!(info.contains(line), "no {line:?} in:\n{info}");
    }
    assert!(!info.contains(VIN) && !info.contains("Battery:"), "{info}");
    let live = home.icarus(&[
        "obd",
        "live",
        "0C",
        "--count",
        "3",
        "--every",
        "10",
        "--adapter",
        &adapter,
    ]);
    let rows: Vec<String> = text(&live.stdout)
        .lines()
        .skip(1)
        .filter_map(|l| l.split(", ").nth(1).map(str::to_string))
        .collect();
    assert_eq!(rows, ["2000.00", "3000.00", "2000.00"], "{live:?}");
    // a set learned from the capture itself, then read back over the replay
    home.ok(&[
        "import", "btlog", &capture, "--name", "hand", "--make", "toyota",
    ]);
    let o = home.icarus(&[
        "obd",
        "data",
        "--set",
        "hand",
        "--make",
        "toyota",
        "--adapter",
        &adapter,
    ]);
    let data = text(&o.stdout);
    assert!(o.status.success(), "{data}\n{}", text(&o.stderr));
    assert!(data.contains("7E0  engine (ECM)"), "{data}");
    let value = |id: &str| {
        data.lines()
            .find(|l| l.contains(id))
            .unwrap_or_else(|| panic!("no {id} in:\n{data}"))
            .to_string()
    };
    assert!(value("22 1234").contains("0B B8"), "{data}");
    assert!(value("22 1235").contains("2A"), "{data}");
    assert!(text(&o.stderr).contains("a replayed capture's VIN is masked"));
    // without a make the vehicle is not known from its masked VIN: the gates hold, and say what to do
    let o = home.icarus(&["obd", "data", "--set", "hand", "--adapter", &adapter]);
    assert!(!text(&o.stdout).contains("0B B8"));
    assert!(text(&o.stderr).contains("make is not known"), "{o:?}");
    // nothing of the replay is a vehicle's: no garage folder, no record, no history, no VIN anywhere
    let files = home.files();
    assert!(
        !files
            .iter()
            .any(|f| f.contains("Vehicles") || f.contains('*') || f.contains("record.json")),
        "{files:#?}"
    );
    for f in files.iter().filter(|f| *f != "capture.txt") {
        let kept = std::fs::read(home.path().join(f)).unwrap();
        assert!(!text(&kept).contains(VIN), "{f} holds the VIN");
    }
}

/// A recording of `icarus obd report --adapter sim` replays to the same report: every line read from the vehicle is
/// the same; only the lines that come from the VIN's text (masked in the file), the adapter's name and the battery's
/// voltage (which a recording does not hold) differ. The file holds no VIN, and is never replaced unless asked.
#[test]
fn a_recorded_report_of_the_simulated_vehicle_replays_to_the_same_report() {
    let home = Home::new("report");
    let at = |name: &str| home.path().join(name).to_string_lossy().into_owned();
    let (session, first, second) = (at("session.txt"), at("sim.md"), at("replay.md"));
    let o = home.icarus(&[
        "obd",
        "report",
        "--adapter",
        "sim",
        "--record",
        &session,
        "--out",
        &first,
    ]);
    assert!(o.status.success(), "{o:?}");
    assert!(text(&o.stderr).contains("Session recorded:"), "{o:?}");
    let recorded = std::fs::read_to_string(&session).unwrap();
    assert!(recorded.starts_with("# Icarus session recording"));
    assert!(!recorded.contains("5TFICARUSSIM00001") && !recorded.contains("12.6"));
    home.ok(&[
        "obd",
        "report",
        "--adapter",
        &format!("replay:{session}"),
        "--out",
        &second,
    ]);
    let lines = |file: &str| -> Vec<String> {
        std::fs::read_to_string(file)
            .unwrap()
            .lines()
            // the minute the report was made
            .filter(|l| !l.starts_with("20"))
            .map(str::to_string)
            .collect()
    };
    let (sim, replay) = (lines(&first), lines(&second));
    let only = |a: &[String], b: &[String]| -> Vec<String> {
        a.iter().filter(|l| !b.contains(l)).cloned().collect()
    };
    assert_eq!(
        only(&sim, &replay),
        [
            "| VIN | 5TFICARUSSIM00001 |",
            "| Built in | United States |",
            "| Model year | 2025 |",
            "| Make profile | Toyota / Lexus / Scion |",
            "| Adapter | ELM327 v1.5 |",
            "| Battery | 12.6 V |",
        ]
    );
    assert_eq!(
        only(&replay, &sim),
        [
            "| VIN | ***************** |",
            "| Adapter | ELM327 v1.5 (Icarus replay) |",
        ]
    );
    assert!(sim.len() > 40, "a whole report: {} lines", sim.len());
    // the same file again: refused before anything is asked, and left as it was
    let o = home.icarus(&["obd", "info", "--adapter", "sim", "--record", &session]);
    assert!(!o.status.success());
    assert!(text(&o.stderr).contains("--record-replace"), "{o:?}");
    assert!(!text(&o.stderr).contains("connecting"), "{o:?}");
    assert_eq!(std::fs::read_to_string(&session).unwrap(), recorded);
    let o = home.icarus(&[
        "obd",
        "info",
        "--adapter",
        "sim",
        "--record",
        &session,
        "--record-replace",
    ]);
    assert!(o.status.success(), "{o:?}");
    let replaced = std::fs::read_to_string(&session).unwrap();
    assert!(replaced != recorded && replaced.contains(">0902\n7E8 10 14 49 02 01 2A 2A 2A\n"));
    // a recorded replay is the same recording
    let again = at("again.txt");
    home.ok(&[
        "obd",
        "info",
        "--adapter",
        &format!("replay:{session}"),
        "--record",
        &again,
    ]);
    assert_eq!(std::fs::read_to_string(&again).unwrap(), replaced);
}

/// `--record` where it cannot be kept is refused in words: no file named, a guest session, a command that asks no
/// vehicle, and one that speaks to the adapter itself.
#[test]
fn a_recording_that_cannot_be_kept_is_refused_in_words() {
    let home = Home::new("refused");
    let file = home.path().join("session.txt");
    let session = file.to_string_lossy().into_owned();
    for (args, why) in [
        (
            &["obd", "info", "--adapter", "sim", "--record"][..],
            "--record needs the file",
        ),
        (
            &["obd", "info", "--record", "--adapter", "sim"][..],
            "--record needs the file",
        ),
        (
            &["obd", "info", "--adapter", "sim", "--record-replace"][..],
            "goes with --record FILE",
        ),
        (
            &[
                "obd",
                "info",
                "--adapter",
                "sim",
                "--guest",
                "--record",
                &session,
            ][..],
            "guest session",
        ),
        (
            &["vin", VIN, "--record", &session][..],
            "icarus vin asks them nothing",
        ),
        (&["mcp", "--record", &session][..], "icarus mcp asks them"),
        (
            &["bus", "watch", "--can", "can0", "--record", &session][..],
            "icarus bus watch asks them",
        ),
        (
            &["learn", "--adapter", "sim", "--record", &session][..],
            "icarus learn asks them",
        ),
        (
            &["record", "redecode", "x.csv", "--record", &session][..],
            "icarus record redecode asks them",
        ),
        (
            &[
                "obd",
                "bench",
                "--digit",
                "--secs",
                "1",
                "--adapter",
                "sim",
                "--record",
                &session,
            ][..],
            "is not recorded",
        ),
    ] {
        let o = home.icarus(args);
        assert!(!o.status.success(), "{args:?}: {o:?}");
        assert!(text(&o.stderr).contains(why), "{args:?}: {o:?}");
        assert!(!file.exists(), "{args:?} wrote the file");
    }
}

/// Nothing is written to a replay, and the checks before a write hold on it as on any adapter: a clear is refused
/// (here already because a replay has no battery to measure), a read-only session refuses it before the file is even
/// opened, and neither says anything was cleared, though the capture holds another tool's clear and its "done".
#[test]
fn a_clear_on_a_replay_clears_nothing() {
    let home = Home::new("clear");
    let adapter = format!("replay:{}", home.file("capture.txt", CAPTURE));
    let o = home.icarus(&["obd", "clear", "--adapter", &adapter, "--yes"]);
    let said = format!("{}{}", text(&o.stdout), text(&o.stderr));
    assert!(!o.status.success(), "{said}");
    assert!(!said.contains("Cleared"), "{said}");
    assert!(said.contains("cannot measure the battery"), "{said}");
    let o = home.icarus(&[
        "obd",
        "clear",
        "--adapter",
        &adapter,
        "--yes",
        "--read-only",
    ]);
    let said = format!("{}{}", text(&o.stdout), text(&o.stderr));
    assert!(!o.status.success() && said.contains("read-only"), "{said}");
    assert!(
        !said.contains("Cleared") && !said.contains("connecting"),
        "{said}"
    );
}

/// A file that is not a capture, or is not there, is refused with its name and why; nothing is looked for elsewhere.
#[test]
fn a_file_that_is_no_capture_is_refused_by_the_command() {
    let home = Home::new("broken");
    let notes = home.file("notes.txt", "a shopping list\n");
    for (file, why) in [
        (notes.as_str(), "not a capture Icarus replays"),
        (
            "capture.txt",
            if cfg!(windows) {
                "cannot find"
            } else {
                "No such file"
            },
        ),
        ("", "needs the file"),
    ] {
        let o = home.icarus(&["obd", "info", "--adapter", &format!("replay:{file}")]);
        assert!(!o.status.success(), "{file:?}: {o:?}");
        assert!(text(&o.stderr).contains(why), "{file:?}: {o:?}");
    }
}

/// A small drive recording written for the test plays through `sim:replay=FILE`, and the live view runs on it: engine
/// speed, vehicle speed and coolant temperature are the recording's first row (its next row is an hour of the
/// recording later, so no clock decides what this reads), and a value it has no column for is the simulation's own.
#[test]
fn the_live_view_runs_on_a_replayed_drive_recording() {
    let home = Home::new("drive");
    let drive = home.file(
        "drive.csv",
        "# adapter: made up for a test\n# began: 2026-01-01 10:00:00\n\
         time_s,\"Engine speed [rpm]\",\"Vehicle speed [km/h]\",\"Coolant temperature [\u{b0}C]\",\"Made-up value [x]\"\n\
         0.00,1500.00,40.00,80.00,7\n3600.00,2500.00,90.00,85.00,7\n",
    );
    let adapter = format!("sim:replay={drive}");
    let out = home.ok(&[
        "obd",
        "live",
        "0C",
        "0D",
        "05",
        "0B",
        "--count",
        "3",
        "--every",
        "10",
        "--adapter",
        &adapter,
    ]);
    let mut lines = out.lines();
    assert_eq!(
        lines.next().unwrap(),
        "time_s, Engine speed [rpm], Vehicle speed [km/h], Coolant temperature [\u{b0}C], Intake manifold pressure (MAP) [kPa]"
    );
    let rows: Vec<Vec<&str>> = lines.map(|l| l.split(", ").skip(1).collect()).collect();
    assert_eq!(rows.len(), 3, "{out}");
    for r in &rows {
        assert_eq!(r, &["1500.00", "40.00", "80.00", "31.00"], "{out}");
    }
    // the simulated vehicle otherwise: its own VIN, so nothing is kept for a vehicle either
    let info = home.ok(&["obd", "info", "--adapter", &adapter]);
    assert!(info.contains("VIN:       5TFICARUSSIM00001"), "{info}");
    let o = home.icarus(&["obd", "info", "--adapter", "sim:replay=/nowhere/drive.csv"]);
    assert!(!o.status.success() && text(&o.stderr).contains("/nowhere/drive.csv"));
}

/// A recording that could not be written is refused before the adapter is opened, not after the session has run:
/// a folder that is not there, a place inside a git repository's working tree, and a folder I may not write in.
/// Nothing is asked of the vehicle, and nothing is left behind.
#[test]
fn a_recording_with_nowhere_to_go_is_refused_before_the_adapter_opens() {
    let home = Home::new("nowhere");
    let repo = home.path().join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    std::fs::create_dir_all(repo.join("notes")).unwrap();
    let locked = home.path().join("locked");
    std::fs::create_dir_all(&locked).unwrap();
    icarus_core::platform::set_mode(&locked, 0o555).unwrap();
    let at = |p: &Path| p.to_string_lossy().into_owned();
    for (file, why) in [
        (
            at(&home.path().join("no/such/folder/session.txt")),
            "is not there",
        ),
        (
            at(&repo.join("notes/session.txt")),
            "inside a git repository",
        ),
        (at(&locked.join("session.txt")), "cannot be written to"),
    ] {
        // Windows' read-only mark on a folder stops nobody
        if cfg!(windows) && why == "cannot be written to" {
            continue;
        }
        let o = home.icarus(&["obd", "info", "--adapter", "sim", "--record", &file]);
        let said = text(&o.stderr);
        assert!(!o.status.success() && said.contains(why), "{file}: {said}");
        assert!(
            !said.contains("connecting") && text(&o.stdout).is_empty(),
            "{file}: {o:?}"
        );
        assert!(!Path::new(&file).exists());
    }
    icarus_core::platform::set_mode(&locked, 0o755).unwrap();
    assert_eq!(std::fs::read_dir(repo.join("notes")).unwrap().count(), 0);
    assert_eq!(std::fs::read_dir(&locked).unwrap().count(), 0);
}

/// Ctrl+C on a recorded live view ends the view, and the session up to it is written and said (it was lost: the
/// program was killed with the tape in memory). The view is waited for by its first row, and then by its end; no
/// time is measured.
#[cfg(unix)]
#[test]
fn ctrl_c_ends_a_recorded_live_view_and_the_session_is_written() {
    use std::io::{BufRead as _, BufReader, Read as _};
    let home = Home::new("interrupt");
    let file = home.path().join("session.txt");
    let mut child = Command::new(env!("CARGO_BIN_EXE_icarus"))
        .args([
            "obd",
            "live",
            "0C",
            "--every",
            "20",
            "--adapter",
            "sim",
            "--record",
        ])
        .arg(&file)
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .env("XDG_STATE_HOME", home.path().join("state"))
        .env("XDG_DATA_HOME", home.path().join("data"))
        .env_remove("ICARUS_ADAPTER")
        .env_remove("ICARUS_READ_ONLY")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    // the header, then the first row: the view is running
    for _ in 0..2 {
        line.clear();
        assert!(
            out.read_line(&mut line).unwrap() > 0,
            "the view ended early"
        );
    }
    let killed = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(killed.success());
    let mut rest = String::new();
    out.read_to_string(&mut rest).unwrap();
    let mut said = String::new();
    child
        .stderr
        .take()
        .unwrap()
        .read_to_string(&mut said)
        .unwrap();
    let status = child.wait().unwrap();
    assert!(status.success(), "{status:?}: {said}");
    assert!(
        said.contains("stopped (Ctrl+C)") && said.contains("Session recorded:"),
        "{said}"
    );
    let recorded = std::fs::read_to_string(&file).unwrap();
    assert!(recorded.starts_with("# Icarus session recording") && recorded.contains(">010C\n"));
    assert_eq!(
        std::fs::read_dir(home.path()).unwrap().count(),
        1,
        "only the recording"
    );
}

/// A capture with no VIN in it is a replay all the same: the VIN shown is the mask, nothing is kept as a vehicle's,
/// and nothing lands in the simulated vehicle's folder either. Written by hand, made up.
#[test]
fn a_capture_with_no_vin_in_it_is_still_no_vehicle() {
    let home = Home::new("novin");
    let bare = CAPTURE.replace(
        ">0902\n7E8 10 14 49 02 01 31 4D 38\n7E8 21 47 44 4D 39 41 58 4B\n7E8 22 50 30 34 32 37 38 38\n",
        "",
    );
    assert!(!bare.contains("0902") && bare.len() < CAPTURE.len());
    let adapter = format!("replay:{}", home.file("capture.txt", &bare));
    let info = home.ok(&["obd", "info", "--adapter", &adapter]);
    assert!(info.contains("VIN:       *****************"), "{info}");
    assert!(info.contains("ECM-TestEngine"), "{info}");
    let o = home.icarus(&["obd", "codes", "--adapter", &adapter]);
    assert!(o.status.success(), "{o:?}");
    let files = home.files();
    assert!(
        !files
            .iter()
            .any(|f| f.contains("Vehicles") || f.contains("icarus/sim") || f.contains('*')),
        "{files:#?}"
    );
    // a name, tires or the Read-Only switch under the mask are refused by the command
    for args in [
        &["garage", "*****************", "2017 Made-up Truck"][..],
        &["garage", "read-only", "*****************", "on"][..],
    ] {
        let o = home.icarus(args);
        assert!(!o.status.success(), "{args:?}: {o:?}");
    }
    assert!(!home
        .files()
        .iter()
        .any(|f| f.contains("garage.toml") || f.contains("read-only")));
}

/// A made-up recording as the recorder writes one, with these lines at its top: warm, closed-loop rows at 2200 rpm.
fn drive(head: &str, n: usize, timing: f64) -> String {
    let mut s = format!(
        "{head}\ntime_s,\"Engine speed [rpm]\",\"Engine load [%]\",\"Timing advance [\u{b0} before TDC]\",\
         \"Mass air flow [g/s]\",\"Short-term fuel trim, bank 1 [%]\",\"Long-term fuel trim, bank 1 [%]\",\
         \"Coolant temperature [\u{b0}C]\",\"Commanded lambda [\u{3bb}]\"\n"
    );
    for i in 0..n {
        s.push_str(&format!(
            "{:.1},2200,70,{timing:.1},20,1.0,-4.0,90,1.00\n",
            i as f64 * 0.5
        ));
    }
    s
}

/// The fuel scan counts only drives a vehicle made. In the shared logs folder: two real-looking drives on two
/// tanks, and beside them a drive recorded on the simulated vehicle, one on a replayed capture and an older one of
/// the simulated vehicle (known by its calibration IDs), each naming a third tank. With no vehicle in the garage,
/// and with one, the comparison by fuel pools the two real drives and none of the others.
#[test]
fn the_fuel_scan_leaves_out_drives_recorded_on_a_stand_in() {
    let home = Home::new("scan");
    let logs = home.path().join("Documents/Icarus/logs");
    std::fs::create_dir_all(&logs).unwrap();
    let fuel = |blend: &str| {
        format!(
            "# fuel: tank {blend}; filled 2026-11-01, 13 gal; blend {blend} (estimated 87.0 AKI, 10.0 % ethanol)"
        )
    };
    let real = "# adapter: made-up adapter";
    for (name, head, timing) in [
        ("drive-a.csv", format!("{real}\n# began: 2026-11-05 08:00:00\n{}", fuel("91 E0")), 24.0),
        ("drive-b.csv", format!("{real}\n# began: 2026-11-11 08:00:00\n{}", fuel("87 E10")), 21.0),
        (
            "drive-sim.csv",
            format!(
                "# adapter: ELM327 v1.5\n# stand-in: the simulated vehicle (no vehicle: this is not a drive of any \
                 vehicle of mine)\n# began: 2026-11-12 08:00:00\n{}",
                fuel("85 E85")
            ),
            40.0,
        ),
        (
            "drive-replay.csv",
            format!(
                "# adapter: ELM327 v1.5 (Icarus replay)\n# stand-in: a replayed capture (no vehicle: this is not a \
                 drive of any vehicle of mine)\n# began: 2026-11-13 08:00:00\n{}",
                fuel("85 E85")
            ),
            40.0,
        ),
        (
            "drive-old-sim.csv",
            format!(
                "# adapter: ELM327 v1.5\n# calibration: 7E8 ICARUS-SIM-CAL01 (CVN 1CA50F3E); 7E9 ICARUS-SIM-TCM01\n\
                 # began: 2026-11-14 08:00:00\n{}",
                fuel("85 E85")
            ),
            40.0,
        ),
    ] {
        std::fs::write(logs.join(name), drive(&head, 80, timing)).unwrap();
    }
    let check = |out: &str| {
        assert!(out.starts_with("Comparing 2 groups of drives"), "{out}");
        assert!(
            out.contains("91 E0: 80 of 80 rows") && out.contains("(drive-a.csv)"),
            "{out}"
        );
        assert!(
            out.contains("87 E10: 80 of 80 rows") && out.contains("(drive-b.csv)"),
            "{out}"
        );
        assert!(
            !out.contains("E85") && !out.contains("sim") && !out.contains("replay"),
            "{out}"
        );
    };
    // no vehicle in the garage: every recording a vehicle made
    check(&home.ok(&["logs", "compare", "--by-fuel"]));
    // one vehicle: its recordings (the shared folder's, none of them another vehicle's)
    home.ok(&["garage", VIN, "2017 Made-up Truck"]);
    check(&home.ok(&["logs", "compare", "--by-fuel"]));
    // and the odometer a service would be logged at is not a stand-in's: none of these read one, so none is offered
    let out = home.ok(&["garage", "service", "due"]);
    assert!(!out.contains("A reading to confirm"), "{out}");
}
