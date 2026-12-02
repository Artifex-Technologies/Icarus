//! Which vehicle's calibration ID an image holds (ICA-143): never-brick rule 2's check, on files only. An image holds
//! this vehicle's calibration ID when one of the IDs its modules have reported (OBD-II service 09, kept by ICA-113 in
//! its `calibrations.toml`) lies in the file as text, whole (`icarus_core::identity::find`). Only the ID is compared,
//! not the rest of the file. A kept ID too short or too plain to be told from a map's numbers ("0", "00000000": not
//! `identity::calibration_shaped`) is not looked for, and that is said. With it, what the file says of itself
//! (`icarus_core::identity`), and each vehicle folder's images listed with the calibration IDs found in them.
//!
//! Read only: nothing here writes a file or makes a folder (a vehicle's folder is found among the garage's, never made;
//! the simulated vehicle's calibrations are read from the state folder's `sim`, where a connection keeps them), and no
//! vehicle is asked anything.

use crate::calibration::{self, History};
use icarus_core::identity::{self, Identity};
use std::path::{Path, PathBuf};

/// What an image is to a vehicle, by its kept calibration IDs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// No calibration ID of the vehicle that can be looked for is kept.
    NoneKept,
    /// One of its kept calibration IDs is in the file.
    This {
        id: String,
        /// The module that reported it, by the ID it answers from ("7E8").
        module: String,
        offsets: Vec<usize>,
        /// Whether it is of the set last seen (else an earlier set: the vehicle was flashed since).
        latest: bool,
        /// When the set it is of was last seen.
        last_seen: String,
    },
    /// It has calibration IDs kept and none of them is in the file.
    NotThis { ids: Vec<String> },
}

/// A verdict, and the kept IDs not looked for (too short or too plain).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Judgment {
    pub verdict: Verdict,
    pub skipped: Vec<String>,
}

impl Judgment {
    pub fn words(&self) -> String {
        let said = match &self.verdict {
            Verdict::NoneKept if self.skipped.is_empty() => {
                "no calibration ID of this vehicle is kept yet (Icarus keeps them each time it connects: the window, \
                 icarus record)"
                    .to_string()
            }
            Verdict::NoneKept => {
                "no calibration ID of this vehicle that can be looked for is kept".to_string()
            }
            Verdict::This {
                id,
                module,
                offsets,
                latest,
                last_seen,
            } => format!(
                "holds this vehicle's calibration ID {id} (reported by {module}) at {}, of {}; only the ID is compared, \
                 not the rest of the file",
                offsets
                    .iter()
                    .map(|o| format!("0x{o:X}"))
                    .collect::<Vec<_>>()
                    .join(", "),
                if *latest {
                    format!("the calibration last seen ({last_seen})")
                } else {
                    format!("an earlier calibration, last seen {last_seen}: the vehicle runs another one now")
                }
            ),
            Verdict::NotThis { ids } => format!(
                "none of this vehicle's calibration IDs ({}) is in the file as text",
                ids.join(", ")
            ),
        };
        let skipped: String = self
            .skipped
            .iter()
            .map(|s| format!("; ID \"{s}\" too short or generic to look for"))
            .collect();
        format!("{said}{skipped}")
    }
}

/// What the image `bytes` is to a vehicle whose calibrations are `h`: the set last seen looked for first, then the
/// others, the most recently seen first; the first ID found in the file decides. Only IDs shaped like calibration IDs
/// are looked for; the others are named in `skipped`.
pub fn judge(bytes: &[u8], h: &History) -> Judgment {
    let latest = h.latest().map(|s| calibration::label(&s.modules));
    let mut sets: Vec<&calibration::Seen> = h.seen.iter().collect();
    sets.sort_by(|a, b| {
        let is_latest = |s: &calibration::Seen| Some(calibration::label(&s.modules)) == latest;
        is_latest(b)
            .cmp(&is_latest(a))
            .then(b.last_seen.cmp(&a.last_seen))
    });
    let (mut ids, mut skipped): (Vec<String>, Vec<String>) = (vec![], vec![]);
    let mut found = None;
    for s in &sets {
        for m in &s.modules {
            for id in m.ids.iter().map(|i| i.trim()).filter(|i| !i.is_empty()) {
                if !identity::calibration_shaped(id) {
                    if !skipped.iter().any(|x| x == id) {
                        skipped.push(id.to_string());
                    }
                    continue;
                }
                let offsets = identity::find(bytes, id);
                if found.is_none() && !offsets.is_empty() {
                    found = Some(Verdict::This {
                        id: id.to_string(),
                        module: m.module.clone(),
                        offsets,
                        latest: Some(calibration::label(&s.modules)) == latest,
                        last_seen: s.last_seen.clone(),
                    });
                }
                if !ids.iter().any(|x| x == id) {
                    ids.push(id.to_string());
                }
            }
        }
    }
    let verdict = match found {
        Some(v) => v,
        None if ids.is_empty() => Verdict::NoneKept,
        None => Verdict::NotThis { ids },
    };
    Judgment { verdict, skipped }
}

