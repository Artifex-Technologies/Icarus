//! `icarus obd data --raw` (ICA-307): each answer's bytes beside its values, so an odd value can be worked out later.

use std::process::Command;

fn data(home: &std::path::Path, more: &[&str]) -> String {
    let o = Command::new(env!("CARGO_BIN_EXE_icarus"))
        .args(["obd", "data", "--set", "sim", "--adapter", "sim", "--guest"])
        .args(more)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env_remove("ICARUS_ADAPTER")
        .env_remove("ICARUS_READ_ONLY")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

#[test]
fn the_bytes_of_each_answer_are_shown_when_asked_for() {
    let home = icarus_obd::TestDir::new("data-raw");
    let plain = data(&home, &[]);
    assert!(!plain.contains(" bytes: "), "{plain}");
    let raw = data(&home, &["--raw"]);
    let line = raw.lines().find(|l| l.contains(" bytes: ")).expect(&raw);
    let hex = line.split(" bytes: ").nth(1).unwrap();
    assert!(
        hex.split(' ')
            .all(|b| b.len() == 2 && u8::from_str_radix(b, 16).is_ok()),
        "{line}"
    );
    // nothing of the simulated vehicle contradicts itself
    assert!(!raw.contains("looks wrong"), "{raw}");
}
