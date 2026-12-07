//! Guard rails between a definition's hard limits and a save (ICA-140): a sidecar's soft limits (a warning band that
//! needs a typed reason to cross), sub-levels inside Tuning, the check that a sidecar only narrows, and which
//! definitions I have verified by hash.
//!
//! A sidecar never widens anything: a band must lie inside the definition's hard limits (`Data::min` / `max`, which
//! `Definition::set` enforces whatever a sidecar says), and a map's level can only be moved up toward Expert, never
//! down to Guided unless a verified recipe and a band exist for it. A definition's own limits are untrusted until I
//! have verified the definition by its SHA-256 (`verify`); Review says so, and no Task uses an unverified one.

use crate::def::{Data, Definition, Element, Kind, Table};
use crate::rom::Rom;
use crate::sidecar::{File, MapNote, Sublevel};
use std::path::{Path, PathBuf};

/// The numbers of an element's cells, in the definition's units.
pub fn data_of(e: &Element) -> Option<&Data> {
    match &e.kind {
        Kind::Table(Table { z: d, .. }) | Kind::Constant(d) => Some(d),
        Kind::Flag(_) => None,
    }
}

/// The map's base sub-level: Guided only when `guided_ok` says a verified recipe exists for it and its band exists
/// (a band in the sidecar, or both hard limits); everything else, untagged maps included, is Expert.
pub fn base_sublevel(
    e: &Element,
    note: Option<&MapNote>,
    guided_ok: impl Fn(&Element) -> bool,
) -> Sublevel {
    let tagged = e.categories.iter().any(|c| !c.trim().is_empty());
    let band = note.is_some_and(|n| n.soft_min.is_some() && n.soft_max.is_some())
        || data_of(e).is_some_and(|d| d.min.is_some() && d.max.is_some());
    if tagged && band && guided_ok(e) {
        Sublevel::Guided
    } else {
        Sublevel::Expert
    }
}

/// The level a map is at: its base, or what the sidecar says when that is higher. (`check_sidecar` has already refused
/// a sidecar that says lower, so this never lowers.)
pub fn level_of(
    e: &Element,
    file: Option<&File>,
    guided_ok: impl Fn(&Element) -> bool,
) -> Sublevel {
    let note = file.and_then(|f| f.map_note(e.id, &e.title));
    let base = base_sublevel(e, note, guided_ok);
    note.and_then(|n| n.level).map_or(base, |l| l.max(base))
}

/// Why `file` is refused as a sidecar of `def`, or Ok: a band outside the definition's hard limits (it would widen
/// them), a level lower than the map's base (it would open a map to the Guided level without a verified recipe and a
/// band), or an entry for a map the definition does not have.
pub fn check_sidecar(
    def: &Definition,
    file: &File,
    guided_ok: impl Fn(&Element) -> bool,
) -> Result<(), String> {
    for n in &file.maps {
        // the note applies to every element with the title (`map_note`): each is checked
        let matching: Vec<&Element> = def
            .elements
            .iter()
            .filter(|e| n.is(e.id, &e.title) && (n.id.is_none() || e.id == n.id))
            .collect();
        if matching.is_empty() {
            return Err(format!(
                "the sidecar names a map the definition does not have: {:?}",
                n.title
            ));
        }
        for e in matching {
            check_note(e, n, &guided_ok)?;
        }
    }
    Ok(())
}

fn check_note(
    e: &Element,
    n: &crate::sidecar::MapNote,
    guided_ok: &impl Fn(&Element) -> bool,
) -> Result<(), String> {
    {
        if let Some(d) = data_of(e) {
            for (what, v) in [("soft_min", n.soft_min), ("soft_max", n.soft_max)] {
                let Some(v) = v else { continue };
                if d.min.is_some_and(|m| v < m) || d.max.is_some_and(|m| v > m) {
                    return Err(format!(
                        "{:?}: {what} {v} lies outside the definition's hard limits ({} to {}): a sidecar only narrows",
                        n.title,
                        d.min.map_or("none".into(), |m| m.to_string()),
                        d.max.map_or("none".into(), |m| m.to_string()),
                    ));
                }
            }
        } else if n.soft_min.is_some() || n.soft_max.is_some() {
            return Err(format!("{:?} holds no numbers: it has no band", n.title));
        }
        if let Some(l) = n.level {
            let base = base_sublevel(e, Some(n), guided_ok);
            if l < base {
                return Err(format!(
                    "{:?}: level {} is lower than the map's {}: a sidecar only raises a level",
                    n.title,
                    l.word(),
                    base.word()
                ));
            }
        }
    }
    Ok(())
}

