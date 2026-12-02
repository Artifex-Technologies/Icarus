//! ICA-193: `icarus bench check` through the command itself, on the simulated bench ECM (`sim:bench`). Each test gets a
//! home of its own (HOME and the XDG folders in a temp folder, removed after), and the confirmations are typed on
//! stdin as I would type them.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// A home of the test's own, removed when dropped.
struct Home(PathBuf);

impl Home {
    fn new(tag: &str) -> Home {
        let dir = std::env::temp_dir().join(format!(
            "icarus-bench-{tag}-{}-{:?}",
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

    /// `icarus ARGS` in this home with `typed` on stdin, no read-only variable, and ICARUS_ADAPTER as `adapter` says.
    fn icarus(&self, args: &[&str], typed: &str, adapter: Option<&str>) -> Output {
        let mut c = Command::new(env!("CARGO_BIN_EXE_icarus"));
        c.args(args)
            .env("HOME", self.path())
            .env("XDG_CONFIG_HOME", self.path().join("config"))
            .env("XDG_STATE_HOME", self.path().join("state"))
            .env("XDG_DATA_HOME", self.path().join("data"))
            .env_remove("ICARUS_ADAPTER")
            .env_remove("ICARUS_READ_ONLY")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(a) = adapter {
            c.env("ICARUS_ADAPTER", a);
        }
        let mut child = c.spawn().unwrap();
        // the command may end before reading everything typed (a refusal): what it did not read is not an error here
        let _ = child.stdin.take().unwrap().write_all(typed.as_bytes());
        child.wait_with_output().unwrap()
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

/// Every confirmation given, a 2 A limit, the label's part number, a meter's reading and the current draw.
const TYPED: &str = "yes\nyes\nyes\nyes\n2\nBENCH-LABEL-0001\n13.5\n0.35\n";

/// The default bench passes: both calibration IDs and CVNs shown, the Sub CPU recorded, the VIN masked (the donor's
/// whole VIN nowhere in the output), the codes recorded and the floor's words never needed.
#[test]
fn a_bench_check_on_the_simulated_bench_passes() {
    let h = Home::new("pass");
    let o = h.icarus(&["bench", "check", "--adapter", "sim:bench"], TYPED, None);
    let (out, err) = (text(&o.stdout), text(&o.stderr));
    assert!(o.status.success(), "{out}\n{err}");
    for want in [
        "BENCH-CAL-MAIN01",
        "BENCH-CAL-SUB01",
        "BE4C0001",
        "BE4C0002",
        "answering from 709, 7E9",
        "5TFICARUSBE******",
        "P0113 (7E8)",
        "0 rpm, 0 mph",
        "limit 2.00 A, drawing 0.35 A",
        "never cleared",
    ] {
        assert!(out.contains(want), "{want}: {out}");
    }
    assert!(
        !out.contains(icarus_obd::simecu::DONOR_VIN)
            && !err.contains(icarus_obd::simecu::DONOR_VIN)
    );
    assert!(err.contains("from no source"), "{err}");
}

/// Refused before any adapter is opened (no "connecting" said): no --adapter, ICARUS_ADAPTER alone, Bluetooth and
/// Wi-Fi; and before it too, a confirmation not typed as "yes".
#[test]
fn the_adapter_and_the_confirmations_are_judged_before_anything_is_opened() {
    let h = Home::new("refused");
    for (args, adapter, typed, said) in [
        (vec!["bench", "check"], None, TYPED, "--adapter"),
        (
            vec!["bench", "check"],
            Some("sim:bench"),
            TYPED,
            "ICARUS_ADAPTER",
        ),
        (
            vec!["bench", "check", "--adapter", "bt:AA:BB:CC:DD:EE:FF"],
            None,
            TYPED,
            "Bluetooth and Wi-Fi",
        ),
        (
            vec!["bench", "check", "--adapter", "tcp:192.168.0.10:35000"],
            None,
            TYPED,
            "Bluetooth and Wi-Fi",
        ),
        (
            vec!["bench", "check", "--adapter", "sim:bench"],
            None,
            "yes\nno\n",
            "not \"yes\"",
        ),
        (
            vec!["bench", "check", "--adapter", "sim:bench"],
            None,
            "",
            "no answer",
        ),
    ] {
        let o = h.icarus(&args, typed, adapter);
        let err = text(&o.stderr);
        assert!(!o.status.success(), "{args:?}");
        assert!(err.contains(said), "{args:?}: {err}");
        assert!(!err.contains("connecting"), "{args:?}: {err}");
    }
}

/// The vehicle variant: the check ends with "this is a vehicle, not a bench".
#[test]
fn a_vehicle_is_not_a_bench() {
    let h = Home::new("vehicle");
    let o = h.icarus(
        &["bench", "check", "--adapter", "sim:bench:vehicle"],
        TYPED,
        None,
    );
    assert!(!o.status.success());
    assert!(text(&o.stderr).contains("this is a vehicle, not a bench"));
}

/// A supply out of its window ends the check.
#[test]
fn a_supply_out_of_its_window_ends_the_check() {
    let h = Home::new("high");
    let o = h.icarus(
        &["bench", "check", "--adapter", "sim:bench:volts=high"],
        TYPED,
        None,
    );
    assert!(!o.status.success());
    assert!(text(&o.stderr).contains("outside 12.5-14.5 V"));
}
