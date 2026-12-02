//! ICA-188: `icarus obd live`, `codes` and `info` read the simulated vehicle on OBD over UDS (`sim:j1979-2`, SAE
//! J1979-2), and read the simulated vehicle on OBD-II's own services (`sim`) as before. The commands that read OBD-II's
//! services alone (a report, `icarus mcp`'s vehicle_check) do not connect to such a vehicle, so they never take its
//! silence for "no codes", and say which commands read it. Each run gets a home of its own (HOME and the XDG folders in
//! a temp folder, removed after), so nothing of the real home is read or written.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// `icarus ARGS` run in a home of its own, with `stdin` given and `env` added: (whether it succeeded, what it printed,
/// what it said on stderr).
fn run(args: &[&str], env: &[(&str, &str)], stdin: &str) -> (bool, String, String) {
    let home: PathBuf = std::env::temp_dir().join(format!(
        "icarus-j1979-2-{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    std::fs::create_dir_all(&home).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_icarus"))
        .args(args)
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_STATE_HOME", home.join("state"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("ICARUS_UNITS", "metric")
        .env_remove("ICARUS_ADAPTER")
        .env_remove("ICARUS_READ_ONLY")
        .envs(env.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    let o = child.wait_with_output().unwrap();
    let _ = std::fs::remove_dir_all(&home);
    (
        o.status.success(),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

/// What `icarus ARGS` printed; it must succeed.
fn icarus(args: &[&str]) -> String {
    let (ok, out, err) = run(args, &[], "");
    assert!(ok, "{args:?}: {out}{err}");
    out
}

/// The line `connect` says where OBD-II's search found nothing and OBD on UDS was not tried.
const HINT: &str = "a newer vehicle on OBD over UDS answers `icarus obd info` / `codes` / `live`";

/// Live values as 22 F4xx, by service 01's formulas: engine speed and coolant in each row.
#[test]
fn live_values_of_a_vehicle_on_obd_over_uds() {
    let t = icarus(&[
        "obd",
        "live",
        "--adapter",
        "sim:j1979-2",
        "--count",
        "2",
        "--every",
        "0",
        "0C",
        "05",
    ]);
    let rows: Vec<&str> = t.lines().filter(|l| !l.starts_with("time_s")).collect();
    assert_eq!(rows.len(), 2, "{t}");
    for row in rows {
        let cells: Vec<&str> = row.split(", ").collect();
        assert_eq!(cells.len(), 3, "{row}");
        assert!(
            cells[1].parse::<f64>().unwrap() > 500.0,
            "engine speed: {row}"
        );
        assert_eq!(cells[2], "88.00", "coolant: {row}");
    }
}

/// Codes by service 19: the stored code, the pending one with its failure type, the permanent one; no freeze frame.
#[test]
fn codes_of_a_vehicle_on_obd_over_uds() {
    let t = icarus(&["obd", "codes", "--adapter", "sim:j1979-2"]);
    let part = |from: &str, to: &str| {
        t.split(from)
            .nth(1)
            .and_then(|r| r.split(to).next())
            .unwrap_or_else(|| panic!("no {from:?} in\n{t}"))
            .to_string()
    };
    assert!(
        part("Stored (confirmed):", "Pending").contains("P0171"),
        "{t}"
    );
    assert!(
        part("Pending (seen once):", "Permanent").contains("P0128 (failure type 1C)"),
        "{t}"
    );
    assert!(part("Permanent:", "\n\n").contains("P0171"), "{t}");
    assert!(!t.contains("Freeze frame"), "{t}");
}

/// The modules' information by 22 F8xx, the light and readiness by group; the light is said for each module found,
/// one with no readiness group (the transmission) included.
#[test]
fn info_of_a_vehicle_on_obd_over_uds() {
    let t = icarus(&["obd", "info", "--adapter", "sim:j1979-2"]);
    for want in [
        "OBD:       on UDS (SAE J1979-2)",
        "VIN:       5TFICARUSSIM00001",
        "  7E8  engine (ECM/PCM): ECM-EngineControl",
        "        calibration: ICARUS-SIM-CAL01",
        "        verification number (CVN): 1CA50F3E",
        "  7E9  transmission (TCM): TCM-TransmisCtrl",
        "engine (ECM/PCM) (7E8):\n  check-engine light asked for by 1 code(s), 1 confirmed code(s)",
        "  catalyst                     not yet run since codes were cleared; this drive cycle: not complete yet",
        "  evaporative system           not yet run since codes were cleared; this drive cycle: not complete yet",
        "  oxygen sensor                complete; this drive cycle: complete",
        "transmission (TCM) (7E9):\n  check-engine light not asked for, 0 confirmed code(s)",
    ] {
        assert!(t.contains(want), "missing {want:?} in\n{t}");
    }
    assert!(!t.contains("secondary air"), "{t}");
}

/// The simulated vehicle that answers 01 00 is read as before: OBD-II's own services, nothing of J1979-2.
#[test]
fn a_vehicle_on_obd_iis_own_services_is_read_as_before() {
    let t = icarus(&["obd", "info", "--adapter", "sim"]);
    assert!(
        t.contains("check-engine light ON, 1 confirmed code(s)")
            && t.contains("info types (service 09)"),
        "{t}"
    );
    assert!(!t.contains("J1979-2"), "{t}");
    let t = icarus(&["obd", "codes", "--adapter", "sim"]);
    assert!(t.contains("P0171") && t.contains("Freeze frame"), "{t}");
    assert!(!t.contains("failure type"), "{t}");
}

/// ICA-188 review: a report reads OBD-II's services alone, so on a vehicle on OBD over UDS it does not connect, saves
/// no report saying "no codes", and says which commands read such a vehicle.
#[test]
fn a_report_does_not_take_a_vehicle_on_obd_over_uds_for_one_with_no_codes() {
    let (ok, out, err) = run(&["obd", "report", "--adapter", "sim:j1979-2"], &[], "");
    assert!(!ok, "{out}{err}");
    assert!(!out.contains("Report saved"), "{out}");
    assert!(err.contains(HINT), "{err}");
}

/// ICA-188 review: `icarus mcp`'s vehicle_check on a vehicle on OBD over UDS is an error that names the commands that
/// read it, never a check with no codes.
#[test]
fn vehicle_check_does_not_take_a_vehicle_on_obd_over_uds_for_one_with_no_codes() {
    let ask = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"vehicle_check\",\
               \"arguments\":{}}}\n";
    let (ok, out, err) = run(&["mcp"], &[("ICARUS_ADAPTER", "sim:j1979-2")], ask);
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("\"isError\":true") && out.contains("a newer vehicle on OBD over UDS answers"),
        "{out}"
    );
    assert!(
        !out.contains("no trouble codes") && !out.contains("Stored"),
        "{out}"
    );
}
