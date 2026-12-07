//! Opening the Maps page's files: the definition, the image, the second image or version to compare, the definition's
//! checksum descriptions and favorites, what the image says it is (ICA-143) and the vehicle's last drive's columns.

use super::{changed_elements, find, Checksums, Identity, Maps};
use icarus_core::rom::Rom;

impl Maps {
    /// Opens the files named in the path boxes. When one fails, nothing stays open: not the files that failed, nor those
    /// open before (definition, images, versions, checksum descriptions).
    pub(crate) fn load(&mut self) {
        let m = self;
        m.note.clear();
        m.selected = None;
        m.look.axis = None;
        m.look.axis_shared = None;
        m.look.stock = None;
        m.look.ghost = None;
        let result = (|| -> Result<(), String> {
            // no definition named (ICA-149): the image is opened to look into (bytes, finding numbers, candidate maps)
            let p = if m.def_path.trim().is_empty() {
                icarus_core::def::Parsed {
                    definition: Default::default(),
                    skipped: Vec::new(),
                }
            } else {
                icarus_core::def::load(std::path::Path::new(m.def_path.trim()))
                    .map_err(|e| format!("definition: {e}"))?
            };
            // a backup's secret part (the EEPROM and immobilizer area, ICA-156) is never opened here, nor in a hex view
            for path in [m.bin_path.trim(), m.cmp_path.trim()] {
                if !path.is_empty() {
                    icarus_obd::backup::refuse_secret(std::path::Path::new(path))?;
                }
            }
            // a regular file of at most 32 MiB (ICA-143's bounds: never a device)
            let bin = icarus_core::identity::read(std::path::Path::new(m.bin_path.trim()))
                .map_err(|e| format!("image: {e}"))?;
            let cmp_path = std::path::Path::new(m.cmp_path.trim());
            let cmp = if m.cmp_path.trim().is_empty() {
                None
            } else if icarus_core::version::is_version_file(cmp_path) {
                // a version: the image it makes from this one
                Some(icarus_core::version::load(cmp_path)?.apply(&bin)?)
            } else {
                // read with the same bounds as the image (ICA-143: a regular file of at most 32 MiB)
                Some(
                    icarus_core::identity::read(cmp_path)
                        .map_err(|e| format!("second image: {e}"))?,
                )
            };
            let changed = match &cmp {
                Some(c) if c.len() != bin.len() => {
                    return Err("the two images differ in size".into())
                }
                Some(c) => changed_elements(&p.definition, &bin, c),
                None => vec![false; p.definition.elements.len()],
            };
            let n = changed.iter().filter(|c| **c).count();
            let mut warnings = vec![];
            m.note = format!(
                "{} elements{}{}",
                p.definition.elements.len(),
                if p.skipped.is_empty() {
                    String::new()
                } else {
                    format!(", {} left out (first: {})", p.skipped.len(), p.skipped[0])
                },
                if cmp.is_some() {
                    format!("; {n} changed in the second image")
                } else {
                    String::new()
                }
            );
            if let Some(size) = p.definition.image_size {
                if size != bin.len() {
                    let said = format!(
                        "the definition is for 0x{size:X} bytes, the image has 0x{:X}",
                        bin.len()
                    );
                    m.note.push_str(&format!(". Note: {said}"));
                    warnings.push(said);
                }
            }
            // the maps an edit is refused for while a check is open (ICA-199), counted by check
            let mut open: Vec<(&str, usize)> = vec![];
            for e in &p.definition.elements {
                for c in p.definition.open_checks(e) {
                    match open.iter_mut().find(|(x, _)| *x == c) {
                        Some((_, k)) => *k += 1,
                        None => open.push((c, 1)),
                    }
                }
            }
            for (check, k) in open {
                warnings.push(format!(
                    "{k} map(s) in the definition not edited while check {check} is open (ICA-199)"
                ));
            }
            let cpath = icarus_core::checksum::file_for(std::path::Path::new(m.def_path.trim()));
            (m.specs, m.specs_note, m.checksums) = match std::fs::read_to_string(&cpath) {
                Ok(t) => match icarus_core::checksum::parse(&t, bin.len()) {
                    // a description that lists none (empty, or comments only) says no more than none at all
                    Ok(v) if v.is_empty() => (v, format!("{}: describes no checksum, so they are unknown: a saved file is for study, not for a module", cpath.display()), Checksums::Unknown),
                    Ok(v) => {
                        let st = icarus_core::checksum::check(&v, &bin, &bin);
                        let bad: Vec<String> = st.iter().filter(|s| !s.trusted).map(|s| s.name.clone()).collect();
                        let note = if bad.is_empty() {
                            format!("{} checksum(s) known, right in this image: corrected when you save", v.len())
                        } else {
                            format!("checksums not matching this image (never corrected): {}", bad.join(", "))
                        };
                        let state = if bad.is_empty() { Checksums::Right(v.len()) } else { Checksums::Wrong(bad) };
                        (v, note, state)
                    }
                    Err(e) => (Vec::new(), format!("{}: {e}", cpath.display()), Checksums::Unread),
                },
                Err(_) => (Vec::new(), "checksums unknown for this definition: a saved file is for study, not for a module".into(), Checksums::Unknown),
            };
            m.warnings = warnings;
            // the definition's favorites (ICA-138), from its sidecar
            (m.favorites, m.favorites_note) = match find::config_dir() {
                _ if m.def_path.trim().is_empty() => (vec![], None),
                Some(config) => find::favorites(std::path::Path::new(m.def_path.trim()), &config),
                None => (vec![], Some("favorites not read: no config folder".into())),
            };
            m.save_path = icarus_core::edit::default_path(std::path::Path::new(m.bin_path.trim()))
                .display()
                .to_string();
            m.save_note.clear();
            m.cell = None;
            m.sel_end = None;
            // a history is of the image open: another image starts with none
            m.history = icarus_core::history::History::default();
            m.edited = super::Edited::default();
            m.versions = icarus_core::version::list(std::path::Path::new(m.bin_path.trim()), &bin);
            m.version_shown = m.versions.iter().position(|(p, _)| p.as_path() == cmp_path);
            m.version_msg.clear();
            // the vehicle the image is judged against and whose last drive the list can go by: the one whose folder
            // holds the image, else the one connected
            let vehicle =
                match icarus_obd::imageid::owner_of(std::path::Path::new(m.bin_path.trim())) {
                    Some(v) => Some(Ok((v, "the vehicle whose folder holds it"))),
                    None => m.vin.as_deref().map(|vin| {
                        icarus_obd::imageid::by_vin(vin).map(|v| (v, "the vehicle connected"))
                    }),
                };
            m.identity = Some(identity(&bin, vehicle.as_ref()));
            m.last_log = find::last_log(
                vehicle
                    .as_ref()
                    .and_then(|v| v.as_ref().ok())
                    .and_then(|(v, _)| v.folder.as_deref()),
            );
            m.only_last_log &= m.last_log.is_some();
            m.look.def_gen += 1;
            m.def = Some(p.definition);
            m.rom = Some(Rom::new(bin));
            m.load_guard();
            m.hex = super::hex::HexView::new();
            m.cmp = cmp.map(Rom::new);
            m.only_changed = m.cmp.is_some() && n > 0;
            // comparing a tune: open on the first thing it changed
            m.selected = changed.iter().position(|c| *c);
            m.changed = changed;
            Ok(())
        })();
        if let Err(e) = result {
            m.look.def_gen += 1;
            m.def = None;
            m.rom = None;
            m.cmp = None;
            m.changed.clear();
            m.only_changed = false;
            m.cell = None;
            m.sel_end = None;
            m.history = icarus_core::history::History::default();
            m.edited = super::Edited::default();
            m.specs.clear();
            m.specs_note.clear();
            m.versions.clear();
            m.version_shown = None;
            m.version_delete = None;
            m.identity = None;
            m.favorites.clear();
            m.favorites_note = None;
            m.last_log = None;
            m.only_last_log = false;
            m.checksums = Checksums::Unknown;
            m.guard = super::guard::GuardState::default();
            m.warnings.clear();
            m.note = e;
        }
    }
}

