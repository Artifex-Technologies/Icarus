//! Which vehicle an image is for (ICA-143): never-brick rule 2's check, on files only. An image is this vehicle's when one
//! of the calibration IDs its modules have reported (OBD-II service 09, kept by ICA-113 in its `calibrations.toml`) lies
//! in the file, whole (`icarus_core::identity::find`); not this vehicle's when it has IDs kept and none is there; and
//! not known while none is kept. With it, what the file says of itself (`icarus_core::identity`), and each vehicle
//! folder's images listed with the calibration IDs found in them.
//!
//! Read only: nothing here writes a file or makes a folder (a vehicle's folder is found among the garage's, never made;
//! the simulated vehicle's calibrations are read from the state folder's `sim`, where a connection keeps them), and no
//! vehicle is asked anything.

use crate::calibration::{self, History};
use icarus_core::identity::{self, Identity};
use std::path::{Path, PathBuf};

/// What an image is to a vehicle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// No calibration ID of the vehicle is kept yet.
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

impl Verdict {
    pub fn words(&self) -> String {
        match self {
            Verdict::NoneKept => {
                "no calibration ID of this vehicle is kept yet (Icarus keeps them each time it \
                                  connects: the window, icarus record)"
                    .into()
            }
            Verdict::This {
                id,
                module,
                offsets,
                latest,
                last_seen,
            } => format!(
                "this vehicle's calibration: {id} (reported by {module}) at {}, {}",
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
                "not this vehicle's: none of its calibration IDs ({}) is in the file",
                ids.join(", ")
            ),
        }
    }
}

/// What the image `bytes` is to a vehicle whose calibrations are `h`: the set last seen looked for first, then the
/// others, the most recently seen first; the first ID found in the file decides.
pub fn verdict(bytes: &[u8], h: &History) -> Verdict {
    let latest = h.latest().map(|s| calibration::label(&s.modules));
    let mut sets: Vec<&calibration::Seen> = h.seen.iter().collect();
    sets.sort_by(|a, b| {
        let is_latest = |s: &calibration::Seen| Some(calibration::label(&s.modules)) == latest;
        is_latest(b)
            .cmp(&is_latest(a))
            .then(b.last_seen.cmp(&a.last_seen))
    });
    let mut ids: Vec<String> = vec![];
    for s in &sets {
        for m in &s.modules {
            for id in m.ids.iter().filter(|i| !i.trim().is_empty()) {
                let offsets = identity::find(bytes, id.trim());
                if !offsets.is_empty() {
                    return Verdict::This {
                        id: id.trim().to_string(),
                        module: m.module.clone(),
                        offsets,
                        latest: Some(calibration::label(&s.modules)) == latest,
                        last_seen: s.last_seen.clone(),
                    };
                }
                if !ids.contains(&id.trim().to_string()) {
                    ids.push(id.trim().to_string());
                }
            }
        }
    }
    if ids.is_empty() {
        Verdict::NoneKept
    } else {
        Verdict::NotThis { ids }
    }
}

/// `vin` as a vehicle an image can be checked against: the simulated vehicle's, or one that names a vehicle
/// (`garage::storable`); anything else refused with the reason.
pub fn vehicle(vin: &str) -> Result<String, String> {
    let v = vin.trim().to_uppercase();
    if v == crate::sim::VIN {
        return Ok(v);
    }
    crate::garage::unsavable(&v)?;
    Ok(v)
}

/// Where `vin`'s calibrations are kept, found and never made: the state folder's `sim` for the simulated vehicle, its
/// folder in the garage `lib` for another; None when it has none.
fn calibrations_folder(lib: &Path, vin: &str) -> Option<PathBuf> {
    if vin == crate::sim::VIN {
        return crate::audit::path().and_then(|p| p.parent().map(|d| d.join("sim")));
    }
    crate::garage::vehicles_in(lib)
        .into_iter()
        .find(|(v, _, _)| v == vin)
        .map(|(_, _, d)| d)
}

/// What the image `bytes` is to the vehicle `vin` (`vehicle` checks it first), by the calibrations kept for it in the
/// garage `lib` (or the state folder, for the simulated vehicle). A history that does not read is an error, not "none
/// kept".
pub fn for_vehicle_in(lib: &Path, bytes: &[u8], vin: &str) -> Result<Verdict, String> {
    let vin = vehicle(vin)?;
    let h = match calibrations_folder(lib, &vin) {
        Some(d) => calibration::load(&d)?,
        None => History::default(),
    };
    Ok(verdict(bytes, &h))
}

/// `for_vehicle_in` for the garage on this computer.
pub fn for_vehicle(bytes: &[u8], vin: &str) -> Result<Verdict, String> {
    for_vehicle_in(&crate::garage::library(), bytes, vin)
}

/// The vehicle whose folder in the garage `lib` holds `image` (its OEM tunes or Custom tunes): its VIN.
pub fn vehicle_of_in(lib: &Path, image: &Path) -> Option<String> {
    crate::garage::vehicles_in(lib)
        .into_iter()
        .find(|(_, _, d)| image.starts_with(d))
        .map(|(v, _, _)| v)
}

/// `vehicle_of_in` for the garage on this computer.
pub fn vehicle_of(image: &Path) -> Option<String> {
    vehicle_of_in(&crate::garage::library(), image)
}

