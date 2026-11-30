//! ICA-116, ICA-115 and ICA-118 through the command itself: `icarus logs speedo`, `icarus logs limits` and
//! `icarus obd bench`, on made-up recordings and the simulated vehicle, in a home of the test's own (HOME in a temp
//! folder, removed after), so nothing of the real home is read.

use std::path::PathBuf;
use std::process::Command;

fn home(tag: &str) -> PathBuf {
    let home = std::env::temp_dir().join(format!(
        "icarus-{tag}-{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    std::fs::create_dir_all(home.join("Documents/Icarus/logs")).unwrap();
    home
}

fn icarus(home: &PathBuf, args: &[&str]) -> (bool, String, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_icarus"))
        .args(args)
        .env("HOME", home)
        // the binary is built without icarus-obd's test-home guard (ICA-225): a config or state folder from the shell
        // that runs the tests must not reach the real one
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

/// A made-up drive with GPS as the recorder writes one, two rows a second: the real speed swings between 40 and
/// 120 km/h; the vehicle reports `k` times what it was 0.3 s ago in whole km/h, read when the row's sweep begins (the
/// row's time); the receiver gives a fix a second, and a row holds the latest one when its sweep ends (when the next
/// row begins), so a row repeats it until the next. The pedal rests at 15 % throughout.
fn drive_with_gps(secs: usize, k: f64, real: impl Fn(f64) -> f64) -> String {
    let mut s = String::from(
        "# adapter: made-up adapter\ntime_s,\"Engine speed [rpm]\",\"Vehicle speed [km/h]\",\
         \"Accelerator pedal position D [%]\",\"Throttle position [%]\",\"GPS latitude [°]\",\"GPS longitude [°]\",\
         \"GPS speed [km/h]\"\n",
    );
    for i in 0..secs * 2 {
        let t = i as f64 * 0.5;
        let own = (k * real(t - 0.3)).round();
        let fix = (t + 0.5 - 0.37).floor() + 0.37;
        s.push_str(&format!(
            "{t:.2},2000,{own:.0},15.0,15.0,{:.6},-110.000000,{:.6}\n",
            45.0 + fix * 1e-5,
            real(fix)
        ));
    }
    s
}

fn mixed(t: f64) -> f64 {
    80.0 + 30.0 * (t / 40.0 * std::f64::consts::TAU).sin()
        + 10.0 * (t / 7.0 * std::f64::consts::TAU).sin()
}

#[test]
fn the_reported_speeds_error_over_a_whole_drive() {
    let home = home("logs-speedo");
    let logs = home.join("Documents/Icarus/logs");
    std::fs::write(logs.join("gps.csv"), drive_with_gps(600, 0.945, mixed)).unwrap();
    std::fs::write(logs.join("slow.csv"), drive_with_gps(120, 0.945, |_| 20.0)).unwrap();
    std::fs::write(
        logs.join("bare.csv"),
        "time_s,\"Engine speed [rpm]\",\"Vehicle speed [km/h]\"\n0,2000,100\n1,2000,100\n",
    )
    .unwrap();
    // by its name in the logs folder
    let (ok, out, err) = icarus(&home, &["logs", "speedo", "gps.csv"]);
    assert!(ok, "{err}");
    assert!(
        out.starts_with(
            "Vehicle speed against GPS over the whole drive: the speed the vehicle reports (PID 0D; the dash needle \
             may differ) reads 5.5 % low against GPS ("
        ),
        "{out}"
    );
    assert!(
        out.contains("At a true 65 mph (105 km/h) it reports 61.4 mph"),
        "{out}"
    );
    assert!(
        out.contains("The vehicle's reading trails GPS by "),
        "{out}"
    );
    assert!(
        out.contains(", give or take 250 ms (a row every 0.50 s); spread after the fit "),
        "{out}"
    );
    // too few fixes above 19 mph: a message, no figure
    let (ok, out, err) = icarus(&home, &["logs", "speedo", "slow.csv"]);
    assert!(!ok && out.is_empty(), "{out}");
    assert!(err.contains("only 0 GPS fixes above 19 mph"), "{err}");
    let (ok, _, err) = icarus(&home, &["logs", "speedo", "bare.csv"]);
    assert!(!ok && err.contains("no GPS speed"), "{err}");
    let (ok, _, err) = icarus(&home, &["logs", "speedo"]);
    assert!(!ok && err.contains("icarus logs speedo FILE"), "{err}");
    let (ok, _, err) = icarus(&home, &["logs", "speedo", "missing.csv"]);
    assert!(!ok && err.contains("missing.csv"), "{err}");
    // an ordinary drive: none found, with how long one would have had to last to show and the rules; a recording
    // without a pedal cannot say
    let (ok, out, err) = icarus(&home, &["logs", "limits", "gps.csv"]);
    assert!(ok, "{err}");
    assert!(
        out.starts_with(
            "What limited the vehicle: none found lasting 1.5 s or more (a row every 0.50 s; a rev limit would need \
             2.0 s, the throttle held back 2.5 s; a shorter touch would not show).\nJudged by, with the pedal 30 \
             points or more above its rest reading"
        ),
        "{out}"
    );
    let (ok, _, err) = icarus(&home, &["logs", "limits", "bare.csv"]);
    assert!(
        !ok && err
            .contains("cannot be told from this recording: it has no accelerator pedal column"),
        "{err}"
    );
    let _ = std::fs::remove_dir_all(&home);
}

/// A run to the speed limiter: the pedal down to 150 km/h (93 mph), where the throttle closes and the speed holds.
#[test]
fn a_run_into_the_speed_limiter_looks_like_it() {
    let home = home("logs-limits");
    let mut s = String::from(
        "time_s,\"Engine speed [rpm]\",\"Vehicle speed [km/h]\",\"Accelerator pedal position D [%]\",\
         \"Throttle position [%]\"\n",
    );
    for i in 0..80 {
        let t = i as f64 * 0.5;
        let row = if t < 6.0 {
            (700.0, 0.0, 15.0, 15.0)
        } else if t < 24.0 {
            let v = (t - 6.0) / 18.0 * 150.0;
            (2000.0 + v * 18.0, v, 85.0, 90.0)
        } else if t < 32.0 {
            (4700.0, 150.0, 85.0, 20.0)
        } else {
            (3000.0, 120.0, 15.0, 15.0)
        };
        s.push_str(&format!(
            "{t:.2},{:.0},{:.0},{:.1},{:.1}\n",
            row.0, row.1, row.2, row.3
        ));
    }
    let file = home.join("Documents/Icarus/logs/limiter.csv");
    std::fs::write(&file, s).unwrap();
    // by its path
    let (ok, out, err) = icarus(&home, &["logs", "limits", file.to_str().unwrap()]);
    assert!(ok, "{err}");
    assert!(
        out.starts_with("What limited the vehicle (pedal held open; a row every 0.50 s, "),
        "{out}"
    );
    assert!(
        out.contains(
            "\n- at 0:24 for 7.5 s: looks like the vehicle speed limiter: 93 mph (150 km/h) as the vehicle reports \
             it, this recording's highest, at 4700 rpm; pedal 85 %, throttle 20 %, held back in 16 of 16 readings\n"
        ),
        "{out}"
    );
    assert!(
        out.contains("\nJudged by, with the pedal 30 points"),
        "{out}"
    );
    let _ = std::fs::remove_dir_all(&home);
}

/// ICA-118's done on sim: the bench prints every field. One second by the computer's clock; nothing here depends on
/// how fast it went.
#[test]
fn the_bench_prints_every_field_on_the_simulated_vehicle() {
    let home = home("obd-bench");
    let (ok, out, err) = icarus(&home, &["obd", "bench", "--adapter", "sim", "--secs", "1"]);
    assert!(ok, "{err}");
    for field in [
        "Adapter         ELM327",
        "Protocol        ISO 15765-4 CAN",
        "Read            ",
        "Values          ",
        "Requests        ",
        "Asked again     0 ",
        "Answer time     mean ",
        "95th percentile ",
        "longest ",
        "Timeouts        0",
        "Adapter errors  0",
        "Unanswered      ",
        "In one line     ",
        "Response count  off",
    ] {
        assert!(out.contains(field), "{field:?} is missing from:\n{out}");
    }
    // with the digit asked for: the simulated vehicle's engine and transmission both answer, so it is not sent, and
    // that is said
    let (ok, out, err) = icarus(
        &home,
        &["obd", "bench", "--adapter", "sim", "--secs", "1", "--digit"],
    );
    assert!(ok, "{err}");
    assert!(
        out.contains("Response count  asked for, but not sent: more than one module answered"),
        "{out}"
    );
    // on the simulated vehicle whose engine alone answers, it goes out with every request
    let (ok, out, err) = icarus(
        &home,
        &[
            "obd",
            "bench",
            "--adapter",
            "sim:engine",
            "--secs",
            "1",
            "--digit",
        ],
    );
    assert!(ok, "{err}");
    let sent = |line: &str, before: &str, after: &str| -> String {
        let l = out
            .lines()
            .find(|l| l.starts_with(line))
            .unwrap_or_else(|| panic!("{line:?} is missing from:\n{out}"));
        let from = l.find(before).map_or(0, |i| i + before.len());
        l[from..l[from..].find(after).map_or(l.len(), |i| from + i)].to_string()
    };
    let requests = sent("Requests        ", "a second (", " sent)");
    assert_eq!(
        sent("Response count  ", "Response count  ", "\n"),
        format!("on ({requests} requests carried it)"),
        "{out}"
    );
    assert!(out.contains("Asked again     0 "), "{out}");
    let (ok, _, err) = icarus(&home, &["obd", "bench", "--adapter", "sim", "--secs", "0"]);
    assert!(!ok && err.contains("--secs: 1 to 600"), "{err}");
    let _ = std::fs::remove_dir_all(&home);
}
