//! Finding maps on the Maps page (ICA-138): the category tree, each map's level, the search (titles, descriptions and
//! units), the filters, favorites kept in the definition's sidecar (ICA-139's schema), the maps a recent drive's columns
//! fit, and the files of the garage's vehicle folders to open from. Everything here only reads, but favorites, which
//! are written to the sidecar.

use icarus_core::def::{Definition, Element, Kind};
use icarus_core::sidecar::{self, Favorite};
use std::path::{Path, PathBuf};

/// The heading of the maps the definition gives no category.
pub(crate) const OTHER: &str = "Other";

/// A map's level inside Tuning: Tuning for a map its definition puts in a category, Expert for one it leaves untagged
/// (nothing says what it is for, so it is shown only to someone who asked for everything).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Level {
    Tuning,
    Expert,
}

pub(crate) fn level_of(e: &Element) -> Level {
    if e.categories.iter().any(|c| !c.trim().is_empty()) {
        Level::Tuning
    } else {
        Level::Expert
    }
}

/// The category tree of the maps `shown` (indexes into the definition's elements, in its order): a heading per
/// category, in the order the definition first uses them, each with its maps in the definition's order; a map in
/// several categories is under each; the maps with none under `OTHER`, last.
pub(crate) fn tree(def: &Definition, shown: &[usize]) -> Vec<(String, Vec<usize>)> {
    let mut out: Vec<(String, Vec<usize>)> = vec![];
    let mut other = vec![];
    for &i in shown {
        let cats: Vec<&str> = def.elements[i]
            .categories
            .iter()
            .map(|c| c.trim())
            .filter(|c| !c.is_empty())
            .collect();
        if cats.is_empty() {
            other.push(i);
        }
        for c in cats {
            match out.iter_mut().find(|(name, _)| name == c) {
                Some((_, v)) if !v.contains(&i) => v.push(i),
                Some(_) => {}
                None => out.push((c.to_string(), vec![i])),
            }
        }
    }
    if !other.is_empty() {
        out.push((OTHER.to_string(), other));
    }
    out
}

/// The units an element's values and axes are in, as the definition gives them (empty ones left out).
fn units<'a>(def: &'a Definition, e: &'a Element) -> Vec<&'a str> {
    let v: Vec<&str> = match &e.kind {
        Kind::Table(t) => vec![
            t.z.units.as_str(),
            def.axis_units(&t.x),
            def.axis_units(&t.y),
        ],
        Kind::Constant(d) => vec![d.units.as_str()],
        Kind::Flag(_) => vec![],
    };
    v.into_iter().filter(|u| !u.trim().is_empty()).collect()
}

/// The units of a table's axes, as the definition gives them.
fn axis_units<'a>(def: &'a Definition, e: &'a Element) -> Vec<&'a str> {
    match &e.kind {
        Kind::Table(t) => [def.axis_units(&t.x), def.axis_units(&t.y)]
            .into_iter()
            .filter(|u| !u.trim().is_empty())
            .collect(),
        _ => vec![],
    }
}

/// Whether the search `q` (lowercase) finds `e`: in its title, its description, or a unit its values or axes are in
/// ("°f", "rpm"), as the definition gives it or, with the customary units chosen (ICA-142), as it is shown ("mph" for a
/// map kept in "kph"); the empty search finds every map.
pub(crate) fn matches(def: &Definition, e: &Element, q: &str, customary: bool) -> bool {
    q.is_empty()
        || e.title.to_lowercase().contains(q)
        || e.description.to_lowercase().contains(q)
        || units(def, e).iter().any(|u| {
            u.to_lowercase().contains(q)
                || (customary
                    && icarus_core::mapunits::Shown::new(u, true)
                        .unit
                        .to_lowercase()
                        .contains(q))
        })
}

/// A unit as two are compared: trimmed, in lowercase.
fn unit_key(u: &str) -> String {
    u.trim().to_lowercase()
}

