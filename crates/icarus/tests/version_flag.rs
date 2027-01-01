//! ICA-316: `icarus --version` says which Icarus this is, and `icarus version` stays the versions of a map.

use std::process::Command;

fn icarus(args: &[&str]) -> (bool, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_icarus"))
        .args(args)
        .output()
        .expect("icarus runs");
    (
        o.status.success(),
        String::from_utf8_lossy(&o.stdout).into_owned(),
    )
}

#[test]
fn the_flag_says_the_programs_own_version() {
    let want = format!("icarus {}", include_str!("../../../VERSION").trim());
    for flag in ["--version", "-V"] {
        let (ok, out) = icarus(&[flag]);
        assert!(ok, "{flag}");
        assert_eq!(out.trim_end(), want, "{flag}");
    }
}

#[test]
fn the_word_is_still_a_maps_versions() {
    let (ok, out) = icarus(&["version"]);
    assert!(!ok);
    assert_eq!(out, "");
}
