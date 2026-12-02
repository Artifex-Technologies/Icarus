//! ICA-142 through the command itself: map values shown and typed in the units setting's units (ICARUS_UNITS), stored
//! in the definition's. In a folder of the test's own (HOME and the XDG folders there too, removed after); the
//! definition and the image are tiny ones written here, nothing from a vehicle.

use std::path::{Path, PathBuf};
use std::process::Command;

/// A speed limit in "kph" at 0x00 (one a step), its columns at coolant temperatures stored at 0x04 in "degC" (the
/// stored number less 40); and a coolant target at 0x08 in "C", half a degree a step (X/2 - 40).
const DEF: &str = r#"<XDFFORMAT version="1.70">
  <XDFHEADER><deftitle>Test</deftitle></XDFHEADER>
  <XDFTABLE uniqueid="0x1">
    <title>Speed limit</title>
    <XDFAXIS id="x">
      <EMBEDDEDDATA mmedaddress="0x04" mmedelementsizebits="8" mmedcolcount="2" />
      <indexcount>2</indexcount>
      <units>degC</units>
      <decimalpl>0</decimalpl>
      <MATH equation="X-40"><VAR id="X" /></MATH>
    </XDFAXIS>
    <XDFAXIS id="y" uniqueid="0x0"><indexcount>1</indexcount></XDFAXIS>
    <XDFAXIS id="z">
      <EMBEDDEDDATA mmedaddress="0x00" mmedelementsizebits="8" mmedrowcount="1" mmedcolcount="2" />
      <units>kph</units>
      <decimalpl>0</decimalpl>
    </XDFAXIS>
  </XDFTABLE>
  <XDFTABLE uniqueid="0x2">
    <title>Coolant target</title>
    <XDFAXIS id="x" uniqueid="0x0"><indexcount>2</indexcount></XDFAXIS>
    <XDFAXIS id="y" uniqueid="0x0"><indexcount>1</indexcount></XDFAXIS>
    <XDFAXIS id="z">
      <EMBEDDEDDATA mmedaddress="0x08" mmedelementsizebits="8" mmedrowcount="1" mmedcolcount="2" />
      <units>C</units>
      <decimalpl>1</decimalpl>
      <MATH equation="X/2-40"><VAR id="X" /></MATH>
    </XDFAXIS>
  </XDFTABLE>
</XDFFORMAT>"#;

struct Home(PathBuf);

