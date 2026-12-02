//! ICA-137 through the command itself: a table copied as tab-separated text with its axes and pasted back, and edits of
//! a block of cells. In a folder of the test's own (HOME and the XDG folders there too, removed after); the definition and
//! the image are tiny ones written here, nothing from a vehicle.

use std::path::{Path, PathBuf};
use std::process::Command;

/// A 3 x 3 spark map at 0x10, half a degree a step, its columns at the rpm stored at 0x00 (100 rpm a step), and a
/// 32-bit floating-point value at 0x1C.
const DEF: &str = r#"<XDFFORMAT version="1.70">
  <XDFHEADER><deftitle>Test</deftitle></XDFHEADER>
  <XDFTABLE uniqueid="0x1">
    <title>Spark</title>
    <XDFAXIS id="x">
      <EMBEDDEDDATA mmedaddress="0x00" mmedelementsizebits="8" mmedcolcount="3" />
      <indexcount>3</indexcount>
      <decimalpl>0</decimalpl>
      <MATH equation="X*100"><VAR id="X" /></MATH>
    </XDFAXIS>
    <XDFAXIS id="y" uniqueid="0x0"><indexcount>3</indexcount></XDFAXIS>
    <XDFAXIS id="z">
      <EMBEDDEDDATA mmedaddress="0x10" mmedelementsizebits="8" mmedrowcount="3" mmedcolcount="3" />
      <units>deg</units>
      <decimalpl>1</decimalpl>
      <MATH equation="X/2"><VAR id="X" /></MATH>
    </XDFAXIS>
  </XDFTABLE>
  <XDFCONSTANT uniqueid="0x2">
    <title>Lambda</title>
    <EMBEDDEDDATA mmedtypeflags="0x10000" mmedaddress="0x1C" mmedelementsizebits="32" />
  </XDFCONSTANT>
</XDFFORMAT>"#;

/// Stored at 0x10: 10 20 40 / 15 25 35 / 20 30 50 deg.
const MAP: [u8; 9] = [20, 40, 80, 30, 50, 70, 40, 60, 100];

struct Home(PathBuf);

