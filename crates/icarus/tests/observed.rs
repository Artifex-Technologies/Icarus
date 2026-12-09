//! ICA-264: `icarus logs observed` through the command itself, on made-up recordings in a home of the test's own (HOME
//! and the XDG folders in a temp folder, removed after), so nothing of the real home is read or written.

use std::path::Path;
use std::process::Command;

fn run(home: &Path, args: &[&str]) -> (bool, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_icarus"))
        .args(args)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env_remove("ICARUS_ADAPTER")
        .env_remove("ICARUS_READ_ONLY")
        .env("ICARUS_UNITS", "us")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    (
        o.status.success(),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

/// A made-up drive on one blend: 12 warm rows at 2,200 rpm and 70 % load with this timing, 12 at 3,000 rpm and 50 %
/// with 5 degrees more, then a pull through the gears (the gear read every row) and back down.
fn drive(fuel: &str, timing: f64) -> String {
    let mut s = format!(
        "# adapter: made-up adapter\n{fuel}time_s,\"Engine speed [rpm]\",\"Engine load [%]\",\
         \"Timing advance [° before TDC]\",\"Coolant temperature [°C]\",\"Vehicle speed [km/h]\",\
         \"Accelerator pedal position D [%]\",\"Gear (700 22 1621)\"\n"
    );
    let mut t = 0.0;
    let mut row =
        |s: &mut String, rpm: f64, load: f64, timing: f64, kmh: f64, pedal: f64, gear: u8| {
            s.push_str(&format!(
                "{t:.1},{rpm:.0},{load:.0},{timing:.1},90,{kmh:.0},{pedal:.1},{gear}\n"
            ));
            t += 0.5;
        };
    for _ in 0..12 {
        row(&mut s, 2200.0, 70.0, timing, 60.0, 30.0, 4);
    }
    for _ in 0..12 {
        row(&mut s, 3000.0, 50.0, timing + 5.0, 60.0, 30.0, 4);
    }
    for k in 0..=60 {
        let kmh = k as f64;
        let gear = 1 + (kmh >= 20.0) as u8 + (kmh >= 40.0) as u8;
        row(&mut s, 1500.0 + kmh * 20.0, 40.0, timing, kmh, 25.0, gear);
    }
    s
}

#[test]
fn observed_maps_from_the_command_one_side_by_blend_and_as_csv() {
    // removed when the test ends (a failing test's too)
    let own = icarus_obd::TestDir::new("logs-observed");
    let home = own.to_path_buf();
    let logs = home.join("Documents/Icarus/logs");
    std::fs::create_dir_all(&logs).unwrap();
    let line = |blend: &str, aki: f64, e: f64| {
        format!(
            "# fuel: tank {blend}; filled 2026-11-01, 21.1 gal; blend {blend} (estimated {aki:.1} AKI, {e:.1} % \
             ethanol)\n"
        )
    };
    std::fs::write(logs.join("a.csv"), drive(&line("91 E0", 91.0, 0.0), 25.0)).unwrap();
    std::fs::write(logs.join("b.csv"), drive(&line("87 E10", 87.0, 10.0), 22.0)).unwrap();

    // the files given, as one side
    let (ok, out, err) = run(&home, &["logs", "observed", "a.csv", "b.csv"]);
    assert!(ok, "{err}");
    for part in [
        "This is observed behavior, not the calibration itself",
        "coolant 176 °F (80 °C) or more",
        "2 recordings (a.csv, b.csv)",
        "Ignition timing (degrees before top dead center), by engine speed (rpm) and engine load (%):",
        "From Timing advance [° before TDC] (2 recordings), by Engine load [%] and Engine speed [rpm].",
        "Median (blank: fewer than 10 readings):",
        "Intake cam timing, bank 1, target angle (degrees): skipped, no recording holds a reading of it",
        "Shift points: road speed (mph) at each shift and lock-up change",
        "The pedal (Accelerator pedal position D [%]) is its column's own percent",
        "1-2 upshift",
        "Lock-up: not shown, no recording has an on/off lock-up column",
        "Limits seen",
    ] {
        assert!(out.contains(part), "{part:?} is missing from:\n{out}");
    }
    // 24 rows at 2,200 rpm and 70 %: timing 25 and 22, the median between them
    assert!(out.contains("23.5"), "{out}");

    // every recording (no vehicle folders), a side a blend, the highest octane first, with the difference
    let (ok, out, err) = run(&home, &["logs", "observed", "--by-fuel"]);
    assert!(ok, "{err}");
    assert!(
        out.contains("1. 91 E0: 1 recording (a.csv)")
            && out.contains("2. 87 E10: 1 recording (b.csv)"),
        "{out}"
    );
    assert!(
        out.contains("Difference 2 - 1") && out.contains("2,000-2,400 rpm, load 70-80 %"),
        "{out}"
    );
    assert!(out.contains("25.0 (12)") && out.contains("-3.0"), "{out}");

    // a lower minimum, and the tables written as CSV files
    let csv = home.join("tables");
    let (ok, out, err) = run(
        &home,
        &[
            "logs",
            "observed",
            "a.csv",
            "--min-count",
            "3",
            "--csv",
            csv.to_str().unwrap(),
        ],
    );
    assert!(ok, "{err}");
    assert!(
        out.contains("Median (blank: fewer than 3 readings):"),
        "{out}"
    );
    assert!(
        out.contains("CSV files to a new folder, ")
            && out.contains("(never over files written before)"),
        "{out}"
    );
    let folders = || -> Vec<std::path::PathBuf> {
        let mut v: Vec<_> = std::fs::read_dir(&csv)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        v.sort();
        v
    };
    let first = folders();
    assert_eq!(first.len(), 1, "{first:?}");
    assert!(first[0]
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("observed-"));
    let timing = std::fs::read_to_string(first[0].join("timing.csv")).unwrap();
    assert!(
        timing.contains("These recordings,2000,2400,70,80,25.00,12,no"),
        "{timing}"
    );
    assert!(first[0].join("shifts.csv").is_file() && first[0].join("limits.csv").is_file());
    // again: a second folder, the first one's files as they were
    let (ok, _, err) = run(
        &home,
        &["logs", "observed", "b.csv", "--csv", csv.to_str().unwrap()],
    );
    assert!(ok, "{err}");
    assert_eq!(folders().len(), 2);
    assert_eq!(
        std::fs::read_to_string(first[0].join("timing.csv")).unwrap(),
        timing
    );

    // the same drive named twice (by its name and by its path) is read once
    let (ok, out, err) = run(
        &home,
        &[
            "logs",
            "observed",
            "a.csv",
            logs.join("a.csv").to_str().unwrap(),
        ],
    );
    assert!(ok, "{err}");
    assert!(out.contains("1 recording (a.csv)"), "{out}");

    // what it refuses
    let (ok, _, err) = run(&home, &["logs", "observed", "--min-count", "0"]);
    assert!(
        !ok && err.contains("--min-count needs a whole number"),
        "{err}"
    );
    let (ok, _, err) = run(&home, &["logs", "observed", "nothere.csv"]);
    assert!(!ok && err.contains("nothere.csv: no such file"), "{err}");
    let (ok, _, err) = run(
        &home,
        &["logs", "observed", "a.csv", "--vin", "1M8GDM9AXKP042788"],
    );
    assert!(
        !ok && err.contains("give it, or recordings, not both"),
        "{err}"
    );
    // --csv with a relative folder not there yet, run inside a repository: refused, judged from the folder it runs in
    let repo = home.join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_icarus"))
        .args([
            "logs",
            "observed",
            logs.join("a.csv").to_str().unwrap(),
            "--csv",
            "new-tables",
        ])
        .current_dir(&repo)
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env_remove("ICARUS_ADAPTER")
        .env_remove("ICARUS_READ_ONLY")
        .env("ICARUS_UNITS", "us")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        !o.status.success() && err.contains("inside a git repository"),
        "{err}"
    );
    assert!(!repo.join("new-tables").exists());
}
