//! The Maps page's versions row: stock and the named sets of changes kept beside the image.

use super::{changed_elements, Maps};
use icarus_core::rom::Rom;

/// Something asked for in the Maps page's versions row, done after drawing.
pub(crate) enum VersionAct {
    /// Compare with the original only ("stock").
    Stock,
    /// Show what version i changes against stock.
    Show(usize),
    /// Take version i's changes as the edits, to go on from them.
    Edit(usize),
    /// Keep the edits as a new version.
    Save,
    /// Give version i the name typed in the name box (ICA-58).
    Rename(usize),
    /// Remove version i's file, once confirmed (ICA-58).
    Delete(usize),
}

/// `Definition::unchecked_notes` as lines after a message: a version's bytes are applied as they were kept, and these
/// name what an edit would be refused for now.
fn notes(lines: Vec<String>) -> String {
    lines.iter().map(|l| format!("\nNote: {l}")).collect()
}

/// Does what the Maps page's versions row asked for; returns what to say about it.
pub(crate) fn version_act(m: &mut Maps, a: VersionAct) -> Result<String, String> {
    let Maps {
        def,
        rom,
        cmp,
        cmp_path,
        bin_path,
        changed,
        only_changed,
        selected,
        cell,
        versions,
        version_shown,
        version_name,
        version_note,
        version_delete,
        history,
        guard,
        ..
    } = m;
    let (Some(def), Some(rom)) = (def.as_ref(), rom.as_mut()) else {
        return Ok(String::new());
    };
    let image = std::path::PathBuf::from(bin_path.trim());
    let mut to_stock = |cmp: &mut Option<Rom>, cmp_path: &mut String| {
        *cmp = None;
        cmp_path.clear();
        *version_shown = None;
        *changed = vec![false; def.elements.len()];
        *only_changed = false;
    };
    match a {
        VersionAct::Stock => {
            to_stock(cmp, cmp_path);
            Ok(String::new())
        }
        VersionAct::Show(k) => {
            let (p, v) = versions.get(k).ok_or("that version is no longer there")?;
            let bytes = v.apply(rom.original())?;
            *changed = changed_elements(def, rom.original(), &bytes);
            let n = changed.iter().filter(|c| **c).count();
            // said before "Edit from it" takes them as the edits (ICA-199)
            let notes = notes(def.unchecked_notes(&icarus_core::rom::diff(rom.original(), &bytes)));
            *cmp = Some(Rom::new(bytes));
            *cmp_path = p.display().to_string();
            *version_shown = Some(k);
            *only_changed = n > 0;
            if let Some(first) = changed.iter().position(|c| *c) {
                *selected = Some(first);
                *cell = None;
            }
            Ok(format!(
                "Version \"{}\" against stock: {} byte(s) in {} place(s); {n} element(s) changed, outlined in their tables{notes}",
                v.name,
                v.changed_bytes(),
                v.changes.len()
            ))
        }
        VersionAct::Edit(k) => {
            if !rom.changes().is_empty() {
                return Err("There are edits not kept yet: keep them (as a version or an image) or Undo all first.".into());
            }
            let (_, v) = versions.get(k).ok_or("that version is no longer there")?;
            let bytes = v.apply(rom.original())?;
            let name = v.name.clone();
            // an edit in the history (ICA-137), so it is undone like any
            history
                .record(
                    def,
                    rom,
                    None,
                    &format!("edit from version \"{name}\""),
                    &icarus_obd::drive::began_now(),
                    |rom| Ok(rom.load_edits(&bytes)?),
                )
                .map_err(|e| e.to_string())?;
            let notes = notes(def.unchecked_notes(&rom.changes()));
            to_stock(cmp, cmp_path);
            Ok(format!(
                "Editing from version \"{name}\": its changes are the edits now (stock stays as it is); keep them as a new version or save an image{notes}"
            ))
        }
        VersionAct::Rename(k) => {
            let (p, v) = versions.get(k).ok_or("that version is no longer there")?;
            let old = v.name.clone();
            let new = icarus_core::version::rename(p, &image, version_name)?;
            *versions = icarus_core::version::list(&image, rom.original());
            // still shown: the same changes under the new name
            *version_shown = versions.iter().position(|(q, _)| *q == new);
            *cmp_path = new.display().to_string();
            version_name.clear();
            Ok(format!(
                "Renamed \"{old}\" to \"{}\"",
                version_shown
                    .and_then(|i| versions.get(i))
                    .map(|(_, v)| v.name.as_str())
                    .unwrap_or("")
            ))
        }
        VersionAct::Delete(k) => {
            *version_delete = None;
            let (p, _) = versions.get(k).ok_or("that version is no longer there")?;
            let v = icarus_core::version::delete(p)?;
            *versions = icarus_core::version::list(&image, rom.original());
            to_stock(cmp, cmp_path);
            Ok(format!(
                "Deleted version \"{}\"; stock and the other versions stay",
                v.name
            ))
        }
        VersionAct::Save => {
            let review = super::guard::build_review(def, rom, guard).note_lines();
            let emissions = icarus_core::emissions::touched(&guard.image_sha, &rom.changes());
            let note = super::guard::version_note(version_note, guard);
            let (p, v) = icarus_core::version::save_edits_with(
                rom,
                Some(def),
                &image,
                version_name,
                &note,
                &review,
                &emissions,
            )?;
            if !emissions.is_empty() {
                let titles = icarus_core::emissions::titles_in(def, &emissions);
                icarus_obd::audit::log(&icarus_core::emissions::log_line(
                    &titles,
                    emissions.iter().map(|r| r.len()).sum(),
                    "a version",
                ));
            }
            *versions = icarus_core::version::list(&image, rom.original());
            *version_shown = versions
                .iter()
                .position(|(p, _)| p.display().to_string() == *cmp_path);
            version_name.clear();
            version_note.clear();
            Ok(format!(
                "Kept version \"{}\": {} byte(s) changed against stock, in {}",
                v.name,
                v.changed_bytes(),
                p.display()
            ))
        }
    }
}