impl Home {
    fn new(tag: &str) -> Home {
        let dir =
            std::env::temp_dir().join(format!("icarus-cells-cli-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut img = vec![0u8; 0x20];
        img[..3].copy_from_slice(&[10, 20, 40]);
        img[0x10..0x19].copy_from_slice(&MAP);
        std::fs::write(dir.join("stock.bin"), img).unwrap();
        std::fs::write(dir.join("test.xdf"), DEF).unwrap();
        Home(dir)
    }

    fn path(&self, name: &str) -> String {
        self.0.join(name).display().to_string()
    }

    fn run(&self, args: &[&str]) -> (bool, String, String) {
        let o = Command::new(env!("CARGO_BIN_EXE_icarus"))
            .args(args)
            .env("HOME", &self.0)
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

    /// `icarus set` on stock.bin's Spark, written to `out`: the map's stored bytes there.
    fn set(&self, out: &str, args: &[&str]) -> [u8; 9] {
        let (img, def, out) = (
            self.path("stock.bin"),
            self.path("test.xdf"),
            self.path(out),
        );
        let mut a = vec!["set", &img, &def, "Spark"];
        a.extend(args);
        a.extend(["--out", &out]);
        let (ok, so, se) = self.run(&a);
        assert!(ok, "{a:?}: {so}{se}");
        let b = std::fs::read(&out).unwrap();
        b[0x10..0x19].try_into().unwrap()
    }

    /// `icarus set` refused: what it said, and no image written to `out`.
    fn refused(&self, out: &str, args: &[&str]) -> String {
        let (img, def, out) = (
            self.path("stock.bin"),
            self.path("test.xdf"),
            self.path(out),
        );
        let mut a = vec!["set", &img, &def, "Spark"];
        a.extend(args);
        a.extend(["--out", &out]);
        let (ok, so, se) = self.run(&a);
        assert!(!ok, "{a:?} was not refused: {so}");
        assert!(!Path::new(&out).exists(), "nothing written");
        se
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `icarus show --tsv` writes a block with its axes; the text, one value changed, goes back with `icarus set --from`
/// into that cell alone. A file whose axes are not the map's is refused, saying both, and nothing is written.
#[test]
fn a_block_copied_as_text_goes_back_where_its_axes_say() {
    let h = Home::new("tsv");
    let (img, def) = (h.path("stock.bin"), h.path("test.xdf"));
    let (ok, text, err) = h.run(&[
        "show", &img, &def, "Spark", "--tsv", "--rows", "1-2", "--cols", "1-2",
    ]);
    assert!(ok, "{err}");
    assert_eq!(text, "deg\t2000\t4000\n1\t25\t35\n2\t30\t50\n");
    let tsv = h.path("block.tsv");
    std::fs::write(&tsv, text.replace("\t35\n", "\t36\n")).unwrap();
    let mut want = MAP;
    want[5] = 72;
    assert_eq!(h.set("pasted.bin", &["--from", &tsv]), want);
    // what it says: one cell written, the other three already holding what was pasted
    let (ok, said, _) = h.run(&[
        "set",
        &img,
        &def,
        "Spark",
        "--from",
        &tsv,
        "--out",
        &h.path("said.bin"),
    ]);
    assert!(
        ok && said.contains("paste (1 cell(s) changed, 3 already held the value pasted"),
        "{said}"
    );
    let (ok, all, _) = h.run(&["show", &h.path("pasted.bin"), &def, "Spark", "--tsv"]);
    assert!(ok);
    assert_eq!(
        all,
        "deg\t1000\t2000\t4000\n0\t10\t20\t40\n1\t15\t25\t36\n2\t20\t30\t50\n"
    );
    // the whole map's text back into stock makes the same image
    let whole = h.path("whole.tsv");
    std::fs::write(&whole, &all).unwrap();
    assert_eq!(h.set("again.bin", &["--from", &whole]), want);

    std::fs::write(&tsv, "deg\t2000\t3000\n1\t25\t36\n").unwrap();
    let err = h.refused("wrong.bin", &["--from", &tsv]);
    assert!(
        err.contains(
            "the columns in the text (2000, 3000) are not the map's (1000, 2000, 4000), nor a run of them in order"
        ),
        "{err}"
    );
    let (ok, _, err) = h.run(&["show", &img, &def, "Spark", "--rows", "1"]);
    assert!(!ok && err.contains("--tsv"), "{err}");
}

/// Block edits on the command line, each against values worked out by hand (half a degree a step, each cell rounded to
/// what it can store): a value in every cell, an amount added, a percentage, smoothing (1-2-1), the plane interpolated
/// by the rpm breakpoints. A cell past the limits refuses the whole block and nothing is written.
#[test]
fn a_block_is_edited_on_the_command_line() {
    let h = Home::new("block");
    // row 2 plus 1.2 deg: 21.2, 31.2, 51.2 stored as 42, 62, 102 (21.0, 31.0, 51.0)
    let got = h.set("add.bin", &["--rows", "2", "--add", "1.2"]);
    assert_eq!(got, [20, 40, 80, 30, 50, 70, 42, 62, 102]);
    // row 1 at 110 %: 16.5, 27.5, 38.5
    let got = h.set("scale.bin", &["--rows", "1", "--scale", "110%"]);
    assert_eq!(got, [20, 40, 80, 33, 55, 77, 40, 60, 100]);
    // the top-left 2 x 2 smoothed: 15.0, 23.5 / 18.5, 26.5 (the core test works each out)
    let got = h.set(
        "smooth.bin",
        &["--rows", "0-1", "--cols", "0-1", "--smooth"],
    );
    assert_eq!(got, [30, 47, 80, 37, 53, 70, 40, 60, 100]);
    // the plane through the corners 10, 40, 20, 50: only the middle of the right column is off it (35 to 45)
    let got = h.set("plane.bin", &["--interpolate", "plane"]);
    assert_eq!(got, [20, 40, 80, 30, 50, 90, 40, 60, 100]);
    // a value in every cell of a block
    let got = h.set("value.bin", &["12.3", "--rows", "0-1", "--cols", "1-2"]);
    assert_eq!(got, [20, 25, 25, 30, 25, 25, 40, 60, 100]);

    let err = h.refused("past.bin", &["--cols", "2", "--add", "80"]);
    assert!(
        err.contains("past what the cell can store: the nearest value it holds is 127.5")
            && err.contains("nothing was changed"),
        "{err}"
    );
    let err = h.refused("both.bin", &["--add", "1", "--smooth"]);
    assert!(err.contains("one of --add"), "{err}");
    let err = h.refused("cell.bin", &["--row", "0", "--col", "0", "--add", "1"]);
    assert!(err.contains("a block is --rows"), "{err}");
    // a percentage written with a space
    let got = h.set("spaced.bin", &["--rows", "1", "--scale", "110 %"]);
    assert_eq!(got, [20, 40, 80, 33, 55, 77, 40, 60, 100]);
}

/// One rule for every edit, a single cell's included: a value its cell cannot hold is refused, not held at the end of
/// the cell's type (300 deg in a byte of half degrees), and NaN, infinity and a number past what 32 bits hold never go
/// into a floating-point value (before, `icarus set ... nan` on one wrote 7F C0 00 00). Nothing is written.
#[test]
fn a_single_cell_is_refused_what_it_cannot_hold() {
    let h = Home::new("single");
    let err = h.refused("big.bin", &["300", "--row", "0", "--col", "0"]);
    assert!(
        err.contains("300 is past what the cell can store: the nearest value it holds is 127.5"),
        "{err}"
    );
    let (img, def) = (h.path("stock.bin"), h.path("test.xdf"));
    for v in ["nan", "inf", "1e39"] {
        let out = h.path(&format!("lambda-{v}.bin"));
        let (ok, so, se) = h.run(&["set", &img, &def, "Lambda", v, "--out", &out]);
        assert!(!ok, "{v}: {so}");
        assert!(
            se.contains("is not a number a cell can hold")
                || se.contains("past what the cell can store (a 32-bit floating-point number)"),
            "{v}: {se}"
        );
        assert!(!Path::new(&out).exists(), "{v}: nothing written");
    }
    let out = h.path("lambda.bin");
    let (ok, _, se) = h.run(&["set", &img, &def, "Lambda", "0.85", "--out", &out]);
    assert!(ok, "{se}");
    assert_eq!(
        std::fs::read(&out).unwrap()[0x1C..0x20],
        0.85f32.to_be_bytes()
    );
}