/// The soft-limit crossings of the cells `cells` (row, column) of `e` as they are now in `rom`: the cells outside the
/// band `note` gives. With none, Ok(None). With some and a `reason` typed (non-blank), Ok(Some(what was crossed)); with
/// some and no reason, an error that says what and why.
pub fn check_soft(
    def: &Definition,
    rom: &Rom,
    e: &Element,
    note: Option<&MapNote>,
    cells: &[(usize, usize)],
    reason: &str,
) -> Result<Option<String>, String> {
    let (Some(n), Some(d)) = (note, data_of(e)) else {
        return Ok(None);
    };
    if n.soft_min.is_none() && n.soft_max.is_none() {
        return Ok(None);
    }
    let values = def.values(rom, d).map_err(|x| x.to_string())?;
    let mut outside: Vec<String> = Vec::new();
    for &(r, c) in cells {
        let Some(v) = values.get(r).and_then(|row| row.get(c)).copied() else {
            continue;
        };
        if n.soft_min.is_some_and(|m| v < m) || n.soft_max.is_some_and(|m| v > m) {
            outside.push(crate::def::fmt_num(v, d.decimals));
        }
    }
    if outside.is_empty() {
        return Ok(None);
    }
    let band = format!(
        "{} to {} {}",
        n.soft_min.map_or("no minimum".into(), |m| m.to_string()),
        n.soft_max.map_or("no maximum".into(), |m| m.to_string()),
        d.units
    );
    let what = format!(
        "\"{}\": {} outside the usual band ({band})",
        e.title,
        outside.join(", ")
    );
    if reason.trim().is_empty() {
        Err(format!(
            "{what}. Crossing the band needs a reason: type why in the reason box, then edit again."
        ))
    } else {
        Ok(Some(format!("{what}; reason: {}", reason.trim())))
    }
}

/// Whether any cell of `e` that differs from `original` now lies outside the band `note` gives, however it got there
/// (a typed value, a hex edit, a paste elsewhere over shared bytes, a redo): what was crossed, in `check_soft`'s words
/// without a reason. None when no cell is outside, or none of those cells was changed (so an undone edit drops out).
pub fn crossing_now(
    def: &Definition,
    rom: &Rom,
    original: &Rom,
    e: &Element,
    note: &MapNote,
) -> Option<String> {
    let d = data_of(e)?;
    if note.soft_min.is_none() && note.soft_max.is_none() {
        return None;
    }
    let (now, then) = (def.values(rom, d).ok()?, def.values(original, d).ok()?);
    let mut outside: Vec<String> = Vec::new();
    for (r, row) in now.iter().enumerate() {
        for (c, v) in row.iter().enumerate() {
            let same = then
                .get(r)
                .and_then(|x| x.get(c))
                .is_some_and(|o| o.to_bits() == v.to_bits());
            if !same
                && (note.soft_min.is_some_and(|m| *v < m) || note.soft_max.is_some_and(|m| *v > m))
            {
                outside.push(crate::def::fmt_num(*v, d.decimals));
            }
        }
    }
    if outside.is_empty() {
        return None;
    }
    Some(format!(
        "\"{}\": {} outside the usual band ({} to {} {})",
        e.title,
        outside.join(", "),
        note.soft_min.map_or("no minimum".into(), |m| m.to_string()),
        note.soft_max.map_or("no maximum".into(), |m| m.to_string()),
        d.units
    ))
}

