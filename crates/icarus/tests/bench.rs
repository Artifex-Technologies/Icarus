//! ICA-193 and ICA-194: `icarus bench` and `--bench LABEL` through the command itself, on the simulated bench ECM
//! (`sim:bench`). Each test gets a home of its own (HOME and the XDG folders in a temp folder, removed after), so what a
//! run leaves there can be looked at whole, and the confirmations are typed on stdin as I would type them.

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

    /// `icarus ARGS` that must succeed; its stdout.
    fn ok(&self, args: &[&str], typed: &str) -> String {
        let o = self.icarus(args, typed, None);
        assert!(
            o.status.success(),
            "{args:?}: {}\n{}",
            text(&o.stdout),
            text(&o.stderr)
        );
        text(&o.stdout)
    }

    /// Every file and folder in this home, as paths from it, sorted.
    fn tree(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut todo = vec![self.0.clone()];
        while let Some(d) = todo.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                let p = e.path();
                out.push(
                    p.strip_prefix(&self.0)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned(),
                );
                if p.is_dir() {
                    todo.push(p);
                }
            }
        }
        out.sort();
        out
    }

    /// The files in this home whose path from it starts with `prefix`.
    fn files_under(&self, prefix: &str) -> Vec<String> {
        self.tree()
            .into_iter()
            .filter(|p| p.starts_with(prefix) && self.0.join(p).is_file())
            .collect()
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

const LABEL: &str = "spare-ecm-1";
const DONOR_VIN: &str = icarus_obd::simecu::DONOR_VIN;

/// The default bench passes: both calibration IDs and CVNs shown, the Sub CPU recorded, the VIN masked (the donor's
/// whole VIN nowhere in the output), the codes recorded. ICA-194: one baseline is kept under the label, sealed with
/// its SHA-256, Vehicles/ is never made, and the action log has one "bench-baseline" line with no VIN in it.
#[test]
fn a_bench_check_keeps_one_sealed_baseline_and_no_vehicle() {
    let h = Home::new("pass");
    let o = h.icarus(
        &["bench", "check", LABEL, "--adapter", "sim:bench"],
        TYPED,
        None,
    );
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
        "Baseline kept:",
    ] {
        assert!(out.contains(want), "{want}: {out}");
    }
    assert!(!out.contains(DONOR_VIN) && !err.contains(DONOR_VIN));
    assert!(err.contains("from no source"), "{err}");
    let tree = h.tree();
    assert!(!tree.iter().any(|p| p.contains("Vehicles")), "{tree:#?}");
    let kept = h.files_under("Documents/Icarus/Bench/");
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert!(kept[0].starts_with(&format!("Documents/Icarus/Bench/{LABEL}/baseline-")));
    let body = std::fs::read_to_string(h.path().join(&kept[0])).unwrap();
    icarus_obd::bench::unseal(&body).unwrap();
    assert!(!body.contains(DONOR_VIN));
    let log = std::fs::read_to_string(h.path().join("state/icarus/actions.log")).unwrap();
    let lines: Vec<&str> = log
        .lines()
        .filter(|l| l.contains("bench-baseline"))
        .collect();
    assert_eq!(lines.len(), 1, "{log}");
    assert!(lines[0].contains(icarus_obd::bench::BASELINE_LOG) && lines[0].contains(LABEL));
    assert!(
        !log.contains(DONOR_VIN) && !log.contains("5TFICARUSBE"),
        "{log}"
    );
}