/// The folders of a vehicle's folder whose files are images.
pub const IMAGE_FOLDERS: [&str; 2] = ["OEM tunes", "Custom tunes"];

/// One image in a vehicle's folder, and what it is (or why it was not read).
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    /// Its folder ("OEM tunes") and name.
    pub folder: &'static str,
    pub name: String,
    pub read: Result<(Identity, Verdict), String>,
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
/// within the limit) and checked against the vehicle's calibrations.
pub fn list_in(lib: &Path, vin: Option<&str>) -> Result<Vec<VehicleImages>, String> {
    let want = vin.map(vehicle).transpose()?;
    if want.as_deref() == Some(crate::sim::VIN) {
        return Err("the simulated vehicle has no folder in the garage, so no images".into());
    }
    let all = crate::garage::vehicles_in(lib);
    let chosen: Vec<_> = all
        .into_iter()
        .filter(|(v, _, _)| want.as_ref().is_none_or(|w| w == v))
        .collect();
    if let (Some(w), true) = (&want, chosen.is_empty()) {
        return Err(format!("{w} has no folder in the garage"));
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
                        let v = match &h {
                            Ok(h) => verdict(&b, h),
                            Err(_) => Verdict::NoneKept,
                        };
                        (identity::identify(&b), v)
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

    /// An ID of the set last seen in the file: this vehicle's, with where; an ID only of an earlier set: this vehicle's
    /// earlier calibration; none of its IDs: not this vehicle's, naming them; nothing kept: said so.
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
        let v = verdict(&image(&[(0x40, b"MADE-UP-NEW1")]), &h);
        assert_eq!(
            v,
            Verdict::This {
                id: "MADE-UP-NEW1".into(),
                module: "7E8".into(),
                offsets: vec![0x40],
                latest: true,
                last_seen: "2026-11-20 08:00:00".into()
            }
        );
        assert!(v
            .words()
            .starts_with("this vehicle's calibration: MADE-UP-NEW1 (reported by 7E8) at 0x40"));
        let old = verdict(&image(&[(0x10, b"MADE-UP-OLD1")]), &h);
        assert!(
            matches!(&old, Verdict::This { latest: false, .. })
                && old.words().contains("an earlier calibration"),
            "{old:?}"
        );
        let not = verdict(&image(&[(0x10, b"MADE-UP-OLD12")]), &h);
        assert_eq!(
            not.words(),
            "not this vehicle's: none of its calibration IDs (MADE-UP-NEW1, MADE-UP-TCM1, MADE-UP-OLD1) is in the file"
        );
        assert_eq!(verdict(&image(&[]), &History::default()), Verdict::NoneKept);
    }

    /// The VINs an image may be checked against: the simulated vehicle's and a real one's; a blank or broken one is
    /// refused with the reason.
    #[test]
    fn only_a_vehicles_vin_is_taken() {
        assert_eq!(
            vehicle(" 5tficarussim00001 ").as_deref(),
            Ok(crate::sim::VIN)
        );
        assert_eq!(vehicle(VIN).as_deref(), Ok(VIN));
        assert!(vehicle("00000000000000000").is_err());
        assert!(vehicle("../x").is_err());
    }

    /// The garage's images, each with the IDs found in it and whose it is; the `.toml` files beside them left out; a
    /// vehicle with no folder refused; nothing written (the garage is as it was).
    #[test]
    fn a_vehicle_folders_images_are_listed_with_their_ids() {
        let lib = crate::test_home().join("imageid-list/Vehicles");
        let _ = std::fs::remove_dir_all(&lib);
        let dir = lib.join("Made-up truck");
        for f in ["OEM tunes", "Custom tunes"] {
            std::fs::create_dir_all(dir.join(f)).unwrap();
        }
        std::fs::write(dir.join("vehicle.toml"), format!("vin = \"{VIN}\"\n")).unwrap();
        std::fs::write(
            dir.join(calibration::FILE),
            "[[calibration]]\nfirst_seen = \"2026-11-01 08:00:00\"\nlast_seen = \"2026-11-05 17:30:00\"\n\n\
             [[calibration.module]]\nmodule = \"7E8\"\nids = [\"MADE-UP-CAL1\"]\n",
        )
        .unwrap();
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
                let (id, verdict) = l.read.as_ref().unwrap();
                (
                    l.folder,
                    l.name.as_str(),
                    id.calibration_ids.iter().map(|r| r.text.clone()).collect(),
                    matches!(verdict, Verdict::This { .. }),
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
        assert_eq!(
            vehicle_of_in(&lib, &dir.join("OEM tunes/stock.bin")).as_deref(),
            Some(VIN)
        );
        assert_eq!(vehicle_of_in(&lib, Path::new("/elsewhere/stock.bin")), None);
        let why = list_in(&lib, Some("1M8GDM9AXKP042789")).unwrap_err();
        assert!(why.contains("no folder in the garage"), "{why}");
        assert!(list_in(&lib, Some(crate::sim::VIN)).is_err());
        assert_eq!(
            crate::garage::files(&dir, "Custom tunes"),
            before,
            "nothing written"
        );
        // a vehicle checked by VIN through the same folder
        let b = image(&[(0x20, b"MADE-UP-CAL1")]);
        assert!(matches!(
            for_vehicle_in(&lib, &b, VIN),
            Ok(Verdict::This { .. })
        ));
        let _ = std::fs::remove_dir_all(lib.parent().unwrap());
    }
}
