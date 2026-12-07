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
