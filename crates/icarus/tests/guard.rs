//! ICA-257 through the command itself: a save from `icarus set` / `icarus version` says whether the definition was
//! verified (by its SHA-256, the mark the window keeps), and one that changes an emissions-classified table or crosses
//! a soft limit is refused unless it comes with a reason (`--reason`) or, for emissions, the flag naming it
//! (`--emissions-ok`). A home of the test's own; the definition and the image are tiny ones written here, nothing from
//! a vehicle.

use std::path::Path;
use std::process::Command;

/// Two one-byte values: "Spark Limit" at 0x00 and "EGR Rate" at 0x01 (classified as emissions by its title).
const DEF: &str = r#"<XDFFORMAT version="1.70">
  <XDFHEADER><deftitle>Test</deftitle></XDFHEADER>
  <XDFCONSTANT uniqueid="0x1">
    <title>Spark Limit</title>
    <units>deg</units>
    <decimalpl>0</decimalpl>
    <EMBEDDEDDATA mmedaddress="0x00" mmedelementsizebits="8" />
    <MATH equation="X"><VAR id="X" /></MATH>
  </XDFCONSTANT>
  <XDFCONSTANT uniqueid="0x2">
    <title>EGR Rate</title>
    <units>%</units>
    <decimalpl>0</decimalpl>
    <EMBEDDEDDATA mmedaddress="0x01" mmedelementsizebits="8" />
    <MATH equation="X"><VAR id="X" /></MATH>
  </XDFCONSTANT>
</XDFFORMAT>"#;

struct Home(icarus_obd::TestDir);

impl Home {
    fn new(tag: &str) -> Home {
        let dir = icarus_obd::TestDir::new(&format!("guard-cli-{tag}"));
        std::fs::write(dir.join("stock.bin"), [20u8, 10, 0, 0]).unwrap();
        std::fs::write(dir.join("test.xdf"), DEF).unwrap();
        Home(dir)
    }

    fn path(&self, name: &str) -> String {
        self.0.join(name).display().to_string()
    }

    /// The config folder the command reads (and the window's verified mark lives in).
    fn config(&self) -> std::path::PathBuf {
        self.0.join("config/icarus")
    }