/// A vehicle an image is judged against: its VIN, where its calibrations are kept, and its garage folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Vehicle {
    pub vin: String,
    /// The folder its `calibrations.toml` is in: its garage folder, the state folder's `sim` for the simulated vehicle;
    /// None when it has none.
    pub calibrations: Option<PathBuf>,
    /// Its folder in the garage, when it has one.
    pub folder: Option<PathBuf>,
}

impl Vehicle {
    /// The vehicle as it is named: its folder's name with the VIN, "the simulated vehicle", or the VIN alone.
    pub fn name(&self) -> String {
        match (&self.folder, self.vin == crate::sim::VIN) {
            (Some(d), _) => format!(
                "{} ({})",
                d.file_name()
                    .map(|f| f.to_string_lossy().into_owned())
                    .unwrap_or_default(),
                self.vin
            ),
            (None, true) => format!("the simulated vehicle ({})", self.vin),
            (None, false) => self.vin.clone(),
        }
    }

    /// What `bytes` is to this vehicle, by its kept calibrations. A history that does not read is an error, not "none
    /// kept".
    pub fn judge(&self, bytes: &[u8]) -> Result<Judgment, String> {
        let h = match &self.calibrations {
            Some(d) => calibration::load(d)?,
            None => History::default(),
        };
        Ok(judge(bytes, &h))
    }
}

/// `vin` as a vehicle an image can be judged against: the simulated vehicle's (its calibrations in the state folder's
/// `sim`), or one that names a vehicle (`garage::storable`), with its folder in the garage `lib` when it has one (the
/// first by name, should two folders give one VIN); anything else refused with the reason.
pub fn by_vin_in(lib: &Path, vin: &str) -> Result<Vehicle, String> {
    let v = vin.trim().to_uppercase();
    if v == crate::sim::VIN {
        return Ok(Vehicle {
            calibrations: crate::audit::path().and_then(|p| p.parent().map(|d| d.join("sim"))),
            folder: None,
            vin: v,
        });
    }
    crate::garage::unsavable(&v)?;
    let folder = crate::garage::vehicles_in(lib)
        .into_iter()
        .find(|(x, _, _)| *x == v)
        .map(|(_, _, d)| d);
    Ok(Vehicle {
        vin: v,
        calibrations: folder.clone(),
        folder,
    })
}

/// `by_vin_in` for the garage on this computer.
pub fn by_vin(vin: &str) -> Result<Vehicle, String> {
    by_vin_in(&crate::garage::library(), vin)
}

/// The folders of a vehicle's folder whose files are images.
pub const IMAGE_FOLDERS: [&str; 2] = ["OEM tunes", "Custom tunes"];

/// The vehicle whose folder in the garage `lib` holds `image` in its OEM tunes or Custom tunes, both paths taken as
/// they are on the disk (symbolic links and `..` resolved): that folder's vehicle, its calibrations read from that
/// folder (two folders giving one VIN each keep their own).
pub fn owner_of_in(lib: &Path, image: &Path) -> Option<Vehicle> {
    let at = std::fs::canonicalize(image).ok()?;
    let parent = at.parent()?;
    crate::garage::vehicles_in(lib)
        .into_iter()
        .find(|(_, _, d)| {
            IMAGE_FOLDERS
                .iter()
                .any(|f| std::fs::canonicalize(d.join(f)).is_ok_and(|c| c.as_path() == parent))
        })
        .map(|(vin, _, d)| Vehicle {
            vin,
            calibrations: Some(d.clone()),
            folder: Some(d),
        })
}

/// `owner_of_in` for the garage on this computer.
pub fn owner_of(image: &Path) -> Option<Vehicle> {
    owner_of_in(&crate::garage::library(), image)
}

/// One image in a vehicle's folder, and what it is (or why it was not read).
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    /// Its folder ("OEM tunes") and name.
    pub folder: &'static str,
    pub name: String,
    pub read: Result<(Identity, Judgment), String>,
}