#[cfg(test)]
mod versions_row {
    use super::*;

    const DEF: &str = r#"<XDFFORMAT version="1.70">
  <XDFHEADER><deftitle>Test</deftitle></XDFHEADER>
  <XDFTABLE uniqueid="0x1">
    <title>Spark</title>
    <XDFAXIS id="x" uniqueid="0x0"><indexcount>2</indexcount></XDFAXIS>
    <XDFAXIS id="y" uniqueid="0x0"><indexcount>2</indexcount></XDFAXIS>
    <XDFAXIS id="z">
      <EMBEDDEDDATA mmedaddress="0x10" mmedelementsizebits="8" mmedrowcount="2" mmedcolcount="2" />
      <units>deg</units>
      <decimalpl>1</decimalpl>
      <MATH equation="X/2"><VAR id="X" /></MATH>
    </XDFAXIS>
  </XDFTABLE>
</XDFFORMAT>"#;

    /// ICA-58: on the Maps page a version is kept, shown, renamed (still shown, under the new name) and deleted (back to
    /// stock); a rename with no name typed is refused and changes nothing; stock is never touched.
    #[test]
    fn a_version_is_renamed_and_deleted_from_the_maps_page() {
        let dir = std::env::temp_dir().join(format!("icarus-app-versions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let image = dir.join("stock.bin");
        let mut stock = vec![0u8; 0x20];
        stock[0x10..0x14].copy_from_slice(&[20, 30, 40, 50]);
        std::fs::write(&image, &stock).unwrap();
        let def = icarus_core::def::parse_any(DEF.as_bytes())
            .unwrap()
            .definition;
        let mut rom = Rom::new(stock.clone());
        let icarus_core::def::Kind::Table(t) = &def.element("Spark").unwrap().kind else {
            panic!("a table")
        };
        def.set(&mut rom, &t.z, 0, 1, 21.0).unwrap();
        let mut m = Maps::empty();
        m.bin_path = image.display().to_string();
        m.changed = vec![false; def.elements.len()];
        m.def = Some(def);
        m.rom = Some(rom);
        m.version_name = "Tow".into();
        assert!(version_act(&mut m, VersionAct::Save)
            .unwrap()
            .contains("Kept version \"Tow\""));
        version_act(&mut m, VersionAct::Show(0)).unwrap();
        assert_eq!(m.version_shown, Some(0));
        m.version_name = "Towing".into();
        let said = version_act(&mut m, VersionAct::Rename(0)).unwrap();
        assert_eq!(said, "Renamed \"Tow\" to \"Towing\"");
        assert_eq!(
            (m.version_shown, m.versions[0].1.name.as_str()),
            (Some(0), "Towing")
        );
        assert_eq!(
            m.cmp_path,
            m.versions[0].0.display().to_string(),
            "the renamed file is the one shown"
        );
        assert!(m.version_name.is_empty());
        assert!(
            version_act(&mut m, VersionAct::Rename(0)).is_err(),
            "no name typed"
        );
        assert_eq!(m.versions[0].1.name, "Towing");
        m.version_delete = Some(0);
        let said = version_act(&mut m, VersionAct::Delete(0)).unwrap();
        assert!(said.starts_with("Deleted version \"Towing\""), "{said}");
        assert!(
            m.versions.is_empty()
                && m.version_shown.is_none()
                && m.version_delete.is_none()
                && m.cmp.is_none()
        );
        assert_eq!(std::fs::read(&image).unwrap(), stock, "stock untouched");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ICA-199: a version is applied as it was kept, not through an edit; showing it, and taking it as the edits, name
    /// each element it changes that an edit would be refused for now, and the open check. A version that changes only
    /// what may be edited has no note.
    #[test]
    fn a_version_names_what_an_edit_would_be_refused_for() {
        const LINKED: &str = r#"<XDFFORMAT version="1.70">
  <XDFHEADER><deftitle>Test</deftitle></XDFHEADER>
  <XDFCONSTANT uniqueid="0x1">
    <title>Fuel per pulse</title>
    <EMBEDDEDDATA mmedaddress="0x02" mmedelementsizebits="8" />
    <MATH equation="X*Y"><VAR id="X" /><VAR id="Y" type="address" address="0x00" sizeinbits="8" /></MATH>
  </XDFCONSTANT>
  <XDFCONSTANT uniqueid="0x2">
    <title>Rev limit</title>
    <EMBEDDEDDATA mmedaddress="0x04" mmedelementsizebits="8" />
  </XDFCONSTANT>
</XDFFORMAT>"#;
        let def = icarus_core::def::parse_any(LINKED.as_bytes())
            .unwrap()
            .definition;
        let stock = vec![2u8; 0x08];
        let version = |at: usize| {
            let mut tune = stock.clone();
            tune[at] = 9;
            icarus_core::version::Version::between(
                "Tow",
                "",
                "stock.bin",
                &stock,
                &tune,
                Some(&def),
            )
            .unwrap()
        };
        let mut m = Maps::empty();
        m.versions = vec![
            ("one.version.toml".into(), version(0x02)),
            ("two.version.toml".into(), version(0x04)),
        ];
        m.changed = vec![false; def.elements.len()];
        m.def = Some(def);
        m.rom = Some(Rom::new(stock.clone()));
        let said = version_act(&mut m, VersionAct::Show(0)).unwrap();
        assert!(
            said.contains("\nNote: \"Fuel per pulse\" is not edited while check ICA-54 is open")
                && said.contains("these bytes change it as they were kept"),
            "{said}"
        );
        let said = version_act(&mut m, VersionAct::Edit(0)).unwrap();
        assert!(
            said.starts_with("Editing from version \"Tow\"")
                && said.contains("Note: \"Fuel per pulse\"")
                && said.contains("ICA-54"),
            "{said}"
        );
        // ICA-137: taking a version as the edits is an entry of the edit history; undone and redone, byte for byte, it
        // names again what an edit would be refused for
        let (Some(rom), Some(def)) = (m.rom.as_mut(), m.def.as_ref()) else {
            panic!("open")
        };
        let said = crate::maps::put_back_text(def, "Undone", m.history.undo(rom).unwrap(), false);
        assert!(
            said.starts_with("Undone: the image: edit from version \"Tow\"")
                && said.contains(
                    "\nNote: \"Fuel per pulse\" is not edited while check ICA-54 is open"
                ),
            "{said}"
        );
        assert_eq!(rom.bytes()[0x02], 2);
        let said = crate::maps::put_back_text(def, "Redone", m.history.redo(rom).unwrap(), false);
        assert!(said.contains("Note: \"Fuel per pulse\""), "{said}");
        assert_eq!(rom.bytes()[0x02], 9, "applied as it was kept");
        rom.revert();
        let said = version_act(&mut m, VersionAct::Show(1)).unwrap();
        assert!(!said.contains("Note:"), "{said}");
    }
}