/// Refused before any adapter is opened (no "connecting" said, nothing kept): no --adapter, ICARUS_ADAPTER alone,
/// Bluetooth and Wi-Fi, a label that could leave the Bench folder, no label; and before it too, a confirmation not
/// typed as "yes".
#[test]
fn the_label_adapter_and_confirmations_are_judged_before_anything_is_opened() {
    let h = Home::new("refused");
    let check = |rest: &[&'static str]| {
        let mut v = vec!["bench", "check"];
        v.extend(rest);
        v
    };
    for (args, adapter, typed, said) in [
        (check(&[LABEL]), None, TYPED, "--adapter"),
        (check(&[LABEL]), Some("sim:bench"), TYPED, "ICARUS_ADAPTER"),
        (
            check(&[LABEL, "--adapter", "bt:AA:BB:CC:DD:EE:FF"]),
            None,
            TYPED,
            "Bluetooth and Wi-Fi",
        ),
        (
            check(&[LABEL, "--adapter", "tcp:192.168.0.10:35000"]),
            None,
            TYPED,
            "Bluetooth and Wi-Fi",
        ),
        (
            check(&["../escape", "--adapter", "sim:bench"]),
            None,
            TYPED,
            "not a bench label",
        ),
        (
            check(&["a/b", "--adapter", "sim:bench"]),
            None,
            TYPED,
            "not a bench label",
        ),
        (check(&["--adapter", "sim:bench"]), None, TYPED, "usage"),
        (
            check(&[LABEL, "--adapter", "sim:bench"]),
            None,
            "yes\nno\n",
            "not \"yes\"",
        ),
        (
            check(&[LABEL, "--adapter", "sim:bench"]),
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
    assert!(
        !h.tree()
            .iter()
            .any(|p| p.contains("Bench") || p.contains("escape")),
        "{:#?}",
        h.tree()
    );
}

/// The vehicle variant ends with "this is a vehicle, not a bench", and a supply out of its window ends the check:
/// neither keeps a baseline.
#[test]
fn a_vehicle_or_a_bad_supply_keeps_no_baseline() {
    let h = Home::new("fails");
    for (adapter, said) in [
        ("sim:bench:vehicle", "this is a vehicle, not a bench"),
        ("sim:bench:volts=high", "outside 12.5-14.5 V"),
    ] {
        let o = h.icarus(
            &["bench", "check", LABEL, "--adapter", adapter],
            TYPED,
            None,
        );
        assert!(!o.status.success());
        assert!(text(&o.stderr).contains(said), "{adapter}");
    }
    assert!(h.files_under("Documents/Icarus/Bench/").is_empty());
}

/// ICA-194: two checks of one ECM, the second with fewer codes: `bench list` shows both, sealed; `bench compare`
/// (the first by its file, the second by the label, its newest) says the calibrations are the same and lists the
/// codes removed.
#[test]
fn list_and_compare_two_baselines() {
    let h = Home::new("compare");
    h.ok(&["bench", "check", LABEL, "--adapter", "sim:bench"], TYPED);
    h.ok(
        &[
            "bench",
            "check",
            LABEL,
            "--adapter",
            "sim:bench:codes=B2799+P0118",
        ],
        TYPED,
    );
    let kept = h.files_under("Documents/Icarus/Bench/");
    assert_eq!(kept.len(), 2);
    let list = h.ok(&["bench", "list"], "");
    assert_eq!(list.matches("sealed").count(), 2, "{list}");
    assert!(
        list.contains("7E8 BENCH-CAL-MAIN01, 7E9 BENCH-CAL-SUB01"),
        "{list}"
    );
    let first = h.path().join(
        kept.iter()
            .min_by_key(|k| k.trim_end_matches(".toml").to_string())
            .unwrap(),
    );
    let out = h.ok(&["bench", "compare", first.to_str().unwrap(), LABEL], "");
    assert!(out.contains("7E8: calibration and CVN the same"), "{out}");
    assert!(
        out.contains("Codes removed: P0113 (7E8) stored, P0335 (7E8) stored"),
        "{out}"
    );
    assert!(out.contains("Codes added: none"), "{out}");
    assert!(!out.contains("reprogrammed"), "{out}");
}

/// ICA-194: a bench session (`--bench LABEL`) against the bench ECM with its donor VIN: obd info, codes, scan and
/// module each write what they printed under Bench/LABEL and nothing under Vehicles/; the session is read-only
/// (ICA-192's floor: obd clear refused before the adapter opens), and --bench goes with obd commands only, with a
/// label that is one.
#[test]
fn a_bench_session_writes_under_its_label_never_vehicles() {
    let h = Home::new("session");
    for cmd in [
        vec!["obd", "info"],
        vec!["obd", "codes"],
        vec!["obd", "scan"],
        vec!["obd", "module", "7E0"],
    ] {
        let mut args = cmd.clone();
        args.extend(["--adapter", "sim:bench", "--bench", LABEL]);
        let o = h.icarus(&args, "", None);
        let err = text(&o.stderr);
        assert!(o.status.success(), "{cmd:?}: {err}");
        assert!(err.contains("Bench session: kept in"), "{cmd:?}: {err}");
        let kept = h.files_under(&format!("Documents/Icarus/Bench/{LABEL}/{}-", cmd[1]));
        assert_eq!(kept.len(), 1, "{cmd:?}: {:#?}", h.tree());
    }
    let info = h.files_under(&format!("Documents/Icarus/Bench/{LABEL}/info-"));
    let info = std::fs::read_to_string(h.path().join(&info[0])).unwrap();
    assert!(
        info.contains("BENCH-CAL-SUB01") && info.contains("a bench session"),
        "{info}"
    );
    assert!(
        !h.tree().iter().any(|p| p.contains("Vehicles")),
        "{:#?}",
        h.tree()
    );
    let o = h.icarus(
        &["obd", "clear", "--adapter", "sim:bench", "--bench", LABEL],
        "",
        None,
    );
    let err = text(&o.stderr);
    assert!(
        !o.status.success() && err.contains("session read-only"),
        "{err}"
    );
    assert!(!err.contains("connecting"), "{err}");
    for (args, said) in [
        (vec!["vin", DONOR_VIN, "--bench", LABEL], "obd command"),
        (
            vec!["obd", "info", "--adapter", "sim:bench", "--bench"],
            "needs",
        ),
        (
            vec!["obd", "info", "--adapter", "sim:bench", "--bench", ".."],
            "not a bench label",
        ),
    ] {
        let o = h.icarus(&args, "", None);
        assert!(!o.status.success(), "{args:?}");
        assert!(
            text(&o.stderr).contains(said),
            "{args:?}: {}",
            text(&o.stderr)
        );
    }
}

/// ICA-194: on the simulated vehicle, whose answers are kept by its VIN in Icarus's state folder (its code history and
/// record), a bench session keeps none of them: the same commands without --bench do.
#[test]
fn a_bench_session_keeps_nothing_by_vin_where_a_plain_run_does() {
    let kept_by_vin = |h: &Home| {
        h.tree()
            .into_iter()
            .filter(|p| p.starts_with("state/icarus/sim/") || p.contains("Vehicles"))
            .collect::<Vec<_>>()
    };
    let plain = Home::new("plain");
    plain.ok(&["obd", "codes", "--adapter", "sim"], "");
    plain.ok(&["obd", "module", "7E0", "--adapter", "sim"], "");
    let before = kept_by_vin(&plain);
    assert!(
        before.iter().any(|p| p.ends_with("codes-history.tsv"))
            && before.iter().any(|p| p.ends_with("record.json")),
        "{before:#?}"
    );
    let bench = Home::new("bench-sim");
    bench.ok(&["obd", "codes", "--adapter", "sim", "--bench", LABEL], "");
    bench.ok(
        &["obd", "module", "7E0", "--adapter", "sim", "--bench", LABEL],
        "",
    );
    assert!(kept_by_vin(&bench).is_empty(), "{:#?}", bench.tree());
    assert_eq!(
        bench
            .files_under(&format!("Documents/Icarus/Bench/{LABEL}/"))
            .len(),
        2
    );
}

/// ICA-194 review: a bench session keeps no VIN whole. After obd info, codes, scan, module and report in one, against
/// the bench ECM with its donor VIN, nothing they printed and no file under Bench/LABEL holds that VIN (the report kept
/// there too), only its masked form; and obd codes offers a garage entry only for a VIN that names a vehicle: the
/// simulated vehicle's, never the bench's donor VIN.
#[test]
fn a_bench_session_keeps_no_vin_whole() {
    let h = Home::new("masked");
    for cmd in [
        vec!["obd", "info"],
        vec!["obd", "codes"],
        vec!["obd", "scan"],
        vec!["obd", "module", "7E0"],
        vec!["obd", "report"],
    ] {
        let mut args = cmd.clone();
        args.extend(["--adapter", "sim:bench", "--bench", LABEL]);
        let o = h.icarus(&args, "", None);
        let (out, err) = (text(&o.stdout), text(&o.stderr));
        assert!(o.status.success(), "{cmd:?}: {err}");
        assert!(
            !out.contains(DONOR_VIN) && !err.contains(DONOR_VIN),
            "{cmd:?}: {out}\n{err}"
        );
    }
    let files = h.files_under(&format!("Documents/Icarus/Bench/{LABEL}/"));
    assert!(files.iter().any(|f| f.contains("/report-")), "{files:#?}");
    let mut masked = 0;
    for f in &files {
        let body = std::fs::read_to_string(h.path().join(f)).unwrap();
        assert!(!body.contains(DONOR_VIN), "{f}: {body}");
        masked += body.matches("5TFICARUSBE******").count();
    }
    assert!(masked >= 3, "the VIN is there, masked: {masked}");
    let bench = h.ok(&["obd", "codes", "--adapter", "sim:bench"], "");
    assert!(!bench.contains("icarus garage"), "{bench}");
    let sim = h.ok(&["obd", "codes", "--adapter", "sim"], "");
    assert!(sim.contains("icarus garage"), "{sim}");
}