/// The unit in a recording column's name: what its brackets at the end hold ("Engine speed [rpm]": "rpm"); None for a
/// column without one and for a module's raw answers ("[hex]").
fn column_unit(name: &str) -> Option<String> {
    let inner = name.trim().strip_suffix(']')?;
    let u = &inner[inner.rfind('[')? + 1..];
    let k = unit_key(u);
    (!k.is_empty() && k != "hex").then_some(k)
}

/// The recording whose columns the "used in the last log" filter goes by, and the units of its columns.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LastLog {
    pub(crate) name: String,
    pub(crate) units: Vec<String>,
    /// Where the recording is, for the Maps page's drive overlay (ICA-150); None where only its columns are known.
    pub(crate) path: Option<std::path::PathBuf>,
}

impl LastLog {
    /// From a recording's column names.
    pub(crate) fn of(name: &str, columns: &[String]) -> LastLog {
        let mut units: Vec<String> = columns.iter().filter_map(|c| column_unit(c)).collect();
        units.sort();
        units.dedup();
        LastLog {
            name: name.to_string(),
            units,
            path: None,
        }
    }

    /// The rule, in words, for the filter's hover.
    pub(crate) fn rule(&self) -> String {
        format!(
            "Maps with an axis in a unit one of {}'s columns is in: the unit the definition gives the axis, and the \
             unit in brackets at the end of the column's name, the same apart from capitals and spaces at the ends. \
             Its units: {}",
            self.name,
            if self.units.is_empty() {
                "none".to_string()
            } else {
                self.units.join(", ")
            }
        )
    }

    /// Whether a recording with these columns could have run through `e`: one of its axes is in one of their units.
    pub(crate) fn uses(&self, def: &Definition, e: &Element) -> bool {
        axis_units(def, e)
            .iter()
            .any(|u| self.units.contains(&unit_key(u)))
    }
}

/// The vehicle's most recent recording, read for its columns' units: for a vehicle with a folder in the garage, the
/// newest of its drives (its Logs and the shared logs folder, as its maintenance card counts them: another vehicle's and
/// those made on a stand-in left out); else (no vehicle folder: none named, or the simulated vehicle) the newest
/// recording of all that was not made on a stand-in (the simulated vehicle, a replayed capture: no vehicle's drive).
/// Only each recording's `#` lines and header are read (`maintenance::head_and_tail`, within its first 64 KiB).
pub(crate) fn last_log(folder: Option<&Path>) -> Option<LastLog> {
    use icarus_obd::{drivelog, maintenance};
    let folders = drivelog::folders();
    let head = |p: &Path| maintenance::head_and_tail(p, 0);
    let (path, header) = match folder {
        Some(d) => {
            let shared = folders.first().cloned().unwrap_or_default();
            let p = maintenance::recordings_for(&icarus_obd::garage::library(), d, &shared)
                .paths
                .into_iter()
                .next()?;
            let h = head(&p)?.1?;
            (p, h)
        }
        None => drivelog::list(&folders).into_iter().find_map(|p| {
            let (hashes, header, _) = head(&p)?;
            (!drivelog::made_on_stand_in(&hashes)).then_some((p, header?))
        })?,
    };
    let name = path
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut log = LastLog::of(&name, &drivelog::columns(&header));
    log.path = Some(path);
    Some(log)
}

/// What the list shows: the search and the filters.
pub(crate) struct Filter<'a> {
    /// In lowercase.
    pub(crate) query: &'a str,
    pub(crate) only_changed: bool,
    pub(crate) only_favorites: bool,
    /// The recording the "used in the last log" filter goes by, when it is on.
    pub(crate) last_log: Option<&'a LastLog>,
    /// Map values shown in the customary units (ICA-142): the search finds a map by the unit it is shown in too.
    pub(crate) customary: bool,
    /// The window's level for maps: Expert shows every map, Tuning those its definition gives a category.
    pub(crate) level: Level,
}