/// Where the mark of a verified definition is kept: in the config folder, never in a file that travels with the
/// definition (a third party's sidecar cannot say it is verified).
fn verified_path(config: &Path, sha: &str) -> PathBuf {
    config.join("definitions").join(sha).join("verified")
}

/// Whether I have verified the definition with this SHA-256.
pub fn is_verified(config: &Path, sha: &str) -> bool {
    sha.len() == 64
        && sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        && verified_path(config, sha).is_file()
}

/// Marks the definition with this SHA-256 as verified (my act, from the Review screen).
pub fn verify(config: &Path, sha: &str) -> Result<(), String> {
    if sha.len() != 64 || !sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err("not a SHA-256".into());
    }
    let p = verified_path(config, sha);
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    std::fs::write(
        &p,
        "Verified by me, by this definition's SHA-256: its hard limits are trusted.\n",
    )
    .map_err(|e| format!("{}: {e}", p.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emissions::test_def;
    use crate::sidecar::{parse, render, Kind as SKind};

    fn text(extra: &str) -> String {
        format!(
            "format_version = 3\nkind = \"sidecar\"\ndefinition_sha256 = \"{}\"\n{extra}",
            "a".repeat(64)
        )
    }

    #[test]
    fn sidecar_maps_parse_and_round_trip() {
        let t = text(
            "maps = [\n  { id = 3, title = \"Spark\", soft_min = 5, soft_max = 30.5, level = \"expert\", live = \"Spark advance\", does = \"Sets timing.\", raise = \"More power, more knock risk.\", lower = \"Less power.\", usual = \"10 to 30 deg\" },\n  { title = \"Boost\" },\n]\n",
        );
        let f = parse(&t).unwrap();
        assert_eq!(f.maps.len(), 2);
        assert_eq!(f.maps[0].soft_max, Some(30.5));
        assert_eq!(f.maps[0].level, Some(Sublevel::Expert));
        assert_eq!(f.maps[0].live.as_deref(), Some("Spark advance"));
        assert_eq!(f.map_note(Some(3), "x").unwrap().title, "Spark");
        let back = parse(&render(&f)).unwrap();
        assert_eq!(back, f);
        assert!(render(&f).contains("format_version = 3"));
        // a file with none is still version 1
        assert!(render(&File::new(SKind::Sidecar, b"x")).contains("format_version = 1"));
        for (bad, why) in [
            (
                "maps = [{ title = \"A\", soft_min = 9, soft_max = 1 }]\n",
                "above soft_max",
            ),
            ("maps = [{ title = \"A\", level = \"easy\" }]\n", "neither"),
            ("maps = [{ title = \"A\", page = 1 }]\n", "unknown key"),
            ("maps = [{ soft_min = 1 }]\n", "no title"),
            (
                "maps = [{ title = \"A\", soft_min = \"x\" }]\n",
                "not a number",
            ),
            ("maps = 5\n", "not a list"),
        ] {
            let got = parse(&text(bad)).unwrap_err();
            assert!(got.contains(why), "{bad}: {got}");
        }
        // version 2 has no maps key; a recipe has none
        let v2 = text("maps = []\n").replace("= 3", "= 2");
        assert!(parse(&v2).unwrap_err().contains("unknown key \"maps\""));
        let rec = text("maps = [{ title = \"A\" }]\n").replace("\"sidecar\"", "\"recipe\"");
        assert!(parse(&rec).unwrap_err().contains("not to a recipe"));
    }

    fn file_with(note: MapNote) -> File {
        let mut f = File::new(SKind::Sidecar, b"x");
        f.maps = vec![note];
        f
    }

    #[test]
    fn a_sidecar_that_widens_a_band_or_lowers_a_level_is_refused() {
        let mut def = test_def(false, "Valve");
        // Spark's hard limits: 0 to 40
        for e in &mut def.elements {
            if e.title == "Spark" {
                if let Kind::Table(t) = &mut e.kind {
                    t.z.min = Some(0.0);
                    t.z.max = Some(40.0);
                }
            }
        }
        let note = |min, max, level| MapNote {
            title: "Spark".into(),
            soft_min: min,
            soft_max: max,
            level,
            ..MapNote::default()
        };
        let never = |_: &Element| false;
        // inside: fine
        assert!(check_sidecar(&def, &file_with(note(Some(5.0), Some(35.0), None)), never).is_ok());
        // wider than the hard limits: refused, either side
        let e =
            check_sidecar(&def, &file_with(note(Some(-5.0), Some(35.0), None)), never).unwrap_err();
        assert!(e.contains("only narrows"), "{e}");
        assert!(check_sidecar(&def, &file_with(note(Some(5.0), Some(50.0), None)), never).is_err());
        // a level lower than the base: Guided without a verified recipe is refused; Expert is fine
        let e = check_sidecar(
            &def,
            &file_with(note(None, None, Some(Sublevel::Guided))),
            never,
        )
        .unwrap_err();
        assert!(e.contains("only raises"), "{e}");
        assert!(check_sidecar(
            &def,
            &file_with(note(None, None, Some(Sublevel::Expert))),
            never
        )
        .is_ok());
        // a verified recipe and a band exist and the map is tagged: Guided is its base, and Guided stays allowed
        let mut tagged = def.clone();
        for e in &mut tagged.elements {
            if e.title == "Spark" {
                e.categories = vec!["Ignition".into()];
            }
        }
        let yes = |_: &Element| true;
        assert!(check_sidecar(
            &tagged,
            &file_with(note(None, None, Some(Sublevel::Guided))),
            yes
        )
        .is_ok());
        let sp = tagged.element("Spark").unwrap();
        assert_eq!(level_of(sp, None, yes), Sublevel::Guided);
        // a sidecar may raise it
        let f = file_with(note(None, None, Some(Sublevel::Expert)));
        assert_eq!(level_of(sp, Some(&f), yes), Sublevel::Expert);
        // untagged maps are Expert whatever
        assert_eq!(
            level_of(def.element("Spark").unwrap(), None, yes),
            Sublevel::Expert
        );
        // a map the definition lacks
        let mut ghost = note(None, None, None);
        ghost.title = "Nothing".into();
        assert!(check_sidecar(&def, &file_with(ghost), never).is_err());
    }

    #[test]
    fn crossing_a_soft_limit_needs_a_reason() {
        let def = test_def(false, "Valve");
        let e = def.element("Spark").unwrap();
        let mut rom = Rom::new(vec![0; 0x40]);
        let n = MapNote {
            title: "Spark".into(),
            soft_min: Some(5.0),
            soft_max: Some(30.0),
            ..MapNote::default()
        };
        let Kind::Table(t) = &e.kind else { panic!() };
        // inside the band
        def.set(&mut rom, &t.z, 0, 0, 20.0).unwrap();
        assert_eq!(check_soft(&def, &rom, e, Some(&n), &[(0, 0)], ""), Ok(None));
        // crossing, no reason: refused; blank is no reason
        def.set(&mut rom, &t.z, 0, 1, 33.0).unwrap();
        for r in ["", "   "] {
            let err = check_soft(&def, &rom, e, Some(&n), &[(0, 1)], r).unwrap_err();
            assert!(
                err.contains("needs a reason") && err.contains("33"),
                "{err}"
            );
        }
        // with one: allowed, and said
        let ok = check_soft(&def, &rom, e, Some(&n), &[(0, 1)], " dyno day ")
            .unwrap()
            .unwrap();
        assert!(ok.contains("reason: dyno day"), "{ok}");
        // no band: nothing to cross
        assert_eq!(check_soft(&def, &rom, e, None, &[(0, 1)], ""), Ok(None));
    }

    #[test]
    fn verification_is_by_hash_in_the_config_folder() {
        let d = crate::TestDir::new("verify");
        let sha = crate::moddata::sha256_hex(b"a made-up definition");
        assert!(!is_verified(&d, &sha));
        verify(&d, &sha).unwrap();
        assert!(is_verified(&d, &sha));
        assert!(!is_verified(&d, &crate::moddata::sha256_hex(b"another")));
        assert!(verify(&d, "../etc").is_err() && !is_verified(&d, "../etc"));
    }
}
