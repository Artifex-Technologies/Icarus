//! ICA-284: `icarus obd ssm` reads a simulated Subaru's own values and records them, in a read-only guest session too; on
//! another make it asks nothing. Each run gets a home of its own, removed after.

use std::process::{Command, Output};

fn icarus(tag: &str, args: &[&str]) -> (Output, String) {
    let home = std::env::temp_dir().join(format!("icarus-ssm-{}-{tag}", std::process::id()));
    std::fs::create_dir_all(&home).unwrap();
    let csv = home.join("ssm.csv");
    let args: Vec<&str> = args
        .iter()
        .map(|a| {
            if *a == "CSV" {
                csv.to_str().unwrap()
            } else {
                a
            }
        })
        .collect();
    let o = Command::new(env!("CARGO_BIN_EXE_icarus"))
        .args(args)
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env_remove("ICARUS_ADAPTER")
        .env_remove("ICARUS_READ_ONLY")
        .output()
        .unwrap();
    let recorded = std::fs::read_to_string(&csv).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&home);
    (o, recorded)
}

#[test]
fn a_subarus_own_values_are_shown_beside_the_standard_ones() {
    let (o, _) = icarus(
        "show",
        &["obd", "ssm", "--adapter", "sim:subaru", "--guest"],
    );
    let t = String::from_utf8_lossy(&o.stdout);
    assert!(
        o.status.success(),
        "{t}{}",
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(t.contains("ROM ID 123456789A, over CAN, 20 of"), "{t}");
    let line = |name: &str| t.lines().find(|l| l.contains(name)).unwrap_or_default();
    assert!(line("Knock correction").ends_with("0.0 °"), "{t}");
    assert!(line("Coolant temperature").contains("(OBD-II: "), "{t}");
}

#[test]
fn they_are_recorded() {
    let (o, csv) = icarus(
        "csv",
        &[
            "obd",
            "ssm",
            "--adapter",
            "sim:subaru",
            "--csv",
            "CSV",
            "--secs",
            "0.3",
        ],
    );
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let mut lines = csv.lines().filter(|l| !l.starts_with('#'));
    let head = lines.next().unwrap();
    assert!(
        head.starts_with("time_s,\"Knock correction [°]\",\"Learned"),
        "{csv}"
    );
    let row = lines.next().unwrap();
    assert!(row.contains(",0.00,3.00,14.00,-68.00,"), "{csv}");
    assert_eq!(row.split(',').count(), 21);
}

#[test]
fn another_make_is_not_asked() {
    let (o, _) = icarus("other", &["obd", "ssm", "--adapter", "sim"]);
    assert!(!o.status.success());
    let e = String::from_utf8_lossy(&o.stderr);
    assert!(e.contains("not a Subaru by its VIN"), "{e}");
}