    fn run(&self, args: &[&str]) -> (bool, String, String) {
        let o = Command::new(env!("CARGO_BIN_EXE_icarus"))
            .args(args)
            .env("HOME", self.0.path())
            .env("XDG_CONFIG_HOME", self.0.join("config"))
            .env("XDG_STATE_HOME", self.0.join("state"))
            .env("XDG_DATA_HOME", self.0.join("data"))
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

    /// `icarus set stock.bin test.xdf NAME VALUE --out OUT EXTRA...`.
    fn set(&self, name: &str, value: &str, out: &str, extra: &[&str]) -> (bool, String, String) {
        let (img, def, out) = (
            self.path("stock.bin"),
            self.path("test.xdf"),
            self.path(out),
        );
        let mut a = vec!["set", &img, &def, name, value, "--out", &out];
        a.extend(extra);
        self.run(&a)
    }

    fn def_sha(&self) -> String {
        icarus_core::moddata::sha256_hex(&std::fs::read(self.path("test.xdf")).unwrap())
    }

    /// A sidecar for the definition with a band for "Spark Limit": 0 to 30 degrees.
    fn band(&self) {
        let def = self.path("test.xdf");
        let mut f = icarus_core::sidecar::File::new(
            icarus_core::sidecar::Kind::Sidecar,
            &std::fs::read(&def).unwrap(),
        );
        f.maps.push(icarus_core::sidecar::MapNote {
            title: "Spark Limit".into(),
            soft_min: Some(0.0),
            soft_max: Some(30.0),
            ..Default::default()
        });
        icarus_core::sidecar::save(Path::new(&def), &self.config(), &f).unwrap();
    }
}

/// The Review says the definition is not verified until I verified it by its hash, and then says it is.
#[test]
fn the_review_says_whether_the_definition_was_verified() {
    let h = Home::new("verified");
    let (ok, said, err) = h.set("Spark Limit", "25", "a.bin", &[]);
    assert!(ok, "{said}{err}");
    assert!(said.contains("not verified"), "{said}");
    assert!(!said.contains("is one I verified"), "{said}");

    icarus_core::guard::verify(&h.config(), &h.def_sha()).unwrap();
    let (ok, said, err) = h.set("Spark Limit", "26", "b.bin", &[]);
    assert!(ok, "{said}{err}");
    assert!(said.contains("is one I verified"), "{said}");
    assert!(!said.contains("not verified"), "{said}");
}

/// An edit of an emissions-classified value is refused without a reason or the flag, with nothing written; either one
/// lets it through, and a reason is kept in the action log's line.
#[test]
fn an_emissions_edit_needs_a_reason_or_the_flag() {
    let h = Home::new("emissions");
    let (ok, said, err) = h.set("EGR Rate", "40", "a.bin", &[]);
    assert!(!ok, "{said}");
    assert!(
        err.contains("--reason") && err.contains("--emissions-ok"),
        "{err}"
    );
    assert!(
        said.contains("Review:"),
        "the Review is shown first: {said}"
    );
    assert!(!Path::new(&h.path("a.bin")).exists(), "nothing written");

    let (ok, said, err) = h.set("EGR Rate", "40", "b.bin", &["--reason", "   "]);
    assert!(!ok, "a blank reason is none: {said}");
    assert!(err.contains("--reason"), "{err}");

    let (ok, said, err) = h.set("EGR Rate", "40", "c.bin", &["--emissions-ok"]);
    assert!(ok, "{said}{err}");
    assert_eq!(std::fs::read(h.path("c.bin")).unwrap()[1], 40);

    let (ok, said, err) = h.set("EGR Rate", "41", "d.bin", &["--reason", "bench test"]);
    assert!(ok, "{said}{err}");
    assert_eq!(std::fs::read(h.path("d.bin")).unwrap()[1], 41);
    // an edit that does not touch them needs nothing
    let (ok, said, err) = h.set("Spark Limit", "22", "e.bin", &[]);
    assert!(ok, "{said}{err}");
}

/// Crossing a soft limit (the sidecar's band) needs a typed reason; the flag for emissions does not stand in for it; the
/// reason is kept in a version's note.
#[test]
fn a_soft_limit_crossing_needs_a_reason() {
    let h = Home::new("soft");
    h.band();
    let (ok, said, err) = h.set("Spark Limit", "25", "in.bin", &[]);
    assert!(ok, "inside the band: {said}{err}");

    let (ok, said, err) = h.set("Spark Limit", "35", "a.bin", &[]);
    assert!(!ok, "{said}");
    assert!(
        err.contains("soft limit") && err.contains("--reason"),
        "{err}"
    );
    assert!(!Path::new(&h.path("a.bin")).exists());

    let (ok, said, _) = h.set("Spark Limit", "35", "b.bin", &["--emissions-ok"]);
    assert!(!ok, "the emissions flag is not a reason: {said}");

    let (ok, said, err) = h.set("Spark Limit", "35", "c.bin", &["--reason", "dyno session"]);
    assert!(ok, "{said}{err}");
    assert_eq!(std::fs::read(h.path("c.bin")).unwrap()[0], 35);

    // kept as a version: the crossing and its reason are in the note
    let (img, def) = (h.path("stock.bin"), h.path("test.xdf"));
    let (ok, said, err) = h.run(&[
        "set",
        &img,
        &def,
        "Spark Limit",
        "36",
        "--version",
        "hot",
        "--reason",
        "dyno session",
    ]);
    assert!(ok, "{said}{err}");
    let v = icarus_core::version::list(Path::new(&img), &std::fs::read(&img).unwrap());
    let note = &v.iter().find(|(_, v)| v.name == "hot").unwrap().1.note;
    assert!(
        note.contains("Soft limit crossed") && note.contains("dyno session"),
        "{note}"
    );
}

/// A limits file that is there but does not read is an error, not "no limits": the save is refused and says the limits
/// were not checked (the window refuses it whole too).
#[test]
fn a_limits_file_that_does_not_read_refuses_the_save() {
    let h = Home::new("broken");
    h.band();
    let sidecar = std::fs::read_dir(h.0.path())
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            let n = p.file_name().unwrap().to_string_lossy().to_string();
            n.starts_with("test.xdf") && n != "test.xdf"
        })
        .expect("the sidecar beside the definition");
    std::fs::write(&sidecar, "this is not a limits file {{{").unwrap();
    let (ok, said, err) = h.set("Spark Limit", "25", "a.bin", &[]);
    assert!(!ok, "{said}");
    assert!(err.contains("limits were not checked"), "{err}");
    assert!(!Path::new(&h.path("a.bin")).exists(), "nothing written");
}

/// A version made with a reason after touching an emissions table carries the reason in its note.
#[test]
fn an_emissions_version_keeps_its_reason_in_the_note() {
    let h = Home::new("emnote");
    let (img, def) = (h.path("stock.bin"), h.path("test.xdf"));
    let (ok, said, err) = h.run(&[
        "set",
        &img,
        &def,
        "EGR Rate",
        "40",
        "--version",
        "egr",
        "--reason",
        "bench test",
    ]);
    assert!(ok, "{said}{err}");
    let v = icarus_core::version::list(Path::new(&img), &std::fs::read(&img).unwrap());
    let note = &v.iter().find(|(_, v)| v.name == "egr").unwrap().1.note;
    assert!(
        note.contains("Emissions-classified") && note.contains("bench test"),
        "{note}"
    );
}
