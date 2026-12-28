//! The model and make a VIN names, worked out offline (ICA-296, ICA-297): `vin_models.txt`, made from NHTSA's public
//! database by `scripts/vin_models.py`, lists by maker's code and model year which characters from position 4 on mean which
//! model. A VIN no rule fits, or that rules of two models fit, has no model here: never a guess.

use std::collections::HashMap;
use std::sync::LazyLock;

const TABLE: &str = include_str!("../vin_models.txt");

/// The lines of one maker's code and make.
struct Section {
    make: &'static str,
    lines: &'static str,
}

/// The sections by maker's code (positions 1-3), so that a VIN is held against its own maker's rules only.
static SECTIONS: LazyLock<HashMap<&'static str, Vec<Section>>> = LazyLock::new(|| {
    let mut all: HashMap<_, Vec<Section>> = HashMap::new();
    for s in TABLE.split("\n=").skip(1) {
        let (head, lines) = s.split_once('\n').unwrap_or((s, ""));
        if let Some((wmi, make)) = head.split_once(' ') {
            all.entry(wmi).or_default().push(Section { make, lines });
        }
    }
    all
});

/// The rules of a section: rule, model years, model.
fn rules(s: &Section) -> impl Iterator<Item = (&'static str, &'static str, &'static str)> {
    s.lines.lines().filter_map(|l| {
        let mut p = l.splitn(3, ' ');
        Some((p.next()?, p.next()?, p.next()?.trim()))
    })
}

/// Whether `rule` (`L[MN]4*J`: a character, `*` for any, or a set with ranges) fits the start of `chars`.
fn chars_fit(rule: &str, chars: &str) -> bool {
    let mut r = rule.bytes();
    let mut c = chars.bytes();
    while let Some(want) = r.next() {
        let Some(is) = c.next() else { return false };
        let ok = match want {
            b'*' => true,
            b'[' => {
                let set: Vec<u8> = r.by_ref().take_while(|b| *b != b']').collect();
                let mut i = 0;
                let mut ok = false;
                while i < set.len() {
                    let range = set.get(i + 1) == Some(&b'-') && i + 2 < set.len();
                    let to = if range { i + 2 } else { i };
                    ok |= (set[i]..=set[to]).contains(&is);
                    i = to + 1;
                }
                ok
            }
            w => w == is,
        };
        if !ok {
            return false;
        }
    }
    true
}

/// Whether a rule fits a VIN of 17 characters: from position 4 on, and what follows a `|` from position 10 on.
fn rule_fits(rule: &str, vin: &str) -> bool {
    let (a, b) = rule.split_once('|').unwrap_or((rule, ""));
    chars_fit(a, &vin[3..8]) && chars_fit(b, &vin[9..])
}

/// Whether `year` is in a list such as `2009-2013,2015`.
fn year_fits(years: &str, year: u16) -> bool {
    years.split(',').any(|r| {
        let (a, b) = r.split_once('-').unwrap_or((r, r));
        matches!((a.parse::<u16>(), b.parse::<u16>()), (Ok(a), Ok(b)) if (a..=b).contains(&year))
    })
}

/// A whole VIN in capitals, or None: 17 letters and digits, never I, O or Q (the simulated vehicles have an I).
fn whole(vin: &str) -> Option<String> {
    let vin = vin.trim().to_uppercase();
    let ok = |b: u8| b.is_ascii_alphanumeric() && !b"IOQ".contains(&b);
    (vin.len() == 17 && vin.bytes().all(ok)).then_some(vin)
}

/// The one thing all of `all` are; None for nothing, or for two different ones.
fn only(mut all: impl Iterator<Item = &'static str>) -> Option<&'static str> {
    let first = all.next()?;
    all.all(|m| m == first).then_some(first)
}

/// The model `vin` names for a vehicle of model year `year`, if the table knows it.
pub fn model(vin: &str, year: u16) -> Option<&'static str> {
    let vin = whole(vin)?;
    only(
        SECTIONS
            .get(&vin[..3])?
            .iter()
            .flat_map(rules)
            .filter(|(r, y, _)| year_fits(y, year) && rule_fits(r, &vin))
            .map(|(_, _, m)| m),
    )
}

/// The make as OBDb names it for `vin`: the only one with its maker's code, else the only one whose rules fit it, else the
/// only one whose rules fit it in the model year position 10 gives.
pub fn make(vin: &str) -> Option<&'static str> {
    let vin = whole(vin)?;
    let of = SECTIONS.get(&vin[..3])?;
    let fits = |year: Option<u16>| {
        let vin = &vin;
        only(
            of.iter()
                .filter(move |s| {
                    rules(s).any(|(r, y, _)| {
                        year.is_none_or(|year| year_fits(y, year)) && rule_fits(r, vin)
                    })
                })
                .map(|s| s.make),
        )
    };
    only(of.iter().map(|s| s.make))
        .or_else(|| fits(None))
        .or_else(|| fits(Some(crate::vin::model_year(Some(&vin), None)?)))
}