/// A vehicle in the garage and its images.
#[derive(Clone, Debug, PartialEq)]
pub struct VehicleImages {
    pub vin: String,
    pub name: Option<String>,
    pub dir: PathBuf,
    /// Why its calibrations could not be read, when they could not (each image then says not whose it is).
    pub calibrations: Result<(), String>,
    pub images: Vec<Listed>,
}

/// The images of each vehicle in the garage `lib` (only `vin`'s, when given): every file in its OEM tunes and Custom
/// tunes but the `.toml` files kept beside images (versions, sidecars), each read (`identity::read`: a regular file
/// within the limit) and judged by the calibrations kept in that folder.
pub fn list_in(lib: &Path, vin: Option<&str>) -> Result<Vec<VehicleImages>, String> {
    let want = vin.map(|v| by_vin_in(lib, v)).transpose()?;
    if want.as_ref().is_some_and(|w| w.vin == crate::sim::VIN) {
        return Err("the simulated vehicle has no folder in the garage, so no images".into());
    }
    let all = crate::garage::vehicles_in(lib);
    let chosen: Vec<_> = all
        .into_iter()
        .filter(|(v, _, _)| want.as_ref().is_none_or(|w| w.vin == *v))
        .collect();
    if let (Some(w), true) = (&want, chosen.is_empty()) {
        return Err(format!("{} has no folder in the garage", w.vin));
    }
    Ok(chosen
        .into_iter()
        .map(|(vin, name, dir)| {
            let h = calibration::load(&dir);
            let mut images = vec![];
            for folder in IMAGE_FOLDERS {
                for (file, _) in crate::garage::files(&dir, folder) {
                    if file.to_lowercase().ends_with(".toml") {
                        continue;
                    }
                    let read = identity::read(&dir.join(folder).join(&file)).map(|b| {
                        let j = match &h {
                            Ok(h) => judge(&b, h),
                            Err(_) => judge(&b, &History::default()),
                        };
                        (identity::identify(&b), j)
                    });
                    images.push(Listed {
                        folder,
                        name: file,
                        read,
                    });
                }
            }
            VehicleImages {
                vin,
                name,
                dir,
                calibrations: h.map(|_| ()),
                images,
            }
        })
        .collect())
}