/// The vehicle an image is judged against and which it is in words, or why the connected one cannot be.
type Judged<'a> = Result<(icarus_obd::imageid::Vehicle, &'a str), String>;

/// What the image `bin` says it is, and whether it holds a calibration ID kept for `vehicle` (ICA-143). Only read:
/// nothing is written.
fn identity(bin: &[u8], vehicle: Option<&Judged>) -> Identity {
    let id = icarus_core::identity::identify(bin);
    let mut lines = id.lines().into_iter();
    let size = lines.next().unwrap_or_default();
    let runs: Vec<String> = lines.by_ref().take(2).collect();
    let family = lines.next().unwrap_or_default();
    let whose = match vehicle {
        Some(Ok((v, which))) => match v.judge(bin) {
            Ok(j) => format!("To {which}, {}: {}", v.name(), j.words()),
            Err(e) => format!("To {which}, {}: {e}", v.name()),
        },
        Some(Err(e)) => format!("To the vehicle connected: {e}"),
        None => "Whose calibration it is: not known here (the image is not in a vehicle's folder and no vehicle \
                 is connected)"
            .into(),
    };
    Identity {
        line: format!("Image: {size}; {family}. {whose}"),
        runs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::maps::versions::{version_act, VersionAct};

    const DEF: &str = r#"<XDFFORMAT version="1.70">
  <XDFHEADER><deftitle>Test</deftitle></XDFHEADER>
  <XDFTABLE uniqueid="0x1">
    <title>Spark</title>
    <XDFAXIS id="x" uniqueid="0x0"><indexcount>2</indexcount></XDFAXIS>
    <XDFAXIS id="y" uniqueid="0x0"><indexcount>2</indexcount></XDFAXIS>
    <XDFAXIS id="z">
      <EMBEDDEDDATA mmedaddress="0x10" mmedelementsizebits="8" mmedrowcount="2" mmedcolcount="2" />
      <decimalpl>1</decimalpl>
      <MATH equation="X/2"><VAR id="X" /></MATH>
    </XDFAXIS>
  </XDFTABLE>
</XDFFORMAT>"#;

    /// ICA-235: a failed open leaves nothing of the files open before it on the page: not the definition, the images,
    /// the versions kept beside the image, nor the checksum descriptions.
    #[test]
    fn a_failed_open_leaves_nothing_open() {
        let dir = std::env::temp_dir().join(format!("icarus-app-maps-load-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let def = dir.join("test.xdf");
        std::fs::write(&def, DEF).unwrap();
        std::fs::write(
            icarus_core::checksum::file_for(&def),
            "[[checksum]]\nname = \"c\"\nalgorithm = \"sum8\"\nranges = [\"0x0-0x1D\"]\nstore = \"0x1E\"\n",
        )
        .unwrap();
        let image = dir.join("stock.bin");
        let mut stock = vec![0u8; 0x20];
        stock[0x10..0x14].copy_from_slice(&[20, 30, 40, 50]);
        std::fs::write(&image, &stock).unwrap();
        let mut tune = stock.clone();
        tune[0x11] = 32;
        let second = dir.join("tune.bin");
        std::fs::write(&second, &tune).unwrap();

        let mut m = Maps::empty();
        m.def_path = def.display().to_string();
        m.bin_path = image.display().to_string();
        m.cmp_path = second.display().to_string();
        m.load();
        assert!(
            m.def.is_some() && m.rom.is_some() && m.cmp.is_some(),
            "{}",
            m.note
        );
        assert_eq!(m.changed, vec![true]);
        assert_eq!(m.specs.len(), 1);
        assert!(!m.specs_note.is_empty());
        m.version_name = "Tow".into();
        if let (Some(d), Some(rom)) = (m.def.as_ref(), m.rom.as_mut()) {
            let icarus_core::def::Kind::Table(t) = &d.element("Spark").unwrap().kind else {
                panic!("a table")
            };
            d.set(rom, &t.z, 0, 0, 11.0).unwrap();
        }
        version_act(&mut m, VersionAct::Save).unwrap();
        version_act(&mut m, VersionAct::Show(0)).unwrap();
        assert_eq!((m.versions.len(), m.version_shown), (1, Some(0)));
        m.version_delete = Some(0);
        m.cell = Some((1, 1));

        m.bin_path = dir.join("missing.bin").display().to_string();
        m.load();
        assert!(m.note.starts_with("image: "), "{}", m.note);
        assert!(m.def.is_none() && m.rom.is_none() && m.cmp.is_none());
        assert!(m.versions.is_empty() && m.version_shown.is_none() && m.version_delete.is_none());
        assert!(m.specs.is_empty() && m.specs_note.is_empty());
        assert!(m.changed.is_empty() && !m.only_changed);
        assert!(m.selected.is_none() && m.cell.is_none());
        assert_eq!(std::fs::read(&image).unwrap(), stock, "stock untouched");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