/// The maps the filter lets through (indexes into the definition's elements), and how many it holds back only for
/// their level.
pub(crate) fn shown(
    def: &Definition,
    f: &Filter,
    changed: &[bool],
    favorites: &[Favorite],
) -> (Vec<usize>, usize) {
    let mut above = 0;
    let mut out = vec![];
    for (i, e) in def.elements.iter().enumerate() {
        let passes = (!f.only_changed || changed.get(i).copied().unwrap_or(false))
            && (!f.only_favorites || is_favorite(favorites, e))
            && f.last_log.is_none_or(|l| l.uses(def, e))
            && matches(def, e, f.query, f.customary);
        if !passes {
            continue;
        }
        if level_of(e) > f.level {
            above += 1;
        } else {
            out.push(i);
        }
    }
    (out, above)
}

/// Whether `e` is among `favorites` (by its id where the definition gives one, else by its title).
pub(crate) fn is_favorite(favorites: &[Favorite], e: &Element) -> bool {
    favorites.iter().any(|f| f.is(e.id, &e.title))
}

/// My config folder (`~/.config/icarus`), where a sidecar goes when the definition's folder cannot be written to.
pub(crate) fn config_dir() -> Option<PathBuf> {
    icarus_obd::vehicles::user_dir().and_then(|d| d.parent().map(Path::to_path_buf))
}

/// The favorites kept for the definition at `def` (its sidecar, beside it or in `config`), and anything to say about
/// the sidecar (one that does not read, or another definition's passed over).
pub(crate) fn favorites(def: &Path, config: &Path) -> (Vec<Favorite>, Option<String>) {
    match sidecar::load(def, config, sidecar::Kind::Sidecar) {
        Ok(l) => (
            l.file.map(|(f, _)| f.favorites).unwrap_or_default(),
            l.passed_over,
        ),
        Err(e) => (vec![], Some(format!("favorites not read: {e}"))),
    }
}

/// Marks the map `e` as a favorite of the definition at `def`, or not (`on`), in its sidecar (its note kept): by its
/// id where the definition gives one, else by its title. The favorites as kept. A sidecar that does not read, or is
/// another definition's, is left as it is and the change refused with the reason.
pub(crate) fn set_favorite(
    def: &Path,
    config: &Path,
    e: &Element,
    on: bool,
) -> Result<Vec<Favorite>, String> {
    let loaded = sidecar::load(def, config, sidecar::Kind::Sidecar)?;
    let mut f = match loaded.file {
        Some((f, _)) => f,
        None => {
            let bytes = std::fs::read(def).map_err(|e| format!("{}: {e}", def.display()))?;
            sidecar::File::new(sidecar::Kind::Sidecar, &bytes)
        }
    };
    f.favorites.retain(|x| !x.is(e.id, &e.title));
    if on {
        f.favorites.push(Favorite {
            id: e.id,
            title: e.title.clone(),
        });
    }
    sidecar::save(def, config, &f)?;
    Ok(f.favorites)
}

/// Which path box a file chosen from the vehicle folders goes into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Pick {
    Definition,
    Image,
    Compare,
}

