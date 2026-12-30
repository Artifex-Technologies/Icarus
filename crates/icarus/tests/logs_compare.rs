//! ICA-210: `icarus logs compare` through the command itself, on two made-up recordings in a home of the test's own (HOME
//! in a temp folder, removed after), so nothing of the real home is read.

use std::path::PathBuf;
use std::process::Command;

/// A recording: `n` warm, closed-loop rows at 2200 rpm, 70 % load, 20 g/s, with this timing.
fn drive(n: usize, timing: f64) -> String {
    let mut s = String::from(
        "# adapter: made-up adapter\ntime_s,\"Engine speed [rpm]\",\"Engine load [%]\",\"Timing advance [° before TDC]\",\
         \"Mass air flow [g/s]\",\"Short-term fuel trim, bank 1 [%]\",\"Long-term fuel trim, bank 1 [%]\",\
         \"Coolant temperature [°C]\",\"Commanded lambda [λ]\"\n",
    );
    for i in 0..n {
        s.push_str(&format!(
            "{:.1},2200,70,{timing:.1},20,1.0,-4.0,90,1.00\n",
            i as f64 * 0.5
        ));
    }
    s
}

#[test]
fn two_recordings_by_name_and_a_minimum_row_count() {
    // removed when the test ends (ICA-240: a failing test's too)
    let own = icarus_obd::TestDir::new("logs-compare");
    let home: PathBuf = own.to_path_buf();
    let logs = home.join("Documents/Icarus/logs");
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("a.csv"), drive(12, 25.0)).unwrap();
    std::fs::write(logs.join("b.csv"), drive(12, 20.0)).unwrap();
    let run = |args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_icarus"))
            .args(args)
            .env("HOME", &home)
            // the binary is built without icarus-obd's test-home guard (ICA-225): a config or state folder from the
            // shell that runs the tests must not reach the real one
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
    };
    let (ok, out, err) = run(&["logs", "compare", "a.csv", "b.csv"]);
    assert!(ok, "{err}");
    assert!(
        out.contains("25.0° (12 rows)") && out.contains("-5.0°"),
        "{out}"
    );
    assert!(out.contains("coolant 176 °F (80 °C) or more"), "{out}");
    assert!(out.contains("made-up adapter"), "{out}");
    let (ok, out, _) = run(&["logs", "compare", "a.csv", "b.csv", "--min-rows", "20"]);
    assert!(ok);
    assert!(
        out.contains("thin (12 rows)") && !out.contains("-5.0°"),
        "{out}"
    );
    let (ok, _, err) = run(&["logs", "compare", "a.csv"]);
    assert!(!ok && err.contains("usage"), "{err}");
    let (ok, _, err) = run(&["logs", "compare", "a.csv", "missing.csv"]);
    assert!(!ok && err.contains("missing.csv"), "{err}");
    // ICA-293: a recording as a MegaLogViewer log beside it, never over a file
    let (ok, out, err) = run(&["logs", "mlg", "a.csv"]);
    assert!(
        ok && out.contains("12 readings of 8 value(s)"),
        "{out}{err}"
    );
    let made = std::fs::read(logs.join("a.mlg")).unwrap();
    assert!(made.starts_with(b"MLVLG\0\0\x02"));
    assert!(!made.windows(7).any(|w| w == b"made-up"), "no # line in it");
    let (ok, _, err) = run(&["logs", "mlg", "a.csv"]);
    assert!(!ok && err.contains("a.mlg"), "{err}");
    assert_eq!(std::fs::read(logs.join("a.mlg")).unwrap(), made);
    // ICA-293: values of my own, in the summary and in the exported log; one that lacks a value says which
    let (ok, out, err) = run(&[
        "channels",
        "add",
        "Grams a turn",
        "g/rev",
        "{10} * 60 / {0C}",
    ]);
    assert!(ok && out.contains("Grams a turn [g/rev]"), "{out}{err}");
    let (ok, _, err) = run(&["channels", "add", "Boost", "kPa", "{0B} - {33}"]);
    assert!(ok, "{err}");
    let (ok, out, _) = run(&["logs", "derived", "a.csv"]);
    // 20 g/s at 2200 rpm: 20 x 60 / 2200 = 0.545 g a turn
    assert!(
        ok && out.contains("Grams a turn: 0.55 to 0.55 g/rev"),
        "{out}"
    );
    assert!(out.contains("Boost: not worked out:"), "{out}");
    let to = home.join("b.mlg");
    let (ok, out, err) = run(&["logs", "mlg", "a.csv", "--out", to.to_str().unwrap()]);
    assert!(ok && out.contains("of 9 value(s)"), "{out}");
    assert!(err.contains("note: Boost: not worked out"), "{err}");
    let (ok, _, _) = run(&["channels", "remove", "boost"]);
    assert!(ok);
    let (ok, _, err) = run(&["channels", "add", "Bad", "", "{0B} +"]);
    assert!(!ok && err.contains("does not read"), "{err}");
    let _ = std::fs::remove_dir_all(&home);
}
