//! ICA-143 through the command itself, in a home of the test's own (HOME and the XDG folders in a temp folder, removed
//! after), so nothing of the real home is read or written. The images are made up for the test (a few hundred bytes of
//! 0xFF with IDs planted in them); the VIN is made up (the textbook example from the check-digit rules) and the
//! calibration IDs are the simulated vehicle's and made-up ones: no vehicle or ECU of mine.

use std::path::{Path, PathBuf};
use std::process::Command;

const VIN: &str = "1M8GDM9AXKP042788";
const SIM_VIN: &str = "5TFICARUSSIM00001";

struct Home(PathBuf);

impl Home {
    fn new(tag: &str) -> Home {
        let dir = std::env::temp_dir().join(format!(
            "icarus-image-cli-{tag}-{}-{:?}",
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

    fn run(&self, args: &[&str]) -> (bool, String, String) {
        let o = Command::new(env!("CARGO_BIN_EXE_icarus"))
            .args(args)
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

    fn ok(&self, args: &[&str]) -> String {
        let (ok, out, err) = self.run(args);
        assert!(ok, "{args:?}: {out}{err}");
        out
    }

    /// Every file under the home, with its bytes: what the test compares before and after a command.
    fn files(&self) -> Vec<(PathBuf, Vec<u8>)> {
        fn walk(d: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
            for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else {
                    out.push((p.clone(), std::fs::read(&p).unwrap_or_default()));
                }
            }
        }
        let mut v = vec![];
        walk(self.path(), &mut v);
        v.sort();
        v
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A made-up image: 0x200 bytes of 0xFF, `put` written at each offset.
fn image(put: &[(usize, &[u8])]) -> Vec<u8> {
    let mut b = vec![0xFFu8; 0x200];
    for (at, what) in put {
        b[*at..at + what.len()].copy_from_slice(what);
    }
    b
}

const SIM_CALIBRATIONS: &str = "[[calibration]]\nfirst_seen = \"2026-11-29 14:30:05\"\nlast_seen = \"2026-11-30 08:10:41\"\n\n\
     [[calibration.module]]\nmodule = \"7E8\"\nids = [\"ICARUS-SIM-CAL01\"]\ncvns = [\"1CA50F3E\"]\n\n\
     [[calibration.module]]\nmodule = \"7E9\"\nids = [\"ICARUS-SIM-TCM01\"]\n";

/// ICA-143's done: an image with the simulated vehicle's calibration ID planted at a known offset is reported as holding
/// it, with the offset (only the ID compared); one without it holds none of its IDs; before any calibration is kept,
/// that is said.
/// Size, CRC-32, the runs shaped like calibration IDs and part numbers with their offsets, and the family unknown are
/// shown too; nothing is written.
#[test]
fn an_image_is_the_simulated_vehicles_calibration_or_not() {
    let home = Home::new("id");
    let with = home.path().join("with.bin");
    let without = home.path().join("without.bin");
    std::fs::write(
        &with,
        image(&[(0x123, b"ICARUS-SIM-CAL01\0"), (0x180, b"89661-TEST0")]),
    )
    .unwrap();
    std::fs::write(&without, image(&[(0x40, b"MADE-UP-CAL9\0")])).unwrap();
    let with = with.display().to_string();
    let without = without.display().to_string();

    // nothing kept for it yet
    let out = home.ok(&["image", "id", &with, "--vehicle", SIM_VIN]);
    assert!(
        out.contains("no calibration ID of this vehicle is kept yet"),
        "{out}"
    );

    let sim = home.path().join("state/icarus/sim");
    std::fs::create_dir_all(&sim).unwrap();
    std::fs::write(sim.join("calibrations.toml"), SIM_CALIBRATIONS).unwrap();
    let before = home.files();
    let out = home.ok(&["image", "id", &with, "--vehicle", SIM_VIN]);
    assert!(out.contains("512 bytes (0x200), CRC-32 "), "{out}");
    assert!(
        out.contains("Shaped like calibration IDs: ICARUS-SIM-CAL01 at 0x123"),
        "{out}"
    );
    assert!(
        out.contains("Shaped like Toyota part numbers (8966x): 89661-TEST0 at 0x180"),
        "{out}"
    );
    assert!(out.contains("ECU family: unknown"), "{out}");
    assert!(
        out.contains(&format!(
            "Judged against the simulated vehicle ({SIM_VIN}): holds this vehicle's calibration ID ICARUS-SIM-CAL01 \
             (reported by 7E8) at 0x123, of the calibration last seen (2026-11-30 08:10:41); only the ID is compared, \
             not the rest of the file"
        )),
        "{out}"
    );
    let out = home.ok(&["image", "id", &without, "--vehicle", SIM_VIN]);
    assert!(
        out.contains(&format!(
            "Judged against the simulated vehicle ({SIM_VIN}): none of this vehicle's calibration IDs \
             (ICARUS-SIM-CAL01, ICARUS-SIM-TCM01) is in the file as text"
        )),
        "{out}"
    );
    // without a vehicle: what the file says, and how to ask whose it is
    let out = home.ok(&["image", "id", &without]);
    assert!(
        out.contains("MADE-UP-CAL9 at 0x40") && out.contains("--vehicle VIN"),
        "{out}"
    );
    assert_eq!(home.files(), before, "image id writes nothing");

    // refused: a folder (not a regular file), a VIN that names no vehicle, a missing file
    let (ok, _, err) = home.run(&["image", "id", &home.path().display().to_string()]);
    assert!(!ok && err.contains("not a regular file"), "{err}");
    let (ok, _, err) = home.run(&["image", "id", &with, "--vehicle", "00000000000000000"]);
    assert!(!ok && err.contains("blank or not a VIN"), "{err}");
    let (ok, _, err) = home.run(&["image", "id", "missing.bin"]);
    assert!(!ok && err.contains("missing.bin"), "{err}");
}

/// ICA-143's done: a vehicle folder's images (OEM tunes and Custom tunes) listed with the calibration IDs found in
/// them and whose calibration each is; a version file beside them left out; nothing written.
#[test]
fn a_vehicle_folders_images_are_listed_with_their_calibration_ids() {
    let home = Home::new("list");
    let out = home.ok(&["image", "list"]);
    assert!(
        out.contains("No vehicle folders in the garage yet"),
        "{out}"
    );
    let dir = home
        .path()
        .join("Documents/Icarus/Vehicles/1989 Made-up Truck");
    for f in ["OEM tunes", "Custom tunes"] {
        std::fs::create_dir_all(dir.join(f)).unwrap();
    }
    std::fs::write(
        dir.join("vehicle.toml"),
        format!("vin = \"{VIN}\"\nname = \"1989 Made-up Truck\"\n"),
    )
    .unwrap();
    std::fs::write(
        dir.join("calibrations.toml"),
        "[[calibration]]\nfirst_seen = \"2026-11-01 08:00:00\"\nlast_seen = \"2026-11-05 17:30:00\"\n\n\
         [[calibration.module]]\nmodule = \"7E8\"\nids = [\"MADE-UP-CAL1\"]\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("OEM tunes/stock.bin"),
        image(&[(0x20, b"MADE-UP-CAL1\0")]),
    )
    .unwrap();
    std::fs::write(
        dir.join("Custom tunes/borrowed.bin"),
        image(&[(0x64, b"ANOTHER-CAL9\0")]),
    )
    .unwrap();
    std::fs::write(
        dir.join("Custom tunes/stock.bin.tow.version.toml"),
        "made up",
    )
    .unwrap();
    let before = home.files();
    for args in [vec!["image", "list"], vec!["image", "list", VIN]] {
        let out = home.ok(&args);
        assert!(
            out.starts_with(&format!("{VIN} (1989 Made-up Truck)\n")),
            "{out}"
        );
        assert!(
            out.contains("  OEM tunes/stock.bin: 512 bytes, CRC-32 ")
                && out.contains(
                    "; calibration IDs MADE-UP-CAL1 at 0x20\n    holds this vehicle's calibration ID MADE-UP-CAL1"
                ),
            "{out}"
        );
        assert!(
            out.contains("  Custom tunes/borrowed.bin: 512 bytes, CRC-32 ")
                && out.contains(
                    "; calibration IDs ANOTHER-CAL9 at 0x64\n    none of this vehicle's calibration IDs \
                     (MADE-UP-CAL1) is in the file as text"
                ),
            "{out}"
        );
        assert!(!out.contains("version.toml"), "{out}");
    }
    // image id on a file in the folder: judged against that vehicle, named, without --vehicle
    let stock = dir.join("OEM tunes/stock.bin").display().to_string();
    let out = home.ok(&["image", "id", &stock]);
    assert!(
        out.contains(&format!(
            "Judged against 1989 Made-up Truck ({VIN}): holds this vehicle's calibration ID MADE-UP-CAL1"
        )),
        "{out}"
    );
    assert_eq!(home.files(), before, "image list writes nothing");
    let (ok, _, err) = home.run(&["image", "list", SIM_VIN]);
    assert!(!ok && err.contains("no folder in the garage"), "{err}");
    // made up from VIN, its last digit changed (its check digit is not even valid): no vehicle at all
    let (ok, _, err) = home.run(&["image", "list", "1M8GDM9AXKP042789"]);
    assert!(!ok && err.contains("has no folder in the garage"), "{err}");
}
