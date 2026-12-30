//! ICA-217: a vehicle's folder from one home to another through the command itself, encrypted. Each home is a temp folder of
//! the test's own; the VIN is a made-up one.

use std::path::Path;
use std::process::{Command, Output};

const VIN: &str = "1M8GDM9AXKP042788";

fn icarus(home: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_icarus"))
        .args(args)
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

fn ok(o: Output) -> String {
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(o.status.success(), "{err}");
    String::from_utf8_lossy(&o.stdout).into_owned()
}

/// Every file under a folder with its bytes, sorted.
fn files(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(d).unwrap().map(|e| e.unwrap().path()) {
            if e.is_dir() {
                todo.push(e);
            } else {
                let name = e.strip_prefix(dir).unwrap().display().to_string();
                out.push((name, std::fs::read(&e).unwrap()));
            }
        }
    }
    out.sort();
    out
}

#[test]
fn a_vehicle_moves_to_another_home() {
    let t = icarus_obd::TestDir::new("garage-move-cli");
    let (a, b) = (t.join("a"), t.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    ok(icarus(&a, &["garage", VIN, "1989 Test Coach"]));
    ok(icarus(
        &a,
        &["garage", "service", VIN, "add", "oil", "--miles", "1000"],
    ));
    ok(icarus(&a, &["garage", "read-only", VIN, "on"]));
    let (key, wrong) = (t.join("key"), t.join("wrong"));
    std::fs::write(&key, "correct horse battery\n").unwrap();
    std::fs::write(&wrong, "correct horse\n").unwrap();
    let (key, wrong) = (key.to_str().unwrap(), wrong.to_str().unwrap());
    let file = t.join("coach.icarus");
    let file = file.to_str().unwrap();
    let said = ok(icarus(
        &a,
        &["garage", "export", VIN, file, "--passphrase-file", key],
    ));
    assert!(said.contains("It is encrypted"), "{said}");
    // never over a file, and a wrong passphrase brings nothing
    assert!(!icarus(&a, &["garage", "export", VIN, file])
        .status
        .success());
    let o = icarus(&b, &["garage", "import", file, "--passphrase-file", wrong]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("wrong passphrase"));
    let garage = "Documents/Icarus/Vehicles";
    assert!(!b.join(garage).exists() || files(&b.join(garage)).is_empty());
    ok(icarus(
        &b,
        &["garage", "import", file, "--passphrase-file", key],
    ));
    assert!(!files(&a.join(garage)).is_empty());
    assert_eq!(files(&a.join(garage)), files(&b.join(garage)));
    let list = ok(icarus(&b, &["garage"]));
    assert!(
        list.contains("1989 Test Coach") && list.contains("(Read-Only)"),
        "{list}"
    );
    // plain: it says so
    let plain = t.join("plain.tar.gz");
    let said = ok(icarus(
        &a,
        &["garage", "export", VIN, plain.to_str().unwrap()],
    ));
    assert!(said.contains("NOT encrypted"), "{said}");
}
