//! ICA-287 through the command: a head unit named from a typed text and from the simulated BMW's own identity read.

use std::process::Command;

fn icarus(args: &[&str]) -> (bool, String) {
    let home = icarus_obd::TestDir::new("headunit");
    let o = Command::new(env!("CARGO_BIN_EXE_icarus"))
        .args(args)
        .env("HOME", &*home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env_remove("ICARUS_ADAPTER")
        .output()
        .unwrap();
    (
        o.status.success(),
        String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr),
    )
}

#[test]
fn a_typed_model_id_and_a_vehicle_name_a_unit() {
    let (ok, t) = icarus(&["headunit", "17TDT0NA-EA00"]);
    assert!(
        ok && t.contains("made by Pioneer (Entune 3.0 Audio)"),
        "{t}"
    );
    assert!(t.contains("sources") && t.contains("T-SB-0143-18") && t.contains("only names it"));
    let (ok, t) = icarus(&["headunit", "--vehicle", "2017 Toyota Tacoma"]);
    assert!(
        ok && t.contains("made by Panasonic") && t.contains("may have another one"),
        "{t}"
    );
    let (ok, t) = icarus(&["headunit", "something else"]);
    assert!(ok && t.contains("not a head unit Icarus knows"), "{t}");
    let (ok, t) = icarus(&["headunit"]);
    assert!(ok && t.contains("NBT Evo") && t.contains("ccNC"), "{t}");
}

#[test]
fn a_read_module_says_which_unit_it_is() {
    let (ok, t) = icarus(&["obd", "module", "6F1.63", "--adapter", "sim:bmw", "--guest"]);
    assert!(
        ok && t.contains("head unit         BMW, Mini and Toyota Supra NBT Evo"),
        "{t}"
    );
    let (ok, t) = icarus(&["obd", "module", "6F1.60", "--adapter", "sim:bmw", "--guest"]);
    assert!(ok && !t.contains("NBT Evo"), "{t}");
    // 6F1 alone and the address every module hears are no module
    for none in ["6F1", "6F1.DF", "6F1.EF"] {
        let (ok, t) = icarus(&["obd", "module", none, "--adapter", "sim:bmw", "--guest"]);
        assert!(!ok && t.contains("refused"), "{none}: {t}");
    }
}

/// ICA-288: a file that is none is refused by the command, with a reason.
#[test]
fn a_file_that_is_no_update_is_refused() {
    let t = icarus_obd::TestDir::new("headunit-file");
    let f = t.join("17TDT0NA-EA00_1010.kwi");
    std::fs::write(&f, "not one").unwrap();
    let (ok, t) = icarus(&["headunit", "file", f.to_str().unwrap()]);
    assert!(!ok && t.contains("not an update file Icarus knows"), "{t}");
}
