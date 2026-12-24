//! ICA-129: `icarus obd checklist` and `icarus obd dbc` through the command itself. A home of the test's own (HOME and the
//! XDG folders in a temp folder), a DBC file and a license written for the test, a simulated drive with known fields.
//! Nothing is sent to a vehicle: neither command opens an adapter.

use std::path::Path;
use std::process::{Command, Output};

fn icarus(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_icarus"))
        .args(args)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env_remove("ICARUS_ADAPTER")
        .output()
        .unwrap()
}

fn out(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// The checklist screen is locked while the speed is above 0 or not given; a passenger may mark a drive step, never a shift;
/// afterward marks need no speed.
#[test]
fn the_checklist_is_locked_while_the_vehicle_moves() {
    let home = icarus_obd::TestDir::new("labels-checklist");
    let run = |args: &[&str]| icarus(home.path(), &[&["obd", "checklist"], args].concat());
    // the list alone
    let listed = run(&[]);
    assert!(listed.status.success() && out(&listed).contains("chocked"));
    // parked: the driver marks a shift
    let o = run(&["--step", "1", "--speed", "0", "--at", "4"]);
    assert!(o.status.success(), "{}", out(&o));
    assert!(out(&o).contains("# mark: 4.000 park"), "{}", out(&o));
    // moving, or no speed read: the driver is locked out
    for speed in [&["--speed", "5"][..], &[][..]] {
        let o = run(&[&["--step", "1"], speed].concat());
        assert!(
            !o.status.success() && out(&o).contains("locked"),
            "{}",
            out(&o)
        );
    }
    // moving: a passenger marks a drive step, but not a shift
    let drive = icarus_obd::labels::STEPS
        .iter()
        .position(|s| !s.parked_only)
        .unwrap()
        + 1;
    let n = drive.to_string();
    let o = run(&["--step", &n, "--speed", "30", "--who", "passenger"]);
    assert!(o.status.success(), "{}", out(&o));
    let o = run(&["--step", "1", "--speed", "30", "--who", "passenger"]);
    assert!(!o.status.success(), "{}", out(&o));
    // a time that is not a plain number of seconds, or a speed that is not a number, is refused
    for bad in [
        &["--at", "inf"][..],
        &["--at", "-3"][..],
        &["--at", "NaN"][..],
        &["--speed", "fast"][..],
    ] {
        let o = run(&[&["--step", "1", "--speed", "0"], bad].concat());
        assert!(!o.status.success(), "{bad:?}: {}", out(&o));
    }
    // afterward, from the timeline: no speed needed
    let o = run(&["--step", "1", "--who", "afterward", "--at", "12.5"]);
    assert!(o.status.success(), "{}", out(&o));
}

const DBC: &str = "VERSION \"\"\n\nBO_ 416 ENGINE_DATA: 8 XXX\n SG_ RPM : 7|16@0+ (0.25,0) [0|8000] \"rpm\" XXX\n\n";

/// A DBC, a run's standard values and a bus capture of the same drive: the signal the DBC names engine speed is proposed with
/// the file named as its source, stored unverified in the state folder, and no profile is touched.
#[test]
fn a_dbc_proposal_names_its_file_and_is_kept_unverified_outside_the_repository() {
    let home = icarus_obd::TestDir::new("labels-dbc");
    let work = icarus_obd::TestDir::new("labels-dbc-files");
    let dbc = work.path().join("opendbc_toyota.dbc");
    std::fs::write(&dbc, DBC).unwrap();
    std::fs::write(
        work.path().join("LICENSE"),
        "MIT License\n\nCopyright (c) opendbc\n\nPermission is hereby granted, free of charge, to any person",
    )
    .unwrap();
    let rpm = |i: usize| 800.0 + 1200.0 * ((i as f64 * 0.2) / 7.0).sin().powi(2);
    let session = icarus_obd::naming::Session {
        standard: vec![icarus_obd::naming::Standard {
            pid: 0x0C,
            name: "engine speed".into(),
            unit: "rpm".into(),
            reads: (0..600).map(|i| (i as f64 * 0.2, rpm(i).round())).collect(),
        }],
        ..Default::default()
    };
    let reads = work.path().join("run.txt");
    std::fs::write(&reads, icarus_obd::naming::reads_text(&session, "test")).unwrap();
    let mut candump = String::new();
    for i in 0..600 {
        let raw = ((rpm(i).round() * 4.0) as u16).to_be_bytes();
        candump += &format!(
            "({:.6}) can0 1A0#{:02X}{:02X}000000000000\n",
            i as f64 * 0.2,
            raw[0],
            raw[1]
        );
    }
    let frames = work.path().join("drive.log");
    std::fs::write(&frames, candump).unwrap();
    let o = icarus(
        home.path(),
        &[
            "obd",
            "dbc",
            dbc.to_str().unwrap(),
            "--reads",
            reads.to_str().unwrap(),
            "--frames",
            frames.to_str().unwrap(),
            "--store",
            "drive",
        ],
    );
    let said = out(&o);
    assert!(o.status.success(), "{said}");
    assert!(
        said.contains("signal RPM")
            && said.contains("opendbc_toyota.dbc")
            && said.contains("unverified"),
        "{said}"
    );
    assert!(!said.contains(&work.path().display().to_string()), "{said}");
    let kept = home.path().join("state/icarus/proposals/drive.toml");
    let text = std::fs::read_to_string(&kept).unwrap();
    assert!(
        text.contains("opendbc_toyota.dbc") && text.contains("status = \"unverified\""),
        "{text}"
    );
    // no vehicle profile or garage folder was written
    assert!(!home.path().join("config").exists());
    assert!(!home.path().join("Documents").exists());
    let wrote: Vec<_> = std::fs::read_dir(home.path().join("state/icarus"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(wrote, ["proposals"], "{wrote:?}");
    // without --reads, frames have nothing to compare with
    let o = icarus(
        home.path(),
        &[
            "obd",
            "dbc",
            dbc.to_str().unwrap(),
            "--frames",
            frames.to_str().unwrap(),
        ],
    );
    assert!(!o.status.success());
}

/// ICA-129, the whole way through the command: a capture gives a set of unnamed values, a drive's reads give proposals for
/// them, and one I confirm by typing its name is a value of the set that decodes, still not checked.
#[test]
fn a_proposal_is_listed_and_confirmed_into_the_set_its_reads_came_from() {
    let home = icarus_obd::TestDir::new("labels-confirm");
    let work = icarus_obd::TestDir::new("labels-confirm-files");
    let run = |args: &[&str]| icarus(home.path(), args);
    let done = |args: &[&str]| {
        let o = run(args);
        assert!(o.status.success(), "{args:?}: {}", out(&o));
        out(&o)
    };
    // another tool asked the engine for 22 1234 once: 800 rpm as x/4, a counter, 90 °C as x-40
    let log = work.path().join("truck.log");
    std::fs::write(
        &log,
        "   0.100       7E0  03 22 12 34 00 00 00 00\n   0.110       7E8  07 62 12 34 0C 80 03 82\n",
    )
    .unwrap();
    done(&[
        "import",
        "buslog",
        log.to_str().unwrap(),
        "--name",
        "truck",
        "--make",
        "toyota",
    ]);
    let t = |i: usize| i as f64 * 0.2;
    let rpm = |i: usize| (800.0 + 1200.0 * (t(i) / 7.0).sin().powi(2)).round();
    let coolant = |i: usize| (55.0 + 35.0 * i as f64 / 600.0).round();
    let standard =
        |pid, name: &str, unit: &str, f: &dyn Fn(usize) -> f64| icarus_obd::naming::Standard {
            pid,
            name: name.into(),
            unit: unit.into(),
            reads: (0..600).map(|i| (t(i), f(i))).collect(),
        };
    let session = icarus_obd::naming::Session {
        standard: vec![
            standard(0x0C, "Engine speed", "rpm", &rpm),
            standard(0x05, "Coolant temperature", "°C", &coolant),
        ],
        unknown: vec![icarus_obd::naming::Unknown {
            module: "7E0".into(),
            request: "22 1234".into(),
            named: vec![],
            reads: (0..600)
                .map(|i| {
                    let r = ((rpm(i) * 4.0) as u16).to_be_bytes();
                    (
                        t(i),
                        vec![r[0], r[1], (i % 16) as u8, (coolant(i) + 40.0) as u8],
                    )
                })
                .collect(),
        }],
        ..Default::default()
    };
    let reads = work.path().join("run.txt");
    std::fs::write(&reads, icarus_obd::naming::reads_text(&session, "truck")).unwrap();
    assert!(done(&["data", "proposals"]).contains("no proposals kept yet"));
    let propose = || done(&["obd", "dbc", "--reads", reads.to_str().unwrap()]);
    assert!(propose().contains("icarus data confirm"));
    let listed = done(&["data", "proposals"]);
    let number = |what: &str| {
        listed
            .lines()
            .find(|l| l.contains(what))
            .and_then(|l| l.split_whitespace().next())
            .unwrap_or_else(|| panic!("{what}: {listed}"))
            .to_string()
    };
    let n = number("bytes 0-1: engine speed as x/4 rpm");
    // no name typed: said what it is, nothing written
    let o = run(&["data", "confirm", "truck", &n]);
    assert!(
        !o.status.success() && out(&o).contains("type its name"),
        "{}",
        out(&o)
    );
    let set = || done(&["data", "truck", "--sample"]);
    assert!(!set().contains("Engine speed"));
    let said = done(&["data", "confirm", "truck", &n, "--name", "Engine speed"]);
    assert!(
        said.contains("confirmed ") && said.contains("ENGINE_SPEED"),
        "{said}"
    );
    assert!(said.contains("800"), "{said}");
    // the next step it prints works as typed
    let next = said.split("mark it so: icarus ").nth(1).unwrap().trim();
    let words: Vec<&str> = next.split_whitespace().collect();
    assert_eq!(words[words.len() - 2..], ["--adapter", "A"], "{next}");
    let checked = done(&[&words[..words.len() - 1], &["sim"]].concat());
    assert!(checked.contains("marked as checked"), "{checked}");
    let shown = set();
    assert!(
        shown.contains("Engine speed") && shown.contains("800"),
        "{shown}"
    );
    assert!(shown.contains("1 of 2 values named by hand"), "{shown}");
    // the same drive read again leaves it confirmed under its number, and once is enough
    propose();
    let again = done(&["data", "proposals"]);
    assert_eq!(again.matches("[confirmed ").count(), 1, "{again}");
    let o = run(&["data", "confirm", "truck", &n, "--name", "Engine speed"]);
    assert!(
        !o.status.success() && out(&o).contains("named already in truck: Engine speed"),
        "{}",
        out(&o)
    );
    assert!(propose().contains("1 confirmed before, left as confirmed"));
    // the capture imported again: what I confirmed stays
    let import = [
        "import",
        "buslog",
        log.to_str().unwrap(),
        "--name",
        "truck",
        "--make",
        "toyota",
        "--replace",
    ];
    assert!(done(&import).contains("1 value(s) named by hand in the set before are kept"));
    let shown = set();
    assert!(
        shown.contains("Engine speed") && shown.contains("1 of 2 values named by hand"),
        "{shown}"
    );
    // a list that is not there is said, with the ones that are
    let o = run(&["data", "proposals", "--store", "lates"]);
    assert!(
        !o.status.success() && out(&o).contains("--store takes latest"),
        "{}",
        out(&o)
    );
    // a file that cannot be read is not "none kept", and a later run leaves it as it is
    let file = home.path().join("state/icarus/proposals/latest.toml");
    std::fs::write(&file, "[[proposal]]\nplace = ").unwrap();
    for args in [
        &["data", "proposals"][..],
        &["obd", "dbc", "--reads", reads.to_str().unwrap()],
    ] {
        let o = run(args);
        assert!(
            !o.status.success() && out(&o).contains("not a file of proposals"),
            "{}",
            out(&o)
        );
        assert!(!out(&o).contains("no proposals kept yet"), "{}", out(&o));
    }
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "[[proposal]]\nplace = "
    );
}

/// A sweep whose set cannot be read whole asks nothing and leaves the file as it is: what it finds would go in that set, and
/// the vehicle's record would not ask for it again.
#[test]
fn a_sweep_says_first_that_its_set_cannot_be_read() {
    let home = icarus_obd::TestDir::new("labels-sweep-set");
    let set = home.path().join("config/icarus/data/found-toyota");
    std::fs::create_dir_all(&set).unwrap();
    let whole = "format = 1\nname = \"found-toyota\"\nmake = \"toyota\"\n[source]\nfrom = \"identifier sweep\"\n";
    for (file, text) in [
        ("7E0.toml", "[module]\nkind = engine\n"),
        ("set.toml", "name = found"),
    ] {
        std::fs::write(set.join("set.toml"), whole).unwrap();
        std::fs::write(set.join(file), text).unwrap();
        let o = icarus(
            home.path(),
            &["obd", "find", "7E0", "--make", "toyota", "--adapter", "sim"],
        );
        let said = out(&o);
        assert!(!o.status.success() && said.contains("mend it"), "{said}");
        assert!(
            said.contains("nothing was asked") && !said.contains("7E0:"),
            "{said}"
        );
        assert_eq!(std::fs::read_to_string(set.join(file)).unwrap(), text);
    }
}
