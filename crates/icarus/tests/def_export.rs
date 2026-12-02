//! ICA-148 through the command itself: `icarus def export`, in a home of the test's own (HOME and the XDG folders in a
//! temp folder, removed after), so nothing of the real home is read or written. The A2L is written for this test.

use std::path::{Path, PathBuf};
use std::process::Command;

struct Home(PathBuf);

impl Home {
    fn new(tag: &str) -> Home {
        let dir = std::env::temp_dir().join(format!(
            "icarus-def-export-{tag}-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("defs")).unwrap();
        Home(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn run(&self, args: &[&str]) -> (bool, String, String) {
        let o = Command::new(env!("CARGO_BIN_EXE_icarus"))
            .args(args)
            .current_dir(self.path().join("defs"))
            .env("HOME", self.path())
            .env("XDG_CONFIG_HOME", self.path().join("config"))
            .env("XDG_STATE_HOME", self.path().join("state"))
            .env("XDG_DATA_HOME", self.path().join("data"))
            .env_remove("ICARUS_ADAPTER")
            .env_remove("ICARUS_READ_ONLY")
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        (
            o.status.success(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// One map, one value, and a value whose conversion Icarus does not read (a verbal table).
const A2L: &str = r#"/* Written by hand for Icarus's tests */
ASAP2_VERSION 1 61
/begin PROJECT Test "Test ECU"
  /begin MODULE Engine ""
    /begin MOD_COMMON "" BYTE_ORDER MSB_LAST /end MOD_COMMON
    /begin COMPU_METHOD CM_deg "angle" LINEAR "%5.1" "deg" COEFFS_LINEAR 0.5 -10 /end COMPU_METHOD
    /begin COMPU_METHOD CM_states "states" TAB_VERB "%3.0" "" COMPU_TAB_REF VT /end COMPU_METHOD
    /begin RECORD_LAYOUT RL_u8 FNC_VALUES 1 UBYTE ROW_DIR DIRECT /end RECORD_LAYOUT
    /begin CHARACTERISTIC Spark "spark" VAL_BLK 0x10 RL_u8 0 CM_deg -20 50 MATRIX_DIM 2 2 /end CHARACTERISTIC
    /begin CHARACTERISTIC Limit "limit" VALUE 0x20 RL_u8 0 CM_deg -20 50 /end CHARACTERISTIC
    /begin CHARACTERISTIC Mode "mode" VALUE 0x21 RL_u8 0 CM_states 0 3 /end CHARACTERISTIC
  /end MODULE
/end PROJECT
"#;

/// ICA-148: `def export` writes an A2L as an XDF that `def` reads, never over the definition read, and not while
/// elements Icarus did not read would be missing from it unless --partial says so.
#[test]
fn def_export_writes_an_xdf_and_refuses_what_it_would_lose() {
    let home = Home::new("a2l");
    let defs = home.path().join("defs");
    std::fs::write(defs.join("test.a2l"), A2L).unwrap();

    // "Mode" was not read: refused, nothing written
    let (ok, out, err) = home.run(&["def", "export", "test.a2l", "--xdf", "test.xdf"]);
    assert!(!ok, "{out}{err}");
    assert!(
        err.contains("1 element(s) of test.a2l were not read by Icarus") && err.contains("Mode:"),
        "{err}"
    );
    assert!(err.contains("--partial"), "{err}");
    assert!(!defs.join("test.xdf").exists());

    let (ok, out, err) = home.run(&[
        "def",
        "export",
        "test.a2l",
        "--xdf",
        "test.xdf",
        "--partial",
    ]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("Wrote test.xdf: 2 element(s)"), "{out}");
    assert!(err.contains("without 1 element(s)"), "{err}");
    let xdf = std::fs::read_to_string(defs.join("test.xdf")).unwrap();
    assert!(xdf.contains("<XDFFORMAT version=\"1.70\">"), "{xdf}");
    let (ok, out, err) = home.run(&["def", "test.xdf"]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("1 maps, 0 curves, 1 values"), "{out}");

    // never over the definition read, however its name is written
    for same in ["test.xdf", "./test.xdf", "../defs/test.xdf"] {
        let (ok, _, err) = home.run(&["def", "export", "test.xdf", "--xdf", same]);
        assert!(!ok);
        assert!(err.contains("is the definition being read"), "{err}");
    }
    assert_eq!(std::fs::read_to_string(defs.join("test.xdf")).unwrap(), xdf);

    // an XDF exported again is the same text
    let (ok, out, err) = home.run(&["def", "export", "test.xdf", "--xdf", "again.xdf"]);
    assert!(ok, "{out}{err}");
    assert_eq!(
        std::fs::read_to_string(defs.join("again.xdf")).unwrap(),
        xdf
    );
    let mut names: Vec<String> = std::fs::read_dir(&defs)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(
        names,
        ["again.xdf", "test.a2l", "test.xdf"],
        "nothing else left"
    );

    let (ok, _, err) = home.run(&["def", "export", "test.a2l"]);
    assert!(!ok);
    assert!(err.contains("usage: icarus def export"), "{err}");
}

/// An EcuFlash base and a ROM on it, written for this test.
const ECUFLASH_BASE: &str = r#"<!-- Written by hand for Icarus's tests -->
<rom>
  <romid><xmlid>TESTBASE</xmlid></romid>
  <scaling name="RPM" units="rpm" toexpr="x/4" frexpr="x*4" format="%.0f" storagetype="uint16" endian="big" />
  <scaling name="Load" units="%" toexpr="x/2" frexpr="x*2" format="%.1f" storagetype="uint8" />
  <scaling name="Timing" units="degrees" toexpr="x*.5" frexpr="x/.5" format="%.1f" storagetype="int8" />
  <table name="Rev Limit" category="Limits" type="1D" scaling="RPM" />
  <table name="Base Timing" category="Ignition" type="3D" scaling="Timing">
    <table name="Engine Load" type="X Axis" elements="3" scaling="Load" />
    <table name="Engine Speed" type="Y Axis" elements="2" scaling="RPM" />
  </table>
</rom>"#;

const ECUFLASH_ROM: &str = r#"<!-- Written by hand for Icarus's tests -->
<rom>
  <romid><xmlid>TESTROM1</xmlid><internalidaddress>1f0</internalidaddress><filesize>1kb</filesize></romid>
  <include>TESTBASE</include>
  <table name="Rev Limit" address="10" />
  <table name="Base Timing" address="40">
    <table name="X" address="50" />
    <table name="Y" address="54" />
  </table>
</rom>"#;

/// ICA-147 through the command: `show` and `set` read an EcuFlash definition by its path (its base from the same
/// folder), a map whose order of values is not yet checked is refused for edits with the check named, and `def
/// export` writes it as an XDF that shows the same.
#[test]
fn show_set_and_export_read_an_ecuflash_definition() {
    let home = Home::new("ecuflash");
    let defs = home.path().join("defs");
    std::fs::write(defs.join("TESTBASE.xml"), ECUFLASH_BASE).unwrap();
    std::fs::write(defs.join("TESTROM1.xml"), ECUFLASH_ROM).unwrap();
    let mut img = vec![0u8; 1024];
    img[0x10..0x12].copy_from_slice(&28000u16.to_be_bytes());
    img[0x40..0x46].copy_from_slice(&[10, 20, 30, 40, 50, 0xF0]);
    img[0x50..0x53].copy_from_slice(&[40, 100, 160]);
    img[0x54..0x56].copy_from_slice(&3200u16.to_be_bytes());
    img[0x56..0x58].copy_from_slice(&16000u16.to_be_bytes());
    std::fs::write(defs.join("image.bin"), &img).unwrap();

    let (ok, shown, err) = home.run(&["show", "image.bin", "TESTROM1.xml", "Base Timing"]);
    assert!(ok, "{shown}{err}");
    assert!(shown.contains("values in degrees"), "{shown}");
    for row in [
        ["800", "5.0", "10.0", "15.0"],
        ["4000", "20.0", "25.0", "-8.0"],
    ] {
        let line = shown
            .lines()
            .find(|l| l.split_whitespace().next() == Some(row[0]))
            .unwrap_or_else(|| panic!("{shown}"));
        assert_eq!(line.split_whitespace().collect::<Vec<_>>(), row, "{shown}");
    }
    let (ok, out, err) = home.run(&[
        "set",
        "image.bin",
        "TESTROM1.xml",
        "Base Timing",
        "6",
        "--row",
        "0",
        "--col",
        "0",
        "--out",
        "new.bin",
    ]);
    assert!(!ok, "{out}");
    assert!(err.contains("check ICA-147 is open"), "{err}");
    let (ok, out, err) = home.run(&[
        "set",
        "image.bin",
        "TESTROM1.xml",
        "Rev Limit",
        "7200",
        "--out",
        "new.bin",
    ]);
    assert!(ok, "{out}{err}");
    assert_eq!(
        &std::fs::read(defs.join("new.bin")).unwrap()[0x10..0x12],
        &28800u16.to_be_bytes()
    );

    let (ok, out, err) = home.run(&["def", "export", "TESTROM1.xml", "--xdf", "TESTROM1.xdf"]);
    assert!(ok, "{out}{err}");
    let (ok, again, err) = home.run(&["show", "image.bin", "TESTROM1.xdf", "Base Timing"]);
    assert!(ok, "{again}{err}");
    assert_eq!(again, shown, "the XDF shows the same");
}
