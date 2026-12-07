//! ICA-195 and ICA-196: `icarus ecu swap before|after` and `icarus ecu recover` through the command itself, on the simulated
//! bench ECM (`sim:bench`). Each test gets a home of its own (HOME and the XDG folders in a temp folder, removed after).

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

struct Home(PathBuf);

impl Home {
    fn new(tag: &str) -> Home {
        let dir = std::env::temp_dir().join(format!(
            "icarus-ecu-{tag}-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Home(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn icarus(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_icarus"))
            .args(args)
            .env("HOME", self.path())
            .env("XDG_CONFIG_HOME", self.path().join("config"))
            .env("XDG_STATE_HOME", self.path().join("state"))
            .env("XDG_DATA_HOME", self.path().join("data"))
            .env_remove("ICARUS_ADAPTER")
            .env_remove("ICARUS_READ_ONLY")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let o = self.icarus(args);
        assert!(
            o.status.success(),
            "{args:?}: {}\n{}",
            text(&o.stdout),
            text(&o.stderr)
        );
        text(&o.stdout)
    }

    fn files_in(&self, rel: &str) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.0.join(rel))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

const TRUCK: &str = icarus_obd::simecu::TRUCK_VIN;
const DONOR: &str = icarus_obd::simecu::DONOR_VIN;

#[test]
fn a_swap_to_a_donor_with_another_vin_and_b2799_leaves_toyotas_steps_listed() {
    let h = Home::new("swap");
    let before = h.ok(&[
        "ecu",
        "swap",
        "before",
        "truck-1",
        "--adapter",
        "sim:bench:vin=truck,codes=P0113",
        "--part",
        "89661-04K50",
        "--photo",
        "/nowhere/photo.jpg",
    ]);
    assert!(
        before.contains("label part number: 89661-04K50"),
        "{before}"
    );
    assert!(
        before.contains("calibration 7E8: ID BENCH-CAL-MAIN01"),
        "{before}"
    );
    assert!(before.contains("photo: /nowhere/photo.jpg"), "{before}");
    assert!(before.contains("no verified whole backup"), "{before}");
    assert!(
        before.contains("the replacement is not checked yet"),
        "{before}"
    );
    assert!(!before.contains(TRUCK), "the VIN is masked: {before}");
    let dir = "Documents/Icarus/Swaps/truck-1";
    assert_eq!(h.files_in(dir).len(), 1, "{:?}", h.files_in(dir));

    // the donor is installed: another VIN, B2799
    let after = h.ok(&[
        "ecu",
        "swap",
        "after",
        "truck-1",
        "--adapter",
        "sim:bench:vin=donor",
    ]);
    assert!(
        after.contains("VIN differs: Toyota VIN write needed"),
        "{after}"
    );
    assert!(
        after.contains("B2799: Toyota registration needed"),
        "{after}"
    );
    assert!(
        after.contains("Icarus performs none of these steps"),
        "{after}"
    );
    assert!(!after.contains(DONOR) && !after.contains(TRUCK), "{after}");
    let files = h.files_in(dir);
    assert_eq!(files.len(), 3, "{files:?}");
    assert!(files
        .iter()
        .any(|f| f.starts_with("diff-") && f.ends_with(".txt")));
    // the diff kept holds no whole VIN either
    let diff = files.iter().find(|f| f.starts_with("diff-")).unwrap();
    let kept = std::fs::read_to_string(h.path().join(dir).join(diff)).unwrap();
    assert!(!kept.contains(DONOR) && !kept.contains(TRUCK), "{kept}");
    // and nothing is in any repository or in the garage under a VIN
    assert!(!h.path().join("Documents/Icarus/Garage").exists());
}

#[test]
fn the_same_ecm_after_needs_no_vin_write_and_a_6mt_part_is_not_a_match() {
    let h = Home::new("same");
    let before = h.ok(&[
        "ecu",
        "swap",
        "before",
        "truck-2",
        "--adapter",
        "sim:bench:vin=truck,codes=none",
        "--part",
        "89661-04K52",
        "--replacement-part",
        "89661-04K61",
    ]);
    assert!(
        before.contains("STOP: the replacement's label number: NOT a match"),
        "{before}"
    );
    assert!(before.contains("T-SB-0043-20"), "{before}");
    assert!(
        before.contains("STOP: no bench baseline for the replacement"),
        "{before}"
    );
    let after = h.ok(&[
        "ecu",
        "swap",
        "after",
        "truck-2",
        "--adapter",
        "sim:bench:vin=truck,codes=none",
    ]);
    assert!(!after.contains("Toyota VIN write needed"), "{after}");
    assert!(!after.contains("registration needed"), "{after}");
    // a swap with no record before it is refused before anything is opened
    let o = h.icarus(&[
        "ecu",
        "swap",
        "after",
        "never-read",
        "--adapter",
        "sim:bench",
    ]);
    assert!(!o.status.success());
    assert!(
        text(&o.stderr).contains("no swap records kept"),
        "{}",
        text(&o.stderr)
    );
}

#[test]
fn the_recovery_advisor_names_the_rung_for_each_state() {
    let h = Home::new("recover");
    let say = |adapter: &str, extra: &[&str]| {
        let mut a = vec!["ecu", "recover", "--adapter", adapter];
        a.extend(extra);
        h.ok(&a)
    };
    let s = say(
        "sim:bench:fault=boot",
        &["--where", "bench", "--boot", "asserted"],
    );
    assert!(s.contains("silent") && s.contains("Next rung: 3"), "{s}");
    assert!(s.contains("release BOOT"), "{s}");
    let s = say("sim:bench:fault=sag", &["--where", "bench"]);
    assert!(
        s.contains("programming-only") && s.contains("Next rung: 1"),
        "{s}"
    );
    assert!(s.contains("T-SB-0134-16"), "{s}");
    let s = say("sim:bench:fault=interrupted-read", &["--where", "bench"]);
    assert!(s.contains("Next rung: 3"), "{s}");
    let s = say("sim:bench:codes=none", &["--where", "bench"]);
    assert!(s.contains("Next rung: 0"), "{s}");
    // refusals: an adapter that is not a cable on USB, and no adapter named
    let o = h.icarus(&["ecu", "recover", "--adapter", "bt:AA:BB:CC:DD:EE:FF"]);
    assert!(!o.status.success());
    let o = h.icarus(&["ecu", "recover"]);
    assert!(!o.status.success());
}