/// `list_in` for the garage on this computer.
pub fn list(vin: Option<&str>) -> Result<Vec<VehicleImages>, String> {
    list_in(&crate::garage::library(), vin)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calibration::{Module, Seen};

    /// A made-up VIN (the textbook check-digit example): no vehicle of mine.
    const VIN: &str = "1M8GDM9AXKP042788";
    /// Another made up from it, its last digit changed (so its check digit is not even valid): no vehicle at all.
    const OTHER_VIN: &str = "1M8GDM9AXKP042789";

    fn seen(last: &str, ids: &[(&str, &[&str])]) -> Seen {
        Seen {
            first_seen: last.into(),
            last_seen: last.into(),
            modules: ids.iter().map(|(m, i)| Module::new(m, i, &[])).collect(),
            ..Default::default()
        }
    }

    fn image(put: &[(usize, &[u8])]) -> Vec<u8> {
        let mut b = vec![0xFFu8; 0x100];
        for (at, what) in put {
            b[*at..at + what.len()].copy_from_slice(what);
        }
        b
    }

    /// An ID of the set last seen in the file: it holds this vehicle's ID, with where (and that only the ID is
    /// compared); an ID only of an earlier set: an earlier calibration; none of its IDs: said as text not in the file,
    /// naming them; nothing kept: said so.
    #[test]
    fn an_image_is_judged_by_the_vehicles_kept_ids() {
        let h = History {
            seen: vec![
                seen("2026-11-01 08:00:00", &[("7E8", &["MADE-UP-OLD1"])]),
                seen(
                    "2026-11-20 08:00:00",
                    &[("7E8", &["MADE-UP-NEW1"]), ("7E9", &["MADE-UP-TCM1"])],
                ),
            ],
            ..Default::default()
        };
        let j = judge(&image(&[(0x40, b"MADE-UP-NEW1")]), &h);
        assert_eq!(
            j.verdict,
            Verdict::This {
                id: "MADE-UP-NEW1".into(),
                module: "7E8".into(),
                offsets: vec![0x40],
                latest: true,
                last_seen: "2026-11-20 08:00:00".into()
            }
        );
        assert!(j.skipped.is_empty());
        let w = j.words();
        assert!(
            w.starts_with(
                "holds this vehicle's calibration ID MADE-UP-NEW1 (reported by 7E8) at 0x40"
            ) && w.ends_with("only the ID is compared, not the rest of the file"),
            "{w}"
        );
        let old = judge(&image(&[(0x10, b"MADE-UP-OLD1")]), &h);
        assert!(
            matches!(&old.verdict, Verdict::This { latest: false, .. })
                && old.words().contains("an earlier calibration"),
            "{old:?}"
        );
        let not = judge(&image(&[(0x10, b"MADE-UP-OLD12")]), &h);
        assert_eq!(
            not.words(),
            "none of this vehicle's calibration IDs (MADE-UP-NEW1, MADE-UP-TCM1, MADE-UP-OLD1) is in the file as text"
        );
        let none = judge(&image(&[]), &History::default());
        assert_eq!(none.verdict, Verdict::NoneKept);
        assert!(none
            .words()
            .starts_with("no calibration ID of this vehicle is kept yet"));
    }

    /// A kept ID too short or too plain to tell from a map's numbers ("0", a filler "00000000") is never looked for, so
    /// an image whose cells hold those bytes is not taken for the vehicle's; that it was not looked for is said. With
    /// a proper ID beside them, that one decides.
    #[test]
    fn a_short_or_filler_id_is_not_looked_for() {
        let h = History {
            seen: vec![seen("2026-11-20 08:00:00", &[("7E8", &["00000000", "0"])])],
            ..Default::default()
        };
        // eight cells of 48 ("0" in ASCII) in a map, and a lone "0"
        let cells = image(&[(0x40, b"00000000"), (0x60, b"0")]);
        let j = judge(&cells, &h);
        assert_eq!(j.verdict, Verdict::NoneKept);
        assert_eq!(j.skipped, ["00000000", "0"]);
        assert_eq!(
            j.words(),
            "no calibration ID of this vehicle that can be looked for is kept; ID \"00000000\" too short or generic \
             to look for; ID \"0\" too short or generic to look for"
        );
        let h = History {
            seen: vec![seen(
                "2026-11-20 08:00:00",
                &[("7E8", &["1", "MADE-UP-CAL1"])],
            )],
            ..Default::default()
        };
        let j = judge(&cells, &h);
        assert!(
            matches!(&j.verdict, Verdict::NotThis { ids } if ids == &["MADE-UP-CAL1"]),
            "{j:?}"
        );
        assert!(j
            .words()
            .ends_with("; ID \"1\" too short or generic to look for"));
    }

    /// The VINs an image may be judged against: the simulated vehicle's and a real one's; a blank or broken one is
    /// refused with the reason. A VIN with no folder is judged with nothing kept.
    #[test]
    fn only_a_vehicles_vin_is_taken() {
        let lib = crate::test_home().join("imageid-vin/Vehicles");
        let sim = by_vin_in(&lib, " 5tficarussim00001 ").unwrap();
        assert_eq!(
            (sim.vin.as_str(), sim.folder.is_none()),
            (crate::sim::VIN, true)
        );
        assert!(sim.name().starts_with("the simulated vehicle"));
        let v = by_vin_in(&lib, VIN).unwrap();
        assert_eq!((v.calibrations, v.folder), (None, None));
        assert!(by_vin_in(&lib, "00000000000000000").is_err());
        assert!(by_vin_in(&lib, "../x").is_err());
    }

    /// Writes a made-up vehicle folder in `lib`: its `vehicle.toml` and a calibration history keeping `id`.
    fn folder(lib: &Path, name: &str, vin: &str, id: &str) -> PathBuf {
        let dir = lib.join(name);
        for f in ["OEM tunes", "Custom tunes", "Definitions"] {
            std::fs::create_dir_all(dir.join(f)).unwrap();
        }
        std::fs::write(dir.join("vehicle.toml"), format!("vin = \"{vin}\"\n")).unwrap();
        std::fs::write(
            dir.join(calibration::FILE),
            format!(
                "[[calibration]]\nfirst_seen = \"2026-11-01 08:00:00\"\nlast_seen = \"2026-11-05 17:30:00\"\n\n\
                 [[calibration.module]]\nmodule = \"7E8\"\nids = [\"{id}\"]\n"
            ),
        )
        .unwrap();
        dir
    }

    /// The garage's images, each with the IDs found in it and whose it is; the `.toml` files beside them left out; a
    /// vehicle with no folder refused; nothing written (the garage is as it was).
    #[test]
    fn a_vehicle_folders_images_are_listed_with_their_ids() {
        let lib = crate::test_home().join("imageid-list/Vehicles");
        let _ = std::fs::remove_dir_all(&lib);
        let dir = folder(&lib, "Made-up truck", VIN, "MADE-UP-CAL1");
        std::fs::write(
            dir.join("OEM tunes/stock.bin"),
            image(&[(0x20, b"MADE-UP-CAL1")]),
        )
        .unwrap();
        std::fs::write(
            dir.join("Custom tunes/other.bin"),
            image(&[(0x30, b"ANOTHER-CAL9")]),
        )
        .unwrap();
        std::fs::write(
            dir.join("Custom tunes/stock.bin.tow.version.toml"),
            "made up",
        )
        .unwrap();
        let before = crate::garage::files(&dir, "Custom tunes");
        let all = list_in(&lib, None).unwrap();
        assert_eq!(all.len(), 1);
        let v = &all[0];
        assert_eq!((v.vin.as_str(), v.calibrations.clone()), (VIN, Ok(())));
        let shown: Vec<(&str, &str, Vec<String>, bool)> = v
            .images
            .iter()
            .map(|l| {
                let (id, j) = l.read.as_ref().unwrap();
                (
                    l.folder,
                    l.name.as_str(),
                    id.calibration_ids.iter().map(|r| r.text.clone()).collect(),
                    matches!(j.verdict, Verdict::This { .. }),
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                (
                    "OEM tunes",
                    "stock.bin",
                    vec!["MADE-UP-CAL1".to_string()],
                    true
                ),
                (
                    "Custom tunes",
                    "other.bin",
                    vec!["ANOTHER-CAL9".to_string()],
                    false
                ),
            ]
        );
        assert_eq!(list_in(&lib, Some(VIN)).unwrap(), all);
        let why = list_in(&lib, Some(OTHER_VIN)).unwrap_err();
        assert!(why.contains("no folder in the garage"), "{why}");
        assert!(list_in(&lib, Some(crate::sim::VIN)).is_err());
        assert_eq!(
            crate::garage::files(&dir, "Custom tunes"),
            before,
            "nothing written"
        );
        // a vehicle judged by VIN through the same folder
        let b = image(&[(0x20, b"MADE-UP-CAL1")]);
        let v = by_vin_in(&lib, VIN).unwrap();
        assert!(v.name().starts_with("Made-up truck ("), "{}", v.name());
        assert!(matches!(v.judge(&b).unwrap().verdict, Verdict::This { .. }));
        let _ = std::fs::remove_dir_all(lib.parent().unwrap());
    }

    /// The vehicle owning an image: the folder whose OEM tunes or Custom tunes holds it, by the paths on the disk (a
    /// path through `..` included), with that folder's own calibrations, even when two folders give one VIN; a file in
    /// another of its folders, or outside the garage, has no owner.
    #[test]
    fn an_image_belongs_to_the_folder_that_holds_it() {
        let lib = crate::test_home().join("imageid-owner/Vehicles");
        let _ = std::fs::remove_dir_all(&lib);
        let a = folder(&lib, "A truck", VIN, "MADE-UP-CA1A");
        let b = folder(&lib, "B truck", VIN, "MADE-UP-CA1B");
        for d in [&a, &b] {
            std::fs::write(d.join("OEM tunes/stock.bin"), image(&[])).unwrap();
            std::fs::write(d.join("Definitions/stray.bin"), image(&[])).unwrap();
        }
        let via = lib.join("A truck/Custom tunes/../OEM tunes/stock.bin");
        let owner = owner_of_in(&lib, &via).unwrap();
        assert_eq!(owner.folder.as_deref(), Some(a.as_path()));
        let owner = owner_of_in(&lib, &b.join("OEM tunes/stock.bin")).unwrap();
        assert_eq!(owner.calibrations.as_deref(), Some(b.as_path()));
        let j = owner.judge(&image(&[(0x10, b"MADE-UP-CA1B")])).unwrap();
        assert!(matches!(j.verdict, Verdict::This { .. }), "{j:?}");
        assert_eq!(owner_of_in(&lib, &a.join("Definitions/stray.bin")), None);
        assert_eq!(owner_of_in(&lib, Path::new("/elsewhere/stock.bin")), None);
        let _ = std::fs::remove_dir_all(lib.parent().unwrap());
    }
}
