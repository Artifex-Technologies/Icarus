//! ICA-113, ICA-114 and ICA-119 through the command itself, in a home of the test's own (HOME and the XDG folders in a
//! temp folder, removed after), so nothing of the real home is read or written. The VIN is made up (the textbook
//! example from the check-digit rules), the calibration IDs and the gear ratios too: no vehicle of mine.

use std::path::{Path, PathBuf};
use std::process::Command;

const VIN: &str = "1M8GDM9AXKP042788";

struct Home(icarus_obd::TestDir);

impl Home {
    fn new(tag: &str) -> Home {
        let dir = icarus_obd::TestDir::new(&format!("tuning-cli-{tag}"));
        std::fs::create_dir_all(dir.join("Documents/Icarus/logs")).unwrap();
        Home(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn logs(&self) -> PathBuf {
        self.0.join("Documents/Icarus/logs")
    }

    fn run(&self, args: &[&str]) -> (bool, String, String) {
        let o = Command::new(env!("CARGO_BIN_EXE_icarus"))
            .args(args)
            .env("HOME", self.path())
            .env("XDG_CONFIG_HOME", self.path().join("config"))
            .env("XDG_STATE_HOME", self.path().join("state"))
            .env("XDG_DATA_HOME", self.path().join("data"))
            .env("ICARUS_UNITS", "us")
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

    fn ok(&self, args: &[&str]) -> String {
        let (ok, out, err) = self.run(args);
        assert!(ok, "{args:?}: {out}{err}");
        out
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A made-up drive at two rows a second (the rate I record at) for 20 s: a cruise, and from 5 s to 9 s (when `pull`) a
/// full-throttle pull (the pedal at 95 %, the throttle plate at 82 %) with the engine computer aiming for lambda 0.85
/// and bank 1's sensor reading `measured` at each time into it.
fn pull_drive(pull: bool, measured: impl Fn(f64) -> f64) -> String {
    let mut s = String::from(
        "# adapter: made-up adapter\ntime_s,\"Engine speed [rpm]\",\"Vehicle speed [km/h]\",\"Throttle position [%]\",\
         \"Accelerator pedal position D [%]\",\"Commanded lambda [λ]\",\
         \"Wide-band lambda (current), bank 1 sensor 1 [λ]\"\n",
    );
    for i in 0..40 {
        let t = i as f64 * 0.5;
        if pull && (5.0..9.0).contains(&t) {
            let into = t - 5.0;
            s.push_str(&format!(
                "{t:.2},{:.0},{:.1},82.0,95.0,0.85,{:.2}\n",
                2500.0 + into * 800.0,
                60.0 + into * 12.0,
                measured(into)
            ));
        } else {
            s.push_str(&format!("{t:.2},1800,60.0,18.0,30.0,1.00,1.00\n"));
        }
    }
    s
}

/// ICA-114 at two rows a second: `icarus logs wot` summarizes a full-throttle stretch with commanded and measured
/// lambda, flags a lean one by the rows it stands on, does not flag one lean row, and says so when a drive has none.
#[test]
fn full_throttle_stretches_through_the_command() {
    let home = Home::new("wot");
    std::fs::write(home.logs().join("lean.csv"), pull_drive(true, |_| 0.93)).unwrap();
    std::fs::write(home.logs().join("fine.csv"), pull_drive(true, |_| 0.84)).unwrap();
    // one row 0.10 over the command, 2 s into the pull
    std::fs::write(
        home.logs().join("one.csv"),
        pull_drive(true, |into| if into == 2.0 { 0.95 } else { 0.84 }),
    )
    .unwrap();
    std::fs::write(home.logs().join("cruise.csv"), pull_drive(false, |_| 1.0)).unwrap();
    let out = home.ok(&["logs", "wot", "lean.csv"]);
    assert!(
        out.contains(
            "1 full-throttle stretch (accelerator pedal 90 % or more, or throttle position 70 % or more, for 1 s or \
             longer)"
        ),
        "{out}"
    );
    // eight rows, the first two not judged: six rows from 6.0 to 8.5 s, all 0.08 over the command
    assert!(
        out.contains("| 1 | 5.0 s | 4.0 s (8 rows) | 2500 to 5300 rpm | 37 to 63 mph (60 to 102 km/h) | pedal 95 to 95 %, throttle 82 to 82 % | 0.85 (12.5:1), 0.85 (12.5:1) | bank 1 | 0.93 (13.7:1) | +0.080 |"),
        "{out}"
    );
    assert!(
        out.contains("LEAN: 6 rows judged in a row leaner than commanded, over 2.5 s")
            && out.contains(
                "1 of 1 ran LEANER THAN COMMANDED (measured lambda 0.03 or more above commanded in 3 judged rows or \
                 more in a row, over 0.5 s or longer)"
            ),
        "{out}"
    );
    let out = home.ok(&["logs", "wot", "fine.csv"]);
    assert!(
        out.contains("as commanded or richer")
            && out.contains("No stretch ran leaner than commanded"),
        "{out}"
    );
    let out = home.ok(&["logs", "wot", "one.csv"]);
    assert!(
        out.contains(
            "not flagged: 1 row judged in a row leaner than commanded at most (it takes 3)"
        ) && out.contains("No stretch ran leaner than commanded")
            && !out.contains("LEAN:"),
        "{out}"
    );
    // the same pull is not lean against a margin wider than its 0.08
    let out = home.ok(&["logs", "wot", "lean.csv", "--margin", "0.1"]);
    assert!(!out.contains("LEAN:"), "{out}");
    let out = home.ok(&["logs", "wot", "cruise.csv"]);
    assert!(
        out.contains("No full-throttle stretch in this drive")
            && out.contains("the pedal reached 30 % and the throttle 18 % at most"),
        "{out}"
    );
    // with either bar lowered under the cruise's readings (--throttle, --pedal), the whole drive is one stretch
    let out = home.ok(&["logs", "wot", "cruise.csv", "--throttle", "15"]);
    assert!(
        out.contains("1 full-throttle stretch (accelerator pedal 90 % or more, or throttle position 15 % or more"),
        "{out}"
    );
    let out = home.ok(&["logs", "wot", "cruise.csv", "--pedal", "25"]);
    assert!(
        out.contains("1 full-throttle stretch (accelerator pedal 25 % or more, or throttle position 70 % or more"),
        "{out}"
    );
    let (ok, _, err) = home.run(&["logs", "wot", "cruise.csv", "--throttle", "0"]);
    assert!(!ok && err.contains("--throttle needs"), "{err}");
    let (ok, _, err) = home.run(&["logs", "wot"]);
    assert!(!ok && err.contains("usage: icarus logs wot"), "{err}");
}

/// A made-up drive at two rows a second, each engine speed and road speed (mph) held for four rows (2 s); `gear` adds
/// the transmission's own gear value as the recorder names a module value.
fn gear_drive(vehicle: Option<&str>, held: &[(f64, f64)], gear: Option<u8>) -> String {
    let mut s = String::from("# adapter: made-up adapter\n");
    if let Some(v) = vehicle {
        s.push_str(&format!("# vehicle: {v}\n"));
    }
    s.push_str(
        "time_s,\"Engine speed [rpm]\",\"Vehicle speed [km/h]\",\"Commanded lambda [λ]\",\
         \"Intake manifold pressure (MAP) [kPa]\",\"Barometric pressure [kPa]\"",
    );
    if gear.is_some() {
        s.push_str(",\"gear (701 22 1F11)\"");
    }
    s.push('\n');
    for (i, (rpm, mph)) in held.iter().flat_map(|h| [h; 4]).enumerate() {
        s.push_str(&format!(
            "{:.1},{rpm},{:.3},0.85,35,101",
            i as f64 * 0.5,
            mph / 0.621371
        ));
        if let Some(g) = gear {
            s.push_str(&format!(",{g}"));
        }
        s.push('\n');
    }
    s
}

/// ICA-270: a vehicle whose pedal sensor reads 70 % on the floor: `logs wot` finds nothing by the general 90 % and says
/// what to do; with the vehicle's own figure kept (`icarus garage pedal`) it finds the stretch, and forgetting the
/// gearing leaves that figure.
#[test]
fn a_vehicles_own_pedal_figure_finds_its_full_throttle() {
    let home = Home::new("pedal");
    home.ok(&["garage", VIN, "1989 Made-up Truck"]);
    let text = pull_drive(true, |_| 0.84)
        .replace(",82.0,95.0,", ",60.0,70.0,")
        .replace(
            "# adapter: made-up adapter\n",
            "# adapter: made-up adapter\n# vehicle: 1989 Made-up Truck\n",
        );
    std::fs::write(home.logs().join("pull.csv"), text).unwrap();
    let out = home.ok(&["logs", "wot", "pull.csv"]);
    assert!(
        out.contains("No full-throttle stretch") && out.contains("icarus garage pedal 62"),
        "{out}"
    );
    let out = home.ok(&["garage", "pedal", VIN, "62"]);
    assert!(out.contains("floored from 62 % on"), "{out}");
    home.ok(&["garage", "gears", VIN, "3.5", "2.0", "1.0"]);
    home.ok(&["garage", "gears", VIN, "off"]);
    let out = home.ok(&["garage", "pedal", VIN]);
    assert!(out.contains("floored from 62 % on"), "{out}");
    let out = home.ok(&["logs", "wot", "pull.csv"]);
    assert!(
        out.contains("1 full-throttle stretch (accelerator pedal 62 % or more"),
        "{out}"
    );
    // a recording that names no vehicle goes by the general figure, unless told whose it is
    let text = std::fs::read_to_string(home.logs().join("pull.csv")).unwrap();
    let nameless = text.replace("# vehicle: 1989 Made-up Truck\n", "");
    std::fs::write(home.logs().join("old.csv"), nameless).unwrap();
    let out = home.ok(&["logs", "wot", "old.csv"]);
    assert!(out.contains("No full-throttle stretch"), "{out}");
    let out = home.ok(&["logs", "wot", "old.csv", "--vin", VIN]);
    assert!(out.contains("1 full-throttle stretch"), "{out}");
    let out = home.ok(&["garage", "pedal", VIN, "off"]);
    assert!(out.contains("from 90 % on"), "{out}");
}

/// ICA-119: the ratios entered with `icarus garage gears` (kept in the vehicle's gearing.toml) give each row's gear in
/// `icarus logs derived`, with vacuum and AFR worked by hand; without ratios no gear is guessed; a recording holding
/// the transmission's own gear value shows that as the gear in use.
#[test]
fn gears_entered_in_the_garage_and_derived_values_through_the_command() {
    let home = Home::new("derived");
    home.ok(&["garage", VIN, "1989 Made-up Truck"]);
    // five gears, a 4.00 axle, a tire turning 600 times a mile: 60 mph is 600 wheel rpm and 2400 at the driveshaft
    let held = [
        (2100.0, 15.0),
        (2400.0, 30.0),
        (2520.0, 45.0),
        (2400.0, 60.0),
        (1800.0, 60.0),
    ];
    let truck = Some("1989 Made-up Truck");
    std::fs::write(
        home.logs().join("gears.csv"),
        gear_drive(truck, &held, None),
    )
    .unwrap();
    std::fs::write(home.logs().join("whose.csv"), gear_drive(None, &held, None)).unwrap();
    // nothing entered yet: vacuum and AFR are worked out, the gear is not, and why is said
    let out = home.ok(&["logs", "derived", "gears.csv", "--vin", VIN]);
    assert!(
        out.contains("Manifold vacuum (barometric less manifold pressure): 19.5 to 19.5 inHg (66 to 66 kPa) over 20 readings, about one every 0.5 s."),
        "{out}"
    );
    assert!(
        out.contains("AFR (lambda x 14.7): commanded 12.5 to 12.5, mean 12.5. AFR here is lambda x 14.7, gasoline's scale")
            && out.contains("E10 is chemically correct near 14.1"),
        "{out}"
    );
    assert!(
        out.contains(
            "Gear in use: not worked out: no transmission ratios entered for this vehicle"
        ),
        "{out}"
    );
    let out = home.ok(&["garage", "gears", VIN]);
    assert!(out.contains("no gearing entered yet"), "{out}");
    let out = home.ok(&[
        "garage",
        "gears",
        VIN,
        "3.5",
        "2.0",
        "1.4",
        "1.0",
        "0.75",
        "--axle",
        "4.0",
        "--revs-per-mile",
        "600",
    ]);
    assert!(
        out.contains("saved: 5 gears (3.5, 2, 1.4, 1, 0.75), axle 4, 600 revs/mile."),
        "{out}"
    );
    // no tires are saved for this vehicle: the speed reading is used as it is, and that is said, not passed over
    let as_read = "Note: no tires are saved for this vehicle (icarus garage tires), so its speed reading is used as it is";
    assert!(out.contains(as_read), "{out}");
    let file = home
        .path()
        .join("Documents/Icarus/Vehicles/1989 Made-up Truck/gearing.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("transmission = [3.5, 2.0, 1.4, 1.0, 0.75]") && text.contains("axle = 4.0"),
        "{text}"
    );
    // the VIN left out: the garage's one vehicle
    let out = home.ok(&["garage", "gears"]);
    assert!(
        out.contains("5 gears (3.5, 2, 1.4, 1, 0.75)")
            && out.contains("gear 4 (1): 2400 rpm at 60 mph")
            && out.contains("gear 5 (0.75): 1800 rpm at 60 mph")
            && out.contains("within 2 % of its own for 3 rows in a row")
            && out.contains("reads as the lower one")
            && out.contains(as_read),
        "{out}"
    );
    // the recording's own vehicle (its `# vehicle:` line), no --vin needed: each gear held 2 s, named by ratio
    let out = home.ok(&["logs", "derived", "gears.csv"]);
    for line in [
        "Gear by ratio (this recording holds no gear value from the transmission itself)",
        "| 1 | 3.5 | 2 s |",
        "| 2 | 2 | 2 s |",
        "| 3 | 1.4 | 2 s |",
        "| 4 | 1 | 2 s |",
        "| 5 | 0.75 | 2 s |",
        "| between gears or converter slipping | | 0 s |",
        "the ratio alone cannot tell them apart",
        as_read,
    ] {
        assert!(out.contains(line), "{line}: {out}");
    }
    // the transmission's own gear value in the recording is the gear in use: here it says fifth throughout, while the
    // ratio held each of the five gears in turn, and the rows where the two differ are counted
    std::fs::write(
        home.logs().join("reported.csv"),
        gear_drive(truck, &held, Some(5)),
    )
    .unwrap();
    let out = home.ok(&["logs", "derived", "reported.csv"]);
    assert!(
        out.contains(
            "Gear in use, as the transmission reports it (the recording's \"gear (701 22 1F11)\"):"
        ) && out.contains("| 5 | 0.75 | 10 s |")
            && out.contains("It named a gear in 20 rows: the transmission's in 4, ANOTHER in 16"),
        "{out}"
    );
    // a recording that does not say which vehicle it is from: no gear, said
    let out = home.ok(&["logs", "derived", "whose.csv"]);
    assert!(
        out.contains("which vehicle this recording is from is not known"),
        "{out}"
    );
    // ratios out of order are a typo: refused, the file as it was
    let (ok, _, err) = home.run(&["garage", "gears", VIN, "3.5", "2.0", "2.4"]);
    assert!(
        !ok && err.contains("the ratios go first gear first"),
        "{err}"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    home.ok(&["garage", "gears", VIN, "off"]);
    assert!(!file.exists());
}

/// A made-up warm, closed-loop drive naming a calibration (or none), with this timing.
fn calibrated(began: &str, calibration: Option<&str>, timing: f64) -> String {
    let mut s = format!("# adapter: made-up adapter\n# began: {began}\n");
    if let Some(c) = calibration {
        s.push_str(&format!("# calibration: {c}\n"));
    }
    s.push_str(
        "time_s,\"Engine speed [rpm]\",\"Engine load [%]\",\"Timing advance [° before TDC]\",\"Mass air flow [g/s]\",\
         \"Short-term fuel trim, bank 1 [%]\",\"Long-term fuel trim, bank 1 [%]\",\"Coolant temperature [°C]\",\
         \"Commanded lambda [λ]\"\n",
    );
    for i in 0..12 {
        s.push_str(&format!(
            "{:.1},2200,70,{timing:.1},20,1.0,-4.0,90,1.00\n",
            i as f64 * 0.5
        ));
    }
    s
}

/// ICA-113: drives pooled by the calibration each names, the one that ran first measured against, a drive whose read
/// came back in part (a module not read) pooled with the whole set it is a part of; a vehicle's kept calibrations
/// listed.
#[test]
fn drives_by_calibration_through_the_command() {
    let home = Home::new("calibration");
    let logs = home.logs();
    const STOCK: &str = "7E8 MADE-UP-CAL (CVN AAAA0000); 7E9 MADE-UP-T";
    const TUNED: &str = "7E8 MADE-UP-CAL (CVN BBBB0000); 7E9 MADE-UP-T";
    for (name, began, calibration, timing) in [
        ("tuned-1.csv", "2026-11-20 08:00:00", Some(TUNED), 20.0),
        ("stock-1.csv", "2026-11-01 08:00:00", Some(STOCK), 25.0),
        ("tuned-2.csv", "2026-11-21 08:00:00", Some(TUNED), 20.0),
        // the transmission module answered late that day: the same tune, read in part
        (
            "tuned-3.csv",
            "2026-11-22 08:00:00",
            Some("7E8 MADE-UP-CAL (CVN BBBB0000); 7E9 (not read)"),
            20.0,
        ),
        ("old.csv", "2026-10-01 08:00:00", None, 30.0),
    ] {
        std::fs::write(logs.join(name), calibrated(began, calibration, timing)).unwrap();
    }
    let out = home.ok(&["logs", "compare", "--by-calibration"]);
    // the stock calibration ran first: it is the one measured against; the three tuned drives are one pool, the one
    // read in part among them, not a third calibration
    let (stock, tuned) = (
        out.find(&format!("1. {STOCK}")).expect(&out),
        out.find(&format!("2. {TUNED}")).expect(&out),
    );
    assert!(stock < tuned, "{out}");
    assert!(
        out.contains("tuned-1.csv, tuned-2.csv, tuned-3.csv") && !out.contains("(not read)"),
        "{out}"
    );
    assert!(
        out.contains("25.0° (12 rows)") && out.contains("20.0° (36 rows)") && out.contains("-5.0°"),
        "{out}"
    );
    assert!(
        out.contains("Left out, naming no calibration: old.csv"),
        "{out}"
    );
    // each drive of a plain comparison is shown with the calibration it names
    let out = home.ok(&["logs", "compare", "stock-1.csv", "tuned-1.csv"]);
    assert!(
        out.contains(&format!("calibration {STOCK}"))
            && out.contains(&format!("calibration {TUNED}")),
        "{out}"
    );
    let (ok, _, err) = home.run(&[
        "logs",
        "compare",
        "--by-calibration",
        "tuned-1.csv",
        "tuned-3.csv",
        "old.csv",
    ]);
    assert!(
        !ok && err.contains(&format!(
            "needs drives on two calibrations or more; found one, {TUNED}"
        )) && err.contains("1 recording naming no calibration"),
        "{err}"
    );
    // the vehicle's folder: what its modules reported, with when
    home.ok(&["garage", VIN, "1989 Made-up Truck"]);
    let out = home.ok(&["garage", "calibrations", VIN]);
    assert!(out.contains("no calibration kept yet"), "{out}");
    let dir = home
        .path()
        .join("Documents/Icarus/Vehicles/1989 Made-up Truck");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("vehicle.toml"),
        format!("vin = \"{VIN}\"\nname = \"1989 Made-up Truck\"\n"),
    )
    .unwrap();
    std::fs::write(
        dir.join("calibrations.toml"),
        "[[calibration]]\nfirst_seen = \"2026-11-01 08:00:00\"\nlast_seen = \"2026-11-05 17:30:00\"\nname = \"stock\"\n\n\
         [[calibration.module]]\nmodule = \"7E8\"\nids = [\"MADE-UP-CAL\"]\ncvns = [\"AAAA0000\"]\n\n\
         [[calibration]]\nfirst_seen = \"2026-11-20 08:00:00\"\nlast_seen = \"2026-11-21 09:00:00\"\n\n\
         [[calibration.module]]\nmodule = \"7E8\"\nids = [\"MADE-UP-CAL\"]\ncvns = [\"BBBB0000\"]\n",
    )
    .unwrap();
    let out = home.ok(&["garage", "calibrations"]);
    assert!(
        out.contains("stock: MADE-UP-CAL (CVN AAAA0000), first seen 2026-11-01 08:00:00, last 2026-11-05 17:30:00\n")
            && out.contains(
                "MADE-UP-CAL (CVN BBBB0000), first seen 2026-11-20 08:00:00, last 2026-11-21 09:00:00  (the one last seen)"
            ),
        "{out}"
    );
}

/// ICA-119 live: `icarus obd live --derived` on the simulated vehicle adds the derived columns the values asked for
/// give, each AFR named as lambda x 14.7 with what that is said once, and no gear column for a vehicle with no ratios
/// entered.
/// A definition written for this test in the layout XDF files use: "Fuel map", 2 x 3, its columns engine speed
/// breakpoints and its rows load breakpoints, both stored in the image; and a single value.
const MAP_DEF: &str = r#"<XDFFORMAT version="1.70">
  <XDFHEADER>
    <deftitle>Made up</deftitle>
    <BASEOFFSET offset="0" subtract="0" />
    <DEFAULTS datasizeinbits="8" sigdigits="2" outputtype="1" signed="0" lsbfirst="0" float="0" />
  </XDFHEADER>
  <XDFTABLE uniqueid="0x20">
    <title>Fuel map</title>
    <XDFAXIS id="x">
      <EMBEDDEDDATA mmedaddress="0x00" mmedelementsizebits="8" mmedcolcount="3" />
      <indexcount>3</indexcount>
      <units>rpm</units>
      <decimalpl>0</decimalpl>
      <MATH equation="X*100"><VAR id="X" /></MATH>
    </XDFAXIS>
    <XDFAXIS id="y">
      <EMBEDDEDDATA mmedaddress="0x08" mmedelementsizebits="8" mmedrowcount="2" />
      <indexcount>2</indexcount>
      <units>%</units>
      <decimalpl>0</decimalpl>
      <MATH equation="X"><VAR id="X" /></MATH>
    </XDFAXIS>
    <XDFAXIS id="z">
      <EMBEDDEDDATA mmedaddress="0x10" mmedelementsizebits="8" mmedrowcount="2" mmedcolcount="3" />
      <MATH equation="X"><VAR id="X" /></MATH>
    </XDFAXIS>
  </XDFTABLE>
  <XDFCONSTANT uniqueid="0x30">
    <title>Rev limit</title>
    <EMBEDDEDDATA mmedaddress="0x18" mmedelementsizebits="8" />
    <MATH equation="X*100"><VAR id="X" /></MATH>
  </XDFCONSTANT>
</XDFFORMAT>"#;

/// ICA-120 through the command: a made-up recording counted on a made-up definition's map (columns at 1000, 2000 and
/// 3000 rpm, rows at 20 and 60 % load, read from a made-up image), a derived value averaged in each cell with the
/// minimum of readings, the readings past the axes said and left out unless `--clamp` asks for the edge cells (the
/// reading with the engine stopped stays out of them), each axis with its unit. The axes are written the way some
/// files write them, the row axis as rows.
#[test]
fn a_drive_on_a_tables_own_axes_through_the_command() {
    let home = Home::new("histogram");
    let def = home.path().join("made-up.xdf");
    let image = home.path().join("made-up.img");
    std::fs::write(&def, MAP_DEF).unwrap();
    let mut bytes = vec![0u8; 0x20];
    bytes[0x00..0x03].copy_from_slice(&[10, 20, 30]);
    bytes[0x08..0x0A].copy_from_slice(&[20, 60]);
    std::fs::write(&image, bytes).unwrap();
    std::fs::write(
        home.logs().join("drive.csv"),
        "time_s,\"Engine speed [rpm]\",\"Engine load [%]\",\"Short-term fuel trim, bank 1 [%]\",\"Long-term fuel trim, bank 1 [%]\"\n\
         0,1000,20,2,1\n\
         1,1200,25,4,1\n\
         2,2000,58,-3,1\n\
         3,3000,60,5,1\n\
         4,4000,60,7,1\n\
         5,,60,7,1\n\
         6,0,0,0,1\n",
    )
    .unwrap();
    let (def, image) = (def.to_str().unwrap(), image.to_str().unwrap());
    let base = ["logs", "histogram", "drive.csv", image, def, "Fuel map"];
    let run = |more: &[&str]| home.run(&[&base[..], more].concat());
    let (ok, out, err) = run(&[
        "--x",
        "engine speed",
        "--y",
        "engine load",
        "--value",
        "total fuel trim, bank 1",
        "--min-hits",
        "2",
    ]);
    assert!(ok, "{out}{err}");
    assert!(out.starts_with("# drive.csv on \"Fuel map\"\n"), "{out}");
    assert!(
        out.contains(
            "Columns: Engine speed [rpm] on 3 breakpoints, 1000 to 3000 rpm. Rows: Engine load [%] on 2 breakpoints, \
             20 to 60 %. "
        ),
        "{out}"
    );
    assert!(
        out.contains(
            "7 readings: 4 in the table, 1 past the ends of its axes (left out), 1 with no reading of an axis, and 1 \
             left out as the drive summary leaves them out of its trims: 0 warming up with the engine running (coolant \
             under 70 °C, 158 °F), 0 in fuel cut while coasting, 1 with the engine at 400 rpm or under"
        ),
        "{out}"
    );
    assert!(
        out.contains("|  | 1000 | 2000 | 3000 |\n|---|---:|---:|---:|\n| 20 | 2 | 0 | 0 |\n| 60 | 0 | 1 | 1 |\n"),
        "{out}"
    );
    // short + long term: (3 + 5) / 2 in the one cell with two readings; one reading is under the minimum
    assert!(
        out.contains(
            "## Total fuel trim, bank 1 [%]: the mean in each cell (2 readings of it or more)\n\n\
             |  | 1000 | 2000 | 3000 |\n|---|---:|---:|---:|\n| 20 | 4.00 |  |  |\n| 60 |  |  |  |\n"
        ),
        "{out}"
    );
    let (ok, out, err) = run(&["--x", "engine speed", "--y", "engine load", "--clamp"]);
    assert!(ok, "{out}{err}");
    assert!(
        out.contains("5 in the table, 1 past the ends of its axes (counted in the edge cells)"),
        "{out}"
    );
    assert!(out.contains("| 60 | 0 | 1 | 2 |"), "{out}");
    assert!(!out.contains("the mean"), "{out}");
    // what cannot be done says why, and prints no table
    let fails = |more: &[&str], why: &str| {
        let (ok, out, err) = run(more);
        assert!(!ok && out.is_empty(), "{more:?}: {out}");
        assert!(err.contains(why), "{more:?}: {err}");
    };
    fails(
        &["--x", "engine speed"],
        "\"Fuel map\" has 2 rows: say which column of the recording goes along them with --y NAME",
    );
    fails(
        &["--x", "engine speed", "--y", "boost"],
        "the recording has no column named \"boost\"",
    );
    fails(
        &[
            "--x",
            "engine speed",
            "--y",
            "engine load",
            "--min-hits",
            "0",
        ],
        "--min-hits needs a whole number of readings, 1 or more",
    );
    let (ok, _, err) = home.run(&["logs", "histogram", "drive.csv", image, def, "Rev limit"]);
    assert!(
        !ok && err.contains("a histogram needs a map or a curve"),
        "{err}"
    );
    let (ok, _, err) = home.run(&["logs", "histogram", "drive.csv"]);
    assert!(
        !ok && err.contains("usage: icarus logs histogram FILE"),
        "{err}"
    );
}

#[test]
fn live_values_get_their_derived_columns() {
    let home = Home::new("live");
    let (ok, out, err) = home.run(&[
        "obd",
        "live",
        "--adapter",
        "sim",
        "0C",
        "0D",
        "06",
        "07",
        "44",
        "--count",
        "1",
        "--derived",
    ]);
    assert!(ok, "{out}{err}");
    let mut lines = out.lines();
    let head = lines.next().unwrap();
    assert!(
        head.ends_with("AFR (lambda x 14.7), commanded [:1], Total fuel trim, bank 1 [%]"),
        "{head}"
    );
    assert!(!head.contains("Gear"), "{head}");
    assert!(
        err.contains("no gear column: no transmission ratios entered"),
        "{err}"
    );
    assert!(
        err.contains("AFR here is lambda x 14.7, gasoline's scale")
            && err.contains("E10 is chemically correct near 14.1"),
        "{err}"
    );
    // the row: the trims' sum and lambda x 14.7, from the values in the same row
    let row: Vec<f64> = lines
        .next()
        .unwrap()
        .split(", ")
        .map(|c| c.parse().unwrap())
        .collect();
    let [_, _, _, short, long, lambda, afr, total] = row.as_slice() else {
        panic!("{row:?}")
    };
    // each cell is printed to two decimals: lambda's rounding is worth up to 0.005 x 14.7 of AFR
    assert!((afr - lambda * 14.7).abs() < 0.08, "{row:?}");
    assert!((total - (short + long)).abs() < 0.02, "{row:?}");
}
