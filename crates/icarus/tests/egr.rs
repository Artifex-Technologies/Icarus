//! ICA-96: `icarus obd egr` reads the simulated diesel (`sim:diesel`): commanded against actual, the temperature, the
//! EGR test results judged and the EGR codes explained; on the plain simulated vehicle it says it reports no EGR values;
//! `--stand` prints the test-stand checklist with no adapter. Each run gets a home of its own, removed after.

use std::path::PathBuf;
use std::process::Command;

fn icarus(args: &[&str]) -> String {
    let home: PathBuf = std::env::temp_dir().join(format!(
        "icarus-egr-{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    std::fs::create_dir_all(&home).unwrap();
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
    let _ = std::fs::remove_dir_all(&home);
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(
        o.status.success(),
        "{args:?}: {out}{}",
        String::from_utf8_lossy(&o.stderr)
    );
    out
}

#[test]
fn the_simulated_diesel_egr_is_read_and_explained() {
    let t = icarus(&["obd", "egr", "--adapter", "sim:diesel"]);
    assert!(t.contains("opens 15.0 points less than commanded"), "{t}");
    assert!(t.contains("356 °F"), "{t}");
    assert!(t.contains("EGR system, bank 1"), "{t}");
    assert!(t.contains("P0401 (stored"), "{t}");
    assert!(t.contains("What it checks:"), "{t}");
}

#[test]
fn a_vehicle_without_egr_values_says_so() {
    let t = icarus(&["obd", "egr", "--adapter", "sim"]);
    assert!(t.contains("reports no EGR values"), "{t}");
    assert!(t.contains("No listed EGR code"), "{t}");
}

#[test]
fn the_stand_checklist_needs_no_adapter() {
    let t = icarus(&["obd", "egr", "--stand"]);
    assert!(t.contains("The other modules it listens to"), "{t}");
    assert!(t.contains("immobilizer"), "{t}");
}