impl Home {
    fn new(tag: &str) -> Home {
        let dir =
            std::env::temp_dir().join(format!("icarus-map-units-cli-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut img = vec![0u8; 0x10];
        img[0x00..0x02].copy_from_slice(&[100, 112]); // 100 and 112 km/h
        img[0x04..0x06].copy_from_slice(&[100, 130]); // at 60 and 90 °C
        img[0x08..0x0A].copy_from_slice(&[220, 222]); // 70.0 and 71.0 °C
        std::fs::write(dir.join("stock.bin"), img).unwrap();
        std::fs::write(dir.join("test.xdf"), DEF).unwrap();
        Home(dir)
    }

    fn path(&self, name: &str) -> String {
        self.0.join(name).display().to_string()
    }

    /// The command with the units setting `units`: "us" or "metric" (ICARUS_UNITS), or "LANG=..." (the locale, no
    /// ICARUS_UNITS). The test's own environment's units and locale are left out either way.
    fn run(&self, units: &str, args: &[&str]) -> (bool, String, String) {
        let mut c = Command::new(env!("CARGO_BIN_EXE_icarus"));
        c.args(args)
            .env("HOME", &self.0)
            .env("XDG_CONFIG_HOME", self.0.join("config"))
            .env("XDG_STATE_HOME", self.0.join("state"))
            .env("XDG_DATA_HOME", self.0.join("data"))
            .env_remove("ICARUS_UNITS")
            .env_remove("LC_ALL")
            .env_remove("LC_MEASUREMENT")
            .env("LANG", "C")
            .env_remove("ICARUS_ADAPTER")
            .env_remove("ICARUS_READ_ONLY")
            .stdin(std::process::Stdio::null());
        match units.split_once('=') {
            Some((k, v)) => c.env(k, v),
            None => c.env("ICARUS_UNITS", units),
        };
        let o = c.output().unwrap();
        (
            o.status.success(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    }

    /// `icarus set` on map `name` refused: what it said, and nothing written.
    fn refused(&self, units: &str, name: &str, args: &[&str]) -> String {
        let (img, def, out) = (
            self.path("stock.bin"),
            self.path("test.xdf"),
            self.path("refused.bin"),
        );
        let mut a = vec!["set", &img, &def, name];
        a.extend(args);
        a.extend(["--out", &out]);
        let (ok, so, se) = self.run(units, &a);
        assert!(!ok, "{a:?} was not refused: {so}");
        assert!(!Path::new(&out).exists(), "nothing written");
        se
    }

    /// `icarus set` on stock.bin's map `name`, written to `out`: what it said, and the image written.
    fn set(&self, units: &str, name: &str, out: &str, args: &[&str]) -> (String, Vec<u8>) {
        let (img, def, out) = (
            self.path("stock.bin"),
            self.path("test.xdf"),
            self.path(out),
        );
        let mut a = vec!["set", &img, &def, name];
        a.extend(args);
        a.extend(["--out", &out]);
        let (ok, so, se) = self.run(units, &a);
        assert!(ok, "{a:?}: {so}{se}");
        (so, std::fs::read(&out).unwrap())
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `icarus show` gives a map in mph with its axis in °F where US units are chosen, and as the definition gives them
/// where metric ones are.
#[test]
fn a_map_is_shown_in_the_units_chosen() {
    let h = Home::new("show");
    let (img, def) = (h.path("stock.bin"), h.path("test.xdf"));
    let (ok, us, err) = h.run("us", &["show", &img, &def, "Speed limit"]);
    assert!(ok, "{err}");
    assert!(us.contains("values in mph (kept in kph)"), "{us}");
    assert!(us.contains("columns in °F"), "{us}");
    assert!(us.contains("140") && us.contains("194"), "{us}");
    assert!(us.contains("62.1") && us.contains("69.6"), "{us}");
    let (ok, metric, err) = h.run("metric", &["show", &img, &def, "Speed limit"]);
    assert!(ok, "{err}");
    assert!(metric.contains("values in kph\n"), "{metric}");
    assert!(metric.contains("columns in degC"), "{metric}");
    assert!(metric.contains("100") && metric.contains("112"), "{metric}");
}

/// ICA-142 review: a bare number is in the definition's own units whatever the setting or the locale: 113 stores 113
/// km/h with US units chosen by ICARUS_UNITS or by the locale (en_US), as with metric, and 70 is 70 km/h. 70 mph is
/// typed with its unit and stores the nearest km/h the cell holds (113: 70 mph is 112.65 km/h); what the command says
/// gives both units. The definition's own unit may be typed too; another unit is refused, nothing written.
#[test]
fn a_bare_number_is_the_definitions_and_70mph_the_nearest_kmh() {
    let h = Home::new("set");
    let cell = ["--row", "0", "--col", "1"];
    let with = |v: &'static str| {
        let mut a = vec![v];
        a.extend(cell);
        a
    };
    for (k, units) in ["us", "LANG=en_US.UTF-8", "metric"].iter().enumerate() {
        let (said, img) = h.set(units, "Speed limit", &format!("bare{k}.bin"), &with("113"));
        assert_eq!(img[0x01], 113, "{units}: {said}");
    }
    let (said, img) = h.set(
        "LANG=en_US.UTF-8",
        "Speed limit",
        "seventy.bin",
        &["70", "--row", "0", "--col", "0"],
    );
    assert_eq!(img[0x00], 70, "70 is 70 km/h, not mph: {said}");
    let (_, img) = h.set(
        "LANG=en_US.UTF-8",
        "Speed limit",
        "lang.bin",
        &with("70mph"),
    );
    assert_eq!(img[0x01], 113, "70mph with the locale's US units");
    let (said, img) = h.set("us", "Speed limit", "a.bin", &with("70mph"));
    assert_eq!(img[0x01], 113, "{said}");
    assert!(
        said.contains("Speed limit [0, 1]: 69.6 mph (112 km/h) -> 70.2 mph (113 km/h)"),
        "{said}"
    );
    assert!(
        said.contains(
            "(stored as 70.2 mph (113 km/h): the nearest value the cell can hold to 70.0 mph (112.7 km/h))"
        ),
        "{said}"
    );
    let (_, img) = h.set(
        "metric",
        "Speed limit",
        "b.bin",
        &["70mph", "--row", "0", "--col", "1"],
    );
    assert_eq!(img[0x01], 113, "a unit typed is taken as typed");
    let (_, img) = h.set(
        "us",
        "Speed limit",
        "c.bin",
        &["113 kph", "--row", "0", "--col", "1"],
    );
    assert_eq!(img[0x01], 113, "the definition's own unit typed");
    // another unit is refused, nothing written
    let err = h.refused("us", "Speed limit", &with("70 psi"));
    assert!(err.contains("not this map's unit"), "{err}");
}

/// A block of °C cells: --add 9F adds 5 °C to each cell (a difference), said in both units, and a bare --add 5 is 5
/// °C. A percentage of °C shown as °F is refused (110 % of 70 °C is not 110 % of 158 °F); with metric chosen it is
/// done, and km/h shown as mph scales as it is.
#[test]
fn an_amount_added_in_fahrenheit_is_a_difference() {
    let h = Home::new("add");
    let (said, img) = h.set("us", "Coolant target", "a.bin", &["--add", "9F"]);
    assert_eq!(img[0x08..0x0A], [230, 232], "75.0 and 76.0 °C: {said}");
    assert!(said.contains("add 9.0 °F (5.0 °C)"), "{said}");
    assert!(
        said.contains("158.0 °F (70.0 °C) -> 167.0 °F (75.0 °C)"),
        "{said}"
    );
    let (_, img) = h.set("us", "Coolant target", "b.bin", &["--add", "5"]);
    assert_eq!(img[0x08..0x0A], [230, 232], "5 is 5 °C");
    let err = h.refused("us", "Coolant target", &["--scale", "50%"]);
    assert!(
        err.contains("scale works on the definition's °C values: switch to Metric to scale"),
        "{err}"
    );
    // 70.0 and 71.0 °C halved: 35.0 and 35.5 °C
    let (_, img) = h.set("metric", "Coolant target", "c.bin", &["--scale", "50%"]);
    assert_eq!(img[0x08..0x0A], [150, 151]);
    // 100 and 112 km/h halved
    let (_, img) = h.set("us", "Speed limit", "d.bin", &["--scale", "50%"]);
    assert_eq!(img[0x00..0x02], [50, 56]);
}

/// The text `show --tsv` writes is in the definition's units whatever the setting, and pasted back with `set --from`
/// while US units are chosen, it changes no cell: nothing is written.
#[test]
fn a_tsv_round_trip_under_imperial_changes_no_cell() {
    let h = Home::new("tsv");
    let (img, def) = (h.path("stock.bin"), h.path("test.xdf"));
    for name in ["Speed limit", "Coolant target"] {
        let (ok, text, err) = h.run("us", &["show", &img, &def, name, "--tsv"]);
        assert!(ok, "{err}");
        let tsv = h.path("copy.tsv");
        std::fs::write(&tsv, &text).unwrap();
        let out = h.path("pasted.bin");
        let (ok, said, err) = h.run(
            "us",
            &["set", &img, &def, name, "--from", &tsv, "--out", &out],
        );
        assert!(ok, "{err}");
        assert!(
            said.contains("Nothing changed: no file written"),
            "{name}: {said}"
        );
        assert!(!Path::new(&out).exists(), "{name}");
    }
    let (_, text, _) = h.run("us", &["show", &img, &def, "Speed limit", "--tsv"]);
    assert_eq!(text, "kph\t60\t90\n0\t100\t112\n");
    // ICA-142 review: no unit named in the file, for a map whose values are shown converted: refused whatever the
    // setting, saying which unit to name
    let blank = h.path("blank.tsv");
    std::fs::write(&blank, "\t60\t90\n0\t60\t70\n").unwrap();
    for units in ["us", "metric"] {
        let err = h.refused(units, "Speed limit", &["--from", &blank]);
        assert!(err.contains("name the unit: kph"), "{units}: {err}");
    }
}
