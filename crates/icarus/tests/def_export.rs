//! ICA-148 through the command itself: `icarus def export`, in a home of the test's own (HOME and the XDG folders in a
//! temp folder, removed after), so nothing of the real home is read or written. The A2L is written for this test.

use std::path::Path;
use std::process::Command;

struct Home(icarus_obd::TestDir);

impl Home {
    fn new(tag: &str) -> Home {
        let dir = icarus_obd::TestDir::new(&format!("def-export-{tag}"));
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

/// A map and a value, as a TunerPro definition written for this test.
const XDF: &str = r#"<!-- Written by hand for Icarus's tests -->
<XDFFORMAT version="1.70">
  <XDFHEADER><deftitle>Test ECU</deftitle></XDFHEADER>
  <XDFTABLE uniqueid="0x1">
    <title>Spark</title>
    <XDFAXIS id="x"><indexcount>2</indexcount></XDFAXIS>
    <XDFAXIS id="y"><indexcount>2</indexcount></XDFAXIS>
    <XDFAXIS id="z">
      <EMBEDDEDDATA mmedaddress="0x10" mmedelementsizebits="8" mmedrowcount="2" mmedcolcount="2" />
      <MATH equation="0.5*X-10"><VAR id="X" /></MATH>
    </XDFAXIS>
  </XDFTABLE>
  <XDFCONSTANT uniqueid="0x2">
    <title>Limit</title>
    <EMBEDDEDDATA mmedaddress="0x20" mmedelementsizebits="8" />
  </XDFCONSTANT>
</XDFFORMAT>"#;

/// ICA-148 and its review: `def export` writes an XDF that `def` reads; never over the definition read, a symbolic
/// link, or another file without --force; and not while elements would be missing from it unless --partial says so,
/// those resting on an open check never written (every element of an A2L rests on ICA-55, so nothing is).
#[test]
fn def_export_writes_an_xdf_and_refuses_what_it_would_lose() {
    let home = Home::new("a2l");
    let defs = home.path().join("defs");
    std::fs::write(defs.join("test.a2l"), A2L).unwrap();

    // "Mode" was not read, and "Spark" and "Limit" rest on ICA-55: refused, nothing written
    let (ok, out, err) = home.run(&["def", "export", "test.a2l", "--xdf", "out.xdf"]);
    assert!(!ok, "{out}{err}");
    assert!(
        err.contains("3 element(s) of test.a2l would be missing from out.xdf")
            && err.contains("Mode:")
            && err.contains("(not read by Icarus)")
            && err.contains("Spark: it is not edited in Icarus while check ICA-55 is open")
            && err.contains("Limit: it is not edited in Icarus while check ICA-55 is open"),
        "{err}"
    );
    assert!(err.contains("--partial"), "{err}");
    let (ok, _, err) = home.run(&["def", "export", "test.a2l", "--xdf", "out.xdf", "--partial"]);
    assert!(!ok);
    assert!(
        err.contains("every element of test.a2l would be missing"),
        "{err}"
    );
    assert!(!defs.join("out.xdf").exists());

    std::fs::write(defs.join("test.xdf"), XDF).unwrap();
    let (ok, out, err) = home.run(&["def", "export", "test.xdf", "--xdf", "out.xdf"]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("Wrote out.xdf: 2 element(s)"), "{out}");
    let xdf = std::fs::read_to_string(defs.join("out.xdf")).unwrap();
    assert!(xdf.contains("<XDFFORMAT version=\"1.70\">"), "{xdf}");
    let (ok, out, err) = home.run(&["def", "out.xdf"]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("1 maps, 0 curves, 1 values"), "{out}");

    // never over the definition read, however its name is written, --force or not
    for same in ["out.xdf", "./out.xdf", "../defs/out.xdf"] {
        let (ok, _, err) = home.run(&["def", "export", "out.xdf", "--xdf", same, "--force"]);
        assert!(!ok);
        assert!(err.contains("is the definition being read"), "{err}");
    }
    // another file only with --force; a symbolic link never
    let (ok, _, err) = home.run(&["def", "export", "test.xdf", "--xdf", "out.xdf"]);
    assert!(!ok);
    assert!(err.contains("is already there: pass --force"), "{err}");
    // (Windows lets only an administrator make one)
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("elsewhere.xdf", defs.join("link.xdf")).unwrap();
        let (ok, _, err) = home.run(&["def", "export", "test.xdf", "--xdf", "link.xdf", "--force"]);
        assert!(!ok);
        assert!(err.contains("is a symbolic link"), "{err}");
        std::fs::remove_file(defs.join("link.xdf")).unwrap();
    }
    std::fs::write(defs.join("out.xdf"), "an older export").unwrap();
    let (ok, out, err) = home.run(&["def", "export", "test.xdf", "--xdf", "out.xdf", "--force"]);
    assert!(ok, "{out}{err}");
    assert_eq!(std::fs::read_to_string(defs.join("out.xdf")).unwrap(), xdf);

    // an XDF exported again is the same text
    let (ok, out, err) = home.run(&["def", "export", "out.xdf", "--xdf", "again.xdf"]);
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
        ["again.xdf", "out.xdf", "test.a2l", "test.xdf"],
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
/// export` never writes that map (ICA-148's review): --partial writes the rest, which shows the same.
#[test]
fn show_set_and_export_read_an_ecuflash_definition() {
    let home = Home::new("ecuflash");
    let defs = home.path().join("defs");
    // the base under another name, the definition by a bare file name: the base is found in the current folder by
    // its romid (ICA-147's review: a bare name had looked in no folder)
    std::fs::write(defs.join("bases.xml"), ECUFLASH_BASE).unwrap();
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

    // the map resting on ICA-147 is never written; --partial writes the rest, naming it
    let (ok, out, err) = home.run(&["def", "export", "TESTROM1.xml", "--xdf", "TESTROM1.xdf"]);
    assert!(!ok, "{out}");
    assert!(
        err.contains("Base Timing: it is not edited in Icarus while check ICA-147 is open"),
        "{err}"
    );
    assert!(!defs.join("TESTROM1.xdf").exists());
    let (ok, out, err) = home.run(&[
        "def",
        "export",
        "TESTROM1.xml",
        "--xdf",
        "TESTROM1.xdf",
        "--partial",
    ]);
    assert!(ok, "{out}{err}");
    assert!(out.contains("Wrote TESTROM1.xdf: 1 element(s)"), "{out}");
    assert!(err.contains("Base Timing: it is not edited"), "{err}");
    let (ok, _, _) = home.run(&["show", "image.bin", "TESTROM1.xdf", "Base Timing"]);
    assert!(!ok, "not in the XDF");
    let (ok, rev, err) = home.run(&["show", "image.bin", "TESTROM1.xml", "Rev Limit"]);
    assert!(ok, "{rev}{err}");
    let (ok, again, err) = home.run(&["show", "image.bin", "TESTROM1.xdf", "Rev Limit"]);
    assert!(ok, "{again}{err}");
    assert_eq!(again, rev, "the XDF shows the same");

    // never over the base the definition was built from, --force or not
    let (ok, _, err) = home.run(&[
        "def",
        "export",
        "TESTROM1.xml",
        "--xdf",
        "bases.xml",
        "--partial",
        "--force",
    ]);
    assert!(!ok);
    assert!(err.contains("a file the definition is built from"), "{err}");
    assert_eq!(
        std::fs::read_to_string(defs.join("bases.xml")).unwrap(),
        ECUFLASH_BASE
    );
}

/// ICA-285 through the command: a WinOLS map list is read by `def` and `show`, and a value of it is not set while the
/// check of its order (ICA-311) is open.
#[test]
fn a_winols_map_list_is_shown_and_not_edited() {
    let dir = icarus_obd::TestDir::new("winols");
    let (list, image) = (dir.join("maps.csv"), dir.join("image.bin"));
    std::fs::write(
        &list,
        "Name;Typ;DataOrg;Spalten;Zeilen;Feldwerte.Faktor;Feldwerte.StartAddr\nMade-up curve;eEindim;eByte;3;1;0,5;4\n",
    )
    .unwrap();
    std::fs::write(&image, [0u8, 0, 0, 0, 20, 40, 60, 0]).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_icarus"))
            .args(args)
            .env("HOME", &*dir)
            .output()
            .unwrap()
    };
    let (list, image) = (list.to_str().unwrap(), image.to_str().unwrap());
    let shown = run(&["show", image, list, "Made-up curve"]);
    let text = String::from_utf8_lossy(&shown.stdout).into_owned();
    assert!(shown.status.success() && text.contains("30"), "{text}");
    let before = std::fs::read(image).unwrap();
    let out = dir.join("out.bin");
    let set = run(&[
        "set",
        image,
        list,
        "Made-up curve",
        "12",
        "--row",
        "0",
        "--col",
        "0",
        "--out",
        out.to_str().unwrap(),
    ]);
    let err = String::from_utf8_lossy(&set.stderr).into_owned();
    assert!(!set.status.success() && err.contains("ICA-311"), "{err}");
    assert_eq!(std::fs::read(image).unwrap(), before);
    assert!(!out.exists());
}
