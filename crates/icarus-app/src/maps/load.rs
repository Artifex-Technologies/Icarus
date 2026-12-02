//! Opening the Maps page's files: the definition, the image, the second image or version to compare, and the
//! definition's checksum descriptions.

use super::changed_elements;
use crate::App;
use icarus_core::rom::Rom;

impl App {
    pub(crate) fn load_maps(&mut self) {
        let m = &mut self.maps;
        m.note.clear();
        m.selected = None;
        let result = (|| -> Result<(), String> {
            let p = icarus_core::def::load(std::path::Path::new(m.def_path.trim()))
                .map_err(|e| format!("definition: {e}"))?;
            let bin = std::fs::read(m.bin_path.trim()).map_err(|e| format!("image: {e}"))?;
            let cmp_path = std::path::Path::new(m.cmp_path.trim());
            let cmp = if m.cmp_path.trim().is_empty() {
                None
            } else if icarus_core::version::is_version_file(cmp_path) {
                // a version: the image it makes from this one
                Some(icarus_core::version::load(cmp_path)?.apply(&bin)?)
            } else {
                Some(std::fs::read(cmp_path).map_err(|e| format!("second image: {e}"))?)
            };
            let changed = match &cmp {
                Some(c) if c.len() != bin.len() => {
                    return Err("the two images differ in size".into())
                }
                Some(c) => changed_elements(&p.definition, &bin, c),
                None => vec![false; p.definition.elements.len()],
            };
            let n = changed.iter().filter(|c| **c).count();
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
                    m.note.push_str(&format!(
                        ". Note: the definition is for 0x{size:X} bytes, the image has 0x{:X}",
                        bin.len()
                    ));
                }
            }
            let cpath = icarus_core::checksum::file_for(std::path::Path::new(m.def_path.trim()));
            (m.specs, m.specs_note) = match std::fs::read_to_string(&cpath) {
                Ok(t) => match icarus_core::checksum::parse(&t, bin.len()) {
                    Ok(v) => {
                        let st = icarus_core::checksum::check(&v, &bin, &bin);
                        let bad: Vec<&str> = st.iter().filter(|s| !s.trusted).map(|s| s.name.as_str()).collect();
                        let note = if bad.is_empty() {
                            format!("{} checksum(s) known, right in this image: corrected when you save", v.len())
                        } else {
                            format!("checksums not matching this image (never corrected): {}", bad.join(", "))
                        };
                        (v, note)
                    }
                    Err(e) => (Vec::new(), format!("{}: {e}", cpath.display())),
                },
                Err(_) => (Vec::new(), "checksums unknown for this definition: a saved file is for study, not for a module".into()),
            };
            m.save_path = icarus_core::edit::default_path(std::path::Path::new(m.bin_path.trim()))
                .display()
                .to_string();
            m.save_note.clear();
            m.cell = None;
            m.versions = icarus_core::version::list(std::path::Path::new(m.bin_path.trim()), &bin);
            m.version_shown = m.versions.iter().position(|(p, _)| p.as_path() == cmp_path);
            m.version_msg.clear();
            m.def = Some(p.definition);
            m.rom = Some(Rom::new(bin));
            m.cmp = cmp.map(Rom::new);
            m.only_changed = m.cmp.is_some() && n > 0;
            // comparing a tune: open on the first thing it changed
            m.selected = changed.iter().position(|c| *c);
            m.changed = changed;
            Ok(())
        })();
        if let Err(e) = result {
            m.def = None;
            m.note = e;
        }
    }
}