/// What OBDb calls a model that NHTSA (or its badge) names another way: a BMW 328i is its "3 Series", a Mazda3 its "3".
/// Only names that mean the same car; None when there is no other.
pub fn other_name(model: &str) -> Option<String> {
    const SAME: &[(&str, &str)] = &[
        ("300C", "300"),
        ("86", "GT86"),
        ("B9 Tribeca", "Tribeca"),
        ("Corolla Matrix", "Matrix"),
        ("ID. Buzz", "ID Buzz"),
        ("ML-Class", "M-Class"),
        ("Nissan Z", "Z"),
        ("XV Crosstrek", "Crosstrek"),
    ];
    let model = model.trim();
    if let Some((_, o)) = SAME.iter().find(|(m, _)| m.eq_ignore_ascii_case(model)) {
        return Some(o.to_string());
    }
    if let Some(m) = model.strip_suffix("-Class") {
        return Some(m.to_string());
    }
    let lower = model.to_lowercase();
    for make in ["mazda", "polestar"] {
        if let Some(n) = lower.strip_prefix(make).map(str::trim) {
            if n.len() == 1 && n.as_bytes()[0].is_ascii_digit() {
                return Some(n.to_string());
            }
        }
    }
    // BMW's badges: the series, two more digits, then letters (328i, 535xi, 740Li)
    let badge = model.split([' ', ',']).next()?;
    let (digits, letters) = badge.split_at(badge.find(|c: char| !c.is_ascii_digit())?);
    let bmw = digits.len() == 3
        && ('1'..='8').contains(&digits.chars().next()?)
        && letters.chars().all(|c| "ACLSdeistx".contains(c));
    bmw.then(|| format!("{} Series", &digits[..1]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vin_names_its_model_by_year() {
        // made-up VINs: only the maker's code, positions 4-8 and the year matter
        for (vin, year, is) in [
            ("JF2SH00000X000000", 2009, Some("Forester")),
            ("jf1sg00000X000000", 2005, Some("Forester")),
            ("JF2SKA0C0N0000000", 2022, Some("Forester")),
            ("5TFAA0AN0HX000000", 2017, Some("Tacoma")),
            ("5NPDH4AE0DH000000", 2013, Some("Elantra")),
            ("KMHLM4AG0NU000000", 2022, Some("Elantra")),
            ("KMHL14JA0NA000000", 2022, Some("Sonata")),
            ("KM8J3CA40HU000000", 2017, Some("Tucson")),
            ("KM8R1DHE0MU000000", 2021, Some("Palisade")),
            ("JF2SH00000X000000", 1999, None),
            ("ZZZZZ00000X000000", 2009, None),
            ("JF2SH", 2009, None),
            ("JF2SH0000\u{e9}X00000", 2009, None),
            ("JF2SH00000X00000O", 2009, None),
            ("", 2009, None),
        ] {
            assert_eq!(model(vin, year), is, "{vin} {year}");
        }
    }

    #[test]
    fn a_vin_names_its_make() {
        for (vin, is) in [
            ("JF2SH00000X000000", Some("Subaru")),
            ("1FTFW1E000K000000", Some("Ford")),
            ("JTHBA00000X000000", Some("Lexus")),
            // Genesis used Hyundai's code: the rules tell them apart
            ("KMHLM4AG0NU000000", Some("Hyundai")),
            ("KMHGN4JE0JU000000", Some("Genesis")),
            ("ZZZ00000000000000", None),
            ("JF2SH", None),
        ] {
            assert_eq!(make(vin), is, "{vin}");
        }
    }

    #[test]
    fn a_model_has_obdbs_name_too() {
        for (m, is) in [
            ("328i", Some("3 Series")),
            ("740Li", Some("7 Series")),
            ("Mazda3", Some("3")),
            ("Polestar 2", Some("2")),
            ("CLS-Class", Some("CLS")),
            ("XV CrossTrek", Some("Crosstrek")),
            ("350Z", None),
            ("Mazdaspeed 3", None),
            ("911", None),
            ("Forester", None),
            ("", None),
        ] {
            assert_eq!(other_name(m).as_deref(), is, "{m}");
        }
    }

    #[test]
    fn rules_read_sets_ranges_and_the_part_after_the_bar() {
        assert!(chars_fit("L[MN]4*J", "LN4XJ"));
        assert!(!chars_fit("L[MN]4*J", "LP4XJ"));
        assert!(chars_fit("[A-DX]", "C0000") && chars_fit("[A-DX]", "X0000"));
        assert!(!chars_fit("[A-DX]", "E0000"));
        assert!(!chars_fit("ABCDEF", "ABCDE"), "longer than the VIN's part");
        assert!(rule_fits("S*|*A", "JF2SH00000A000000"));
        assert!(!rule_fits("S*|*A", "JF2SH00000B000000"));
    }

    #[test]
    fn every_line_can_be_read() {
        let mut n = 0;
        for s in SECTIONS.values().flatten() {
            assert_eq!(
                s.lines.lines().filter(|l| !l.is_empty()).count(),
                rules(s).count()
            );
            for (r, y, m) in rules(s) {
                assert!(!r.is_empty() && !m.is_empty(), "{r} {y} {m}");
                assert_eq!(r.matches('[').count(), r.matches(']').count(), "{r}");
                assert!((1990..2040).any(|year| year_fits(y, year)), "{r} {y} {m}");
                n += 1;
            }
        }
        assert!(n > 15_000, "{n} rules");
        assert!(SECTIONS.len() > 300, "{} makers' codes", SECTIONS.len());
    }
}
