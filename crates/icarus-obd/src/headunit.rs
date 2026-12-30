//! Which head unit a vehicle has, and what is known of it (ICA-287): its maker, how it is updated, whether owners have a
//! tool of their own for it and that tool's warnings. From what the unit answered to an identity read Icarus makes
//! anyway, or from what I type off its version screen. Nothing is sent for it, and Icarus changes nothing on one: the
//! facts are in `data/head-units.toml`, each with its source.

use serde::Deserialize;

const UNITS_TOML: &str = include_str!("../data/head-units.toml");

/// Said with every unit.
pub const NEVER: &str =
    "Icarus only names it: it never opens, changes or updates a head unit. A tool of owners' is theirs, not checked here.";

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Unit {
    pub name: String,
    #[serde(default)]
    begins: Vec<String>,
    #[serde(default)]
    holds: Vec<String>,
    #[serde(default)]
    versions: Vec<String>,
    #[serde(default)]
    level: Vec<Level>,
    #[serde(default)]
    fits: Vec<Fits>,
    /// Where on the unit it says what it is.
    #[serde(rename = "where")]
    pub place: String,
    pub update: String,
    pub owners: String,
    #[serde(default)]
    pub warnings: Vec<String>,
    pub sources: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Level {
    begins: String,
    name: String,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Fits {
    make: String,
    from: u16,
    to: u16,
    /// Empty: any model.
    models: Vec<String>,
}

#[derive(Deserialize)]
struct UnitFile {
    unit: Vec<Unit>,
}

/// The head units Icarus knows.
pub fn units() -> Vec<Unit> {
    toml::from_str::<UnitFile>(UNITS_TOML)
        .map(|f| f.unit)
        .unwrap_or_default()
}

/// Letters and digits only, upper case.
fn plain(s: &str) -> Vec<u8> {
    s.bytes()
        .filter(u8::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// Whether `text` begins with `pattern` (`?` any character, `#` a digit).
fn begins(text: &[u8], pattern: &str) -> bool {
    text.len() >= pattern.len()
        && pattern.bytes().zip(text).all(|(p, c)| match p {
            b'?' => true,
            b'#' => c.is_ascii_digit(),
            p => p == *c,
        })
}

impl Unit {
    /// How long the longest of its patterns that fits `text` is.
    fn fit(&self, text: &[u8]) -> Option<usize> {
        let b = self.begins.iter().filter(|p| begins(text, p));
        let v = self
            .versions
            .iter()
            .filter(|p| p.len() == text.len() && begins(text, p));
        let h = self
            .holds
            .iter()
            .filter(|p| text.windows(p.len()).any(|w| w == p.as_bytes()));
        b.chain(v).chain(h).map(String::len).max()
    }

    fn level(&self, text: &[u8]) -> Option<&str> {
        self.level
            .iter()
            .find(|l| begins(text, &l.begins))
            .map(|l| l.name.as_str())
    }
}

/// A unit named from a text, and its trim when the text gives it.
#[derive(Clone, Debug, PartialEq)]
pub struct Named {
    pub unit: Unit,
    pub level: Option<String>,
}

/// The unit a model ID, version, part number, update file's name or name tells of; None when Icarus does not know it.
pub fn identify(text: &str) -> Option<Named> {
    let t = plain(text);
    let mut best: Option<(usize, Unit)> = None;
    for u in units() {
        if let Some(n) = u.fit(&t) {
            if best.as_ref().is_none_or(|(m, _)| n > *m) {
                best = Some((n, u));
            }
        }
    }
    best.map(|(_, unit)| Named {
        level: unit.level(&t).map(str::to_string),
        unit,
    })
}

/// The unit a module's identity values (`uds::module_identity`) tell of, in one line; None for any other module.
pub fn of_identity(identity: &[(&str, String)]) -> Option<String> {
    identity
        .iter()
        .filter(|(what, _)| !crate::uds::is_vin_name(what))
        .find_map(|(_, v)| identify(v))
        .map(|n| match n.level {
            Some(l) => format!("{} ({l})", n.unit.name),
            None => n.unit.name,
        })
}

/// The units makers list for a vehicle ("2017 Toyota Tacoma"). It may have another one.
pub fn of_vehicle(description: &str) -> Vec<Unit> {
    let d = crate::garage::Described::parse(description);
    let Some(year) = d.year else {
        return vec![];
    };
    // the description keeps a model's first word apart ("Corolla", "Hatchback 2.0L")
    let model = plain(&format!("{} {}", d.model, d.rest));
    // the longest model name that fits: a Prius Prime is not a Prius, nor a Corolla Hatchback a Corolla
    let fit = |f: &Fits| -> Option<usize> {
        if !f.make.eq_ignore_ascii_case(d.make.trim()) || !(f.from..=f.to).contains(&year) {
            return None;
        }
        if f.models.is_empty() {
            return Some(0);
        }
        f.models
            .iter()
            .map(|m| plain(m))
            .filter(|m| model.starts_with(m))
            .map(|m| m.len())
            .max()
    };
    let found: Vec<(usize, Unit)> = units()
        .into_iter()
        .filter_map(|u| Some((u.fits.iter().filter_map(fit).max()?, u)))
        .collect();
    let most = found.iter().map(|(n, _)| *n).max();
    found
        .into_iter()
        .filter(|(n, _)| Some(*n) == most)
        .map(|(_, u)| u)
        .collect()
}

/// What is known of a unit, a line each.
pub fn lines(u: &Unit) -> Vec<String> {
    let mut out = vec![
        format!("where it says so  {}", u.place),
        format!("updated by        {}", u.update),
        format!("owners' tools     {}", u.owners),
    ];
    out.extend(u.warnings.iter().map(|w| format!("careful           {w}")));
    out.push(format!("sources           {}", u.sources.join("; ")));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(text: &str) -> Option<(String, Option<String>)> {
        identify(text).map(|n| (n.unit.name, n.level))
    }

    /// The file reads, each unit has a source, and every pattern is in the form it is compared in.
    #[test]
    fn the_file_is_whole() {
        let all: Vec<Unit> = toml::from_str::<UnitFile>(UNITS_TOML).unwrap().unit;
        assert!(all.len() >= 12);
        for u in &all {
            assert!(!u.sources.is_empty(), "{}", u.name);
            let patterns = u.begins.iter().chain(&u.holds).chain(&u.versions);
            assert!(patterns.clone().count() > 0, "{}", u.name);
            for p in patterns.chain(u.level.iter().map(|l| &l.begins)) {
                assert!(p.len() >= 2, "{p}");
                assert!(
                    p.bytes().all(|c| c.is_ascii_uppercase()
                        || c.is_ascii_digit()
                        || b"?#".contains(&c)),
                    "{p}"
                );
            }
        }
    }

    /// Model IDs, versions, part numbers and names as the makers' bulletins and owners' pages write them.
    #[test]
    fn a_unit_is_named_from_what_its_screen_says() {
        for (text, unit, level) in [
            (
                "17TDT0NA-EA00",
                "3.0, made by Pioneer",
                Some("Entune 3.0 Audio"),
            ),
            (
                "17tdt2na-ea04_1013.kwi",
                "3.0, made by Pioneer",
                Some("Entune 3.0 Premium Audio"),
            ),
            (
                "17TMT2NA-DA 00",
                "3.0, made by Panasonic",
                Some("Entune 3.0 Premium Audio"),
            ),
            (
                "17TDT1NA-CA31",
                "3.0, made by Denso-Ten",
                Some("Entune 3.0 Audio Plus"),
            ),
            ("17TDT0NA-ZZ00", "maker not known", None),
            ("0101A1", "2019), made by Panasonic", None),
            ("86140-04171", "2019), made by Panasonic", None),
            ("861400417100", "2019), made by Panasonic", None),
            (
                "EU.22.46",
                "2019), made by Denso-Ten",
                Some("Entune Audio Plus"),
            ),
            ("AB1.EUR.S5W_M.001.001.250818", "Android (S5W_M)", None),
            ("AB1.USA.S5W_L.001.001.260128", "Linux (S5W_L)", None),
            ("Standard Gen5W", "which kind not known", None),
            ("ccNC", "ccNC", None),
            ("NBT Evo ID6", "NBT Evo", None),
            ("HU-H2", "NBT Evo", None),
        ] {
            let (n, l) = name(text).unwrap_or_else(|| panic!("{text}"));
            assert!(n.contains(unit), "{text}: {n}");
            assert_eq!(l.as_deref(), level, "{text}");
        }
        for text in [
            "",
            "?",
            "radio",
            "89661-04K50",
            "0101A10",
            "UUXXXX",
            "17T",
            "1005",
        ] {
            assert_eq!(name(text), None, "{text}");
        }
    }

    /// By the vehicle: what its maker lists for it, the closest model name only.
    #[test]
    fn a_vehicle_has_the_units_its_maker_lists() {
        let of = |d: &str| -> Vec<String> { of_vehicle(d).into_iter().map(|u| u.name).collect() };
        let t = of("2017 Toyota Tacoma 3.5L V6");
        assert!(
            t.len() == 1 && t[0].contains("2019), made by Panasonic"),
            "{t:?}"
        );
        assert_eq!(of("2018 Toyota Camry").len(), 2);
        let hatch = of("2019 Toyota Corolla Hatchback");
        assert!(
            hatch.len() == 1 && hatch[0].contains("Pioneer"),
            "{hatch:?}"
        );
        assert_eq!(of("2025 Hyundai Tucson").len(), 2);
        for none in [
            "2024 Toyota Tacoma",
            "2009 Subaru Forester",
            "Toyota Tacoma",
            "",
        ] {
            assert!(of(none).is_empty(), "{none}");
        }
    }

    /// On the simulated BMW the head unit's own identity read names it, with nothing more sent; its other modules are
    /// not taken for one, nor is a VIN.
    #[test]
    fn the_simulated_unit_names_itself() {
        let mut l = crate::elm::Elm::connect(Box::new(crate::sim::SimCar::bmw())).unwrap();
        let mut named = vec![];
        for a in crate::sim::BMW_MODULES {
            let id = crate::uds::at(&mut l, Some(*a), |l| {
                crate::uds::module_identity(l, 0x6F1, 0x600 | u32::from(*a))
            })
            .unwrap();
            if let Some(n) = of_identity(&id) {
                named.push((*a, n));
            }
        }
        assert_eq!(named.len(), 1);
        assert!(
            named[0].0 == 0x63 && named[0].1.contains("NBT Evo"),
            "{named:?}"
        );
        assert_eq!(of_identity(&[("VIN", "17TDT0NAEA0000000".into())]), None);
    }
}