/// The files of the garage `lib`'s vehicle folders that fit a box: definitions (`.xdf`, `.a2l`, EcuFlash and RomRaider
/// `.xml`, WinOLS's map list as `.csv` or `.json`) from each folder's Definitions, images from its OEM tunes and Custom tunes (the `.toml` files beside them left
/// out), and for the box to compare with, images and versions (`.version.toml`). Each as "vehicle / folder / file" and
/// its path, the vehicles in the garage's order.
pub(crate) fn vehicle_files(lib: &Path, pick: Pick) -> Vec<(String, PathBuf)> {
    let mut out = vec![];
    for (vin, name, dir) in icarus_obd::garage::vehicles_in(lib) {
        let vehicle = name.unwrap_or(vin);
        let folders: &[&str] = match pick {
            Pick::Definition => &["Definitions"],
            Pick::Image | Pick::Compare => &icarus_obd::imageid::IMAGE_FOLDERS,
        };
        for folder in folders {
            for (file, _) in icarus_obd::garage::files(&dir, folder) {
                let lower = file.to_lowercase();
                let fits = match pick {
                    Pick::Definition => {
                        lower.ends_with(".xdf")
                            || lower.ends_with(".a2l")
                            || lower.ends_with(".xml")
                            || lower.ends_with(".csv")
                            || lower.ends_with(".json")
                    }
                    Pick::Image => !lower.ends_with(".toml"),
                    Pick::Compare => !lower.ends_with(".toml") || lower.ends_with(".version.toml"),
                };
                if fits {
                    out.push((
                        format!("{vehicle} / {folder} / {file}"),
                        dir.join(folder).join(&file),
                    ));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TestHome;

    /// A definition written for these tests: three maps in two categories (one in both), one value and one map with
    /// no category. Units on values and axes.
    const DEF: &str = r#"<XDFFORMAT version="1.70">
  <XDFHEADER>
    <deftitle>Made up</deftitle>
    <CATEGORY index="0x0" name="Ignition" />
    <CATEGORY index="0x1" name="Fuel" />
  </XDFHEADER>
  <XDFTABLE uniqueid="0x1">
    <title>Spark base</title>
    <CATEGORYMEM index="0" category="1" />
    <XDFAXIS id="x"><EMBEDDEDDATA mmedaddress="0x00" mmedelementsizebits="8" mmedcolcount="2" /><indexcount>2</indexcount><units>RPM</units></XDFAXIS>
    <XDFAXIS id="y" uniqueid="0x0"><indexcount>2</indexcount></XDFAXIS>
    <XDFAXIS id="z"><EMBEDDEDDATA mmedaddress="0x10" mmedelementsizebits="8" mmedrowcount="2" mmedcolcount="2" /><units>deg</units></XDFAXIS>
  </XDFTABLE>
  <XDFTABLE uniqueid="0x2">
    <title>Fuel base</title>
    <CATEGORYMEM index="0" category="2" />
    <XDFAXIS id="x" uniqueid="0x0"><indexcount>2</indexcount></XDFAXIS>
    <XDFAXIS id="y"><EMBEDDEDDATA mmedaddress="0x04" mmedelementsizebits="8" mmedcolcount="2" /><indexcount>2</indexcount><units>°F</units></XDFAXIS>
    <XDFAXIS id="z"><EMBEDDEDDATA mmedaddress="0x18" mmedelementsizebits="8" mmedrowcount="2" mmedcolcount="2" /></XDFAXIS>
  </XDFTABLE>
  <XDFTABLE uniqueid="0x3">
    <title>Warm-up spark</title>
    <CATEGORYMEM index="0" category="1" />
    <CATEGORYMEM index="1" category="2" />
    <XDFAXIS id="x" uniqueid="0x0"><indexcount>2</indexcount></XDFAXIS>
    <XDFAXIS id="y" uniqueid="0x0"><indexcount>1</indexcount></XDFAXIS>
    <XDFAXIS id="z"><EMBEDDEDDATA mmedaddress="0x20" mmedelementsizebits="8" mmedrowcount="1" mmedcolcount="2" /></XDFAXIS>
  </XDFTABLE>
  <XDFCONSTANT uniqueid="0x4">
    <title>Rev limit</title>
    <description>Where fuel is cut</description>
    <CATEGORYMEM index="0" category="2" />
    <EMBEDDEDDATA mmedaddress="0x28" mmedelementsizebits="8" />
    <units>rpm</units>
  </XDFCONSTANT>
  <XDFTABLE uniqueid="0x5">
    <title>Unknown table</title>
    <XDFAXIS id="x" uniqueid="0x0"><indexcount>2</indexcount></XDFAXIS>
    <XDFAXIS id="y" uniqueid="0x0"><indexcount>1</indexcount></XDFAXIS>
    <XDFAXIS id="z"><EMBEDDEDDATA mmedaddress="0x2A" mmedelementsizebits="8" mmedrowcount="1" mmedcolcount="2" /></XDFAXIS>
  </XDFTABLE>
</XDFFORMAT>"#;

    fn def() -> Definition {
        icarus_core::def::parse_any(DEF.as_bytes())
            .unwrap()
            .definition
    }

    fn titles(def: &Definition, v: &[usize]) -> Vec<String> {
        v.iter().map(|i| def.elements[*i].title.clone()).collect()
    }

    /// ICA-138's done: a test definition's categories build the tree: a heading per category in the order the
    /// definition first uses them, a map in two categories under both, the untagged map under Other, last.
    #[test]
    fn a_definitions_categories_build_the_tree() {
        let d = def();
        let all: Vec<usize> = (0..d.elements.len()).collect();
        let t: Vec<(String, Vec<String>)> = tree(&d, &all)
            .into_iter()
            .map(|(c, v)| (c, titles(&d, &v)))
            .collect();
        assert_eq!(
            t,
            [
                (
                    "Ignition".to_string(),
                    vec!["Spark base".to_string(), "Warm-up spark".to_string()]
                ),
                (
                    "Fuel".to_string(),
                    vec![
                        "Fuel base".to_string(),
                        "Warm-up spark".to_string(),
                        "Rev limit".to_string()
                    ]
                ),
                (OTHER.to_string(), vec!["Unknown table".to_string()]),
            ]
        );
        // only what is shown: a heading with nothing shown is left out
        let t = tree(&d, &[1]);
        assert_eq!(t, [("Fuel".to_string(), vec![1])]);
    }

    /// ICA-138's done: an untagged map is Expert, a map with a category Tuning; at the Tuning level the untagged map is
    /// held back (and counted), at Expert every map shows.
    #[test]
    fn untagged_maps_are_expert() {
        let d = def();
        let levels: Vec<Level> = d.elements.iter().map(level_of).collect();
        assert_eq!(
            levels,
            [
                Level::Tuning,
                Level::Tuning,
                Level::Tuning,
                Level::Tuning,
                Level::Expert
            ]
        );
        let mut f = Filter {
            query: "",
            only_changed: false,
            only_favorites: false,
            last_log: None,
            customary: false,
            level: Level::Tuning,
        };
        let (v, above) = shown(&d, &f, &[], &[]);
        assert_eq!((v, above), (vec![0, 1, 2, 3], 1));
        f.level = Level::Expert;
        assert_eq!(shown(&d, &f, &[], &[]), (vec![0, 1, 2, 3, 4], 0));
    }

    /// The search finds a map by a unit of its values or axes ("°F", "rpm", any capitals), its title or description;
    /// the filters for favorites and changes hold back what they do not let through.
    #[test]
    fn the_search_finds_units_and_the_filters_hold_back() {
        let d = def();
        let find = |q: &str| {
            let f = Filter {
                query: &q.to_lowercase(),
                only_changed: false,
                only_favorites: false,
                last_log: None,
                customary: false,
                level: Level::Expert,
            };
            titles(&d, &shown(&d, &f, &[], &[]).0)
        };
        assert_eq!(find("°F"), ["Fuel base"]);
        assert_eq!(find("rpm"), ["Spark base", "Rev limit"]);
        assert_eq!(find("DEG"), ["Spark base"]);
        assert_eq!(find("fuel is cut"), ["Rev limit"]);
        assert!(find("psi").is_empty());
        let f = Filter {
            query: "",
            only_changed: true,
            only_favorites: true,
            last_log: None,
            customary: false,
            level: Level::Expert,
        };
        let changed = [true, true, false, false, true];
        let favorites = [
            Favorite {
                id: Some(2),
                title: "Fuel base".into(),
            },
            Favorite {
                id: Some(4),
                title: "Rev limit".into(),
            },
        ];
        assert_eq!(
            titles(&d, &shown(&d, &f, &changed, &favorites).0),
            ["Fuel base"]
        );
    }

    /// ICA-142: with the customary units chosen, the search finds a map by the unit it is shown in as well as the one
    /// the definition gives ("mph" and "kph" for a map kept in "kph", "°f" for an axis kept in "degC"); with metric
    /// chosen, by the definition's alone. The last-log filter goes by the definition's units either way (a recording
    /// keeps the units it was made in).
    #[test]
    fn the_search_finds_the_unit_a_map_is_shown_in() {
        let d = icarus_core::def::parse_any(
            br#"<XDFFORMAT version="1.70">
  <XDFTABLE uniqueid="0x1">
    <title>Speed limit</title>
    <XDFAXIS id="x"><EMBEDDEDDATA mmedaddress="0x00" mmedelementsizebits="8" mmedcolcount="2" /><indexcount>2</indexcount><units>degC</units></XDFAXIS>
    <XDFAXIS id="y" uniqueid="0x0"><indexcount>1</indexcount></XDFAXIS>
    <XDFAXIS id="z"><EMBEDDEDDATA mmedaddress="0x10" mmedelementsizebits="8" mmedrowcount="1" mmedcolcount="2" /><units>kph</units></XDFAXIS>
  </XDFTABLE>
  <XDFTABLE uniqueid="0x2">
    <title>Spark</title>
    <XDFAXIS id="x" uniqueid="0x0"><indexcount>2</indexcount></XDFAXIS>
    <XDFAXIS id="y" uniqueid="0x0"><indexcount>1</indexcount></XDFAXIS>
    <XDFAXIS id="z"><EMBEDDEDDATA mmedaddress="0x20" mmedelementsizebits="8" mmedrowcount="1" mmedcolcount="2" /><units>deg</units></XDFAXIS>
  </XDFTABLE>
</XDFFORMAT>"#,
        )
        .unwrap()
        .definition;
        let find = |q: &str, customary: bool| {
            let f = Filter {
                query: &q.to_lowercase(),
                only_changed: false,
                only_favorites: false,
                last_log: None,
                customary,
                level: Level::Expert,
            };
            titles(&d, &shown(&d, &f, &[], &[]).0)
        };
        assert_eq!(find("mph", true), ["Speed limit"]);
        assert_eq!(find("°F", true), ["Speed limit"]);
        assert_eq!(find("kph", true), ["Speed limit"]);
        assert!(find("mph", false).is_empty());
        assert!(find("°F", false).is_empty());
        assert_eq!(find("deg", true), ["Speed limit", "Spark"]);
    }

    /// The newest recording of all, with no vehicle folder, passes over one made on a stand-in (the simulated
    /// vehicle): its header read, not the drive.
    #[test]
    fn the_last_log_with_no_vehicle_folder_is_no_stand_ins() {
        let home = TestHome::new("maps-lastlog");
        let logs = home.dir.join("Documents/Icarus/logs");
        std::fs::create_dir_all(&logs).unwrap();
        assert_eq!(last_log(None), None);
        let older = logs.join("older.csv");
        std::fs::write(
            &older,
            "# adapter: made up\ntime_s,\"Engine speed [rpm]\"\n0,700\n",
        )
        .unwrap();
        let sim = logs.join("sim.csv");
        std::fs::write(
            &sim,
            format!(
                "{}\ntime_s,\"Coolant temperature [°C]\"\n0,90\n",
                icarus_obd::drivelog::stand_in_line(icarus_obd::link::StandIn::Sim)
            ),
        )
        .unwrap();
        // the stand-in's recording is the newer one
        let later =
            std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(2_000_000_000);
        std::fs::File::options()
            .write(true)
            .open(&sim)
            .unwrap()
            .set_modified(later)
            .unwrap();
        let l = last_log(None).unwrap();
        assert_eq!(
            (l.name.as_str(), l.units.as_slice()),
            ("older.csv", &["rpm".to_string()][..])
        );
    }

    /// "Used in the last log": a map whose axis is in a unit a column of the recording is in (the brackets at the
    /// end of its name, capitals aside); a map whose values alone are in it, or with no units on its axes, is not.
    #[test]
    fn the_last_log_filter_matches_axis_units_to_columns() {
        let d = def();
        let log = LastLog::of(
            "drive.csv",
            &[
                "Engine speed [rpm]".to_string(),
                "Coolant temperature [°C]".to_string(),
                "7E0 22 1F01 answer [hex]".to_string(),
                "Note".to_string(),
            ],
        );
        assert_eq!(log.units, ["rpm", "°c"]);
        let f = Filter {
            query: "",
            only_changed: false,
            only_favorites: false,
            last_log: Some(&log),
            customary: false,
            level: Level::Expert,
        };
        assert_eq!(titles(&d, &shown(&d, &f, &[], &[]).0), ["Spark base"]);
        assert!(log.rule().contains("drive.csv") && log.rule().contains("rpm, °c"));
    }

    /// Favorites marked and unmarked through the sidecar beside the definition (a scratch home's), read back in the
    /// order marked; the definition changed since: its old sidecar is refused, left as it is, and the change refused.
    #[test]
    fn favorites_are_kept_in_the_definitions_sidecar() {
        let home = TestHome::new("maps-favorites");
        let defp = home.dir.join("made-up.xdf");
        std::fs::write(&defp, DEF).unwrap();
        let config = config_dir().unwrap();
        assert!(config.starts_with(&home.dir), "{config:?}");
        assert_eq!(favorites(&defp, &config), (vec![], None));
        let d = def();
        let (rev, spark) = (&d.elements[3], &d.elements[0]);
        set_favorite(&defp, &config, rev, true).unwrap();
        let kept = set_favorite(&defp, &config, spark, true).unwrap();
        let titles = |v: &[Favorite]| {
            v.iter()
                .map(|f| (f.id, f.title.clone()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            titles(&kept),
            [
                (Some(4), "Rev limit".to_string()),
                (Some(1), "Spark base".to_string())
            ]
        );
        assert_eq!(favorites(&defp, &config).0, kept);
        assert!(is_favorite(&kept, spark) && !is_favorite(&kept, &d.elements[1]));
        // a map titled the same with another id is not it
        let mut twin = spark.clone();
        twin.id = Some(9);
        assert!(!is_favorite(&kept, &twin));
        assert_eq!(
            titles(&set_favorite(&defp, &config, rev, false).unwrap()),
            [(Some(1), "Spark base".to_string())]
        );
        let side = home.dir.join("made-up.xdf.sidecar.toml");
        assert!(side.exists());
        std::fs::write(&defp, DEF.replace("Made up", "Edited")).unwrap();
        let before = std::fs::read_to_string(&side).unwrap();
        let (none, why) = favorites(&defp, &config);
        assert!(none.is_empty() && why.is_some_and(|w| w.contains("another definition")));
        assert!(set_favorite(&defp, &config, spark, true).is_err());
        assert_eq!(std::fs::read_to_string(&side).unwrap(), before);
    }

    /// The vehicle folders' files offered for each box: definitions from Definitions; images from OEM tunes and Custom
    /// tunes without the versions beside them; for comparing, images and versions.
    #[test]
    fn the_vehicle_folders_files_fit_their_box() {
        let home = TestHome::new("maps-browse");
        let lib = home.dir.join("Documents/Icarus/Vehicles");
        let dir = lib.join("Made-up truck");
        for f in ["OEM tunes", "Custom tunes", "Definitions"] {
            std::fs::create_dir_all(dir.join(f)).unwrap();
        }
        std::fs::write(
            dir.join("vehicle.toml"),
            "vin = \"1M8GDM9AXKP042788\"\nname = \"Made-up truck\"\n",
        )
        .unwrap();
        for f in [
            "Definitions/made-up.xdf",
            "Definitions/made-up.xdf.sidecar.toml",
            "OEM tunes/stock.bin",
            "Custom tunes/stock - Tow.version.toml",
        ] {
            std::fs::write(dir.join(f), "made up").unwrap();
        }
        let names = |p: Pick| -> Vec<String> {
            vehicle_files(&lib, p).into_iter().map(|(n, _)| n).collect()
        };
        assert_eq!(
            names(Pick::Definition),
            ["Made-up truck / Definitions / made-up.xdf"]
        );
        assert_eq!(
            names(Pick::Image),
            ["Made-up truck / OEM tunes / stock.bin"]
        );
        assert_eq!(
            names(Pick::Compare),
            [
                "Made-up truck / OEM tunes / stock.bin",
                "Made-up truck / Custom tunes / stock - Tow.version.toml"
            ]
        );
        assert_eq!(
            vehicle_files(&lib, Pick::Image)[0].1,
            dir.join("OEM tunes/stock.bin")
        );
    }
}
