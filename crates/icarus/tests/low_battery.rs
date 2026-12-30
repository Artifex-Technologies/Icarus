//! ICA-306: a low battery through the command itself, on the simulated vehicle with its engine off, in a home of the test's
//! own.

use std::process::{Command, Output};

fn icarus(home: &std::path::Path, adapter: &str, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_icarus"))
        .args(args)
        .args(["--adapter", adapter, "--guest"])
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env_remove("ICARUS_ADAPTER")
        .env_remove("ICARUS_READ_ONLY")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap()
}

const LONG: [&[&str]; 4] = [
    &["obd", "report"],
    &["obd", "scan"],
    &["obd", "data", "--set", "sim"],
    &["obd", "live", "0C", "--count", "4", "--every", "1"],
];

#[test]
fn a_healthy_battery_says_nothing_and_a_low_one_is_said_and_read() {
    let home = icarus_obd::TestDir::new("low-battery-said");
    for args in LONG {
        for (adapter, said) in [
            ("sim", false),
            ("sim:off", false),
            ("sim:battery=11.4", true),
        ] {
            let o = icarus(&home, adapter, args);
            let err = String::from_utf8_lossy(&o.stderr);
            assert!(o.status.success(), "{args:?} {adapter}: {err}");
            assert_eq!(
                err.contains("Low battery: 11.4 V"),
                said,
                "{args:?} {adapter}: {err}"
            );
        }
    }
}

#[test]
fn a_very_low_battery_refuses_a_long_read_until_told_and_never_a_short_one() {
    let home = icarus_obd::TestDir::new("low-battery-refused");
    for args in LONG {
        let o = icarus(&home, "sim:battery=5.6", args);
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(
            !o.status.success() && err.contains("5.6 V"),
            "{args:?}: {err}"
        );
        assert!(err.contains("--low-battery"), "{args:?}: {err}");
        let told: Vec<&str> = args.iter().copied().chain(["--low-battery"]).collect();
        let o = icarus(&home, "sim:battery=5.6", &told);
        assert!(
            o.status.success(),
            "{told:?}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
    }
    let o = icarus(&home, "sim:battery=5.6", &["obd", "codes"]);
    assert!(o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("Very low battery"));
}

#[test]
fn a_battery_that_falls_stops_each_long_read() {
    let home = icarus_obd::TestDir::new("low-battery-falls");
    for args in LONG {
        let o = icarus(&home, "sim:battery=11.4/10.6", args);
        let all = [o.stdout, o.stderr].concat();
        let all = String::from_utf8_lossy(&all);
        assert!(all.contains("fell to 10.6 V"), "{args:?}: {all}");
    }
}
