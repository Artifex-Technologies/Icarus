//! Which VIN the vehicle's modules keep, and a module that keeps another (ICA-178): possibly from another vehicle, a
//! swapped or used module.
//!
//! The VIN a scan tool reads (service 09 PID 02) is itself one module's stored VIN, the engine computer's on most
//! vehicles, so it is no reference: a used engine computer not yet given this vehicle's VIN answers 09 02 with its
//! donor's, and every other module would look like the odd one out against it. So every source counts alike: each
//! module's 09 02 answer and each module's stored VIN (22 F190, from the identity read every scan makes: nothing more is
//! asked), one vote a physical module. One computer often answers at two addresses (Toyota's engine computer at 7E0 for
//! OBD-II and 700 for its own diagnostics): those are one vote, by the vehicle profile's `same_as` or by the same part
//! and software numbers in their identity reads. A module giving two different VINs gets no vote, and it is said. The VIN
//! more than half of the voting modules keep, and no other as many, is the vehicle's, and a module that keeps another is
//! flagged against that, with its source said. With no majority (two modules that disagree, a tie, several VINs none of
//! which most modules keep), the disagreement is said and nobody is accused.
//!
//! Neither VIN is shown in full where they differ: a module's VIN that is not the vehicle's is someone else's (its
//! donor's), and a scan's output or a report is the kind of thing that gets pasted into a forum or handed to a shop. It is
//! masked as everywhere in Icarus (`vin::masked`: positions 12-17, the serial, hidden). A VIN that cannot name a vehicle
//! (blank, all zeros or F's, masked, not 17 letters and digits once spaces are dropped: `garage::storable`) is no vote.

use std::collections::{BTreeMap, BTreeSet};

/// A module as the check knows it: its answer ID and, behind a gateway, its address byte.
pub type Who = (u32, Option<u8>);

/// A module found by a scan, as the check takes it: its answer ID, its address byte, its identity values as read.
pub type Found<'a> = (u32, Option<u8>, &'a [(&'static str, String)]);

/// A VIN as read, as `j1979::vin` reads 09 02's text: spaces dropped and the last 17 characters of a longer one (a
/// module may pad it in front); None when that cannot name a vehicle.
pub fn normal(s: &str) -> Option<String> {
    let v: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    let v = match v.char_indices().rev().nth(16) {
        Some((at, _)) => v[at..].to_uppercase(),
        None => v.to_uppercase(),
    };
    crate::garage::storable(&v).then_some(v)
}

/// What the modules' VINs came to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Check {
    /// The VIN more than half of the voting modules keep, no other as many.
    pub vin: Option<String>,
    /// The VIN shown in full where a module keeps it: the majority's, else the first 09 02 answer's (the one Icarus
    /// names the vehicle by).
    pub shown: Option<String>,
    /// About the vehicle as a whole: 09 02 answers that disagree, a module giving two VINs, modules that disagree with no
    /// majority, a 09 02 answer that is not the majority's.
    pub notes: Vec<String>,
    /// Each module flagged, and why.
    pub flags: Vec<(Who, String)>,
}

/// "7E8", "758.40", "18DAF110".
fn label((id, ext): Who) -> String {
    let id = if id > 0x7FF {
        format!("{id:08X}")
    } else {
        format!("{id:03X}")
    };
    match ext {
        Some(e) => format!("{id}.{e:02X}"),
        None => id,
    }
}

/// The check over each module's 09 02 answer (`obd`: its answer ID and the VIN as read), each module's stored VIN
/// (`stored`: who, and the F190 value as the identity read shows it), and the answer IDs that are one physical module
/// (`same`: pairs).
pub fn check(obd: &[(Who, String)], stored: &[(Who, String)], same: &[(Who, Who)]) -> Check {
    let obd_vins: Vec<(Who, String)> = obd
        .iter()
        .filter_map(|(w, v)| normal(v).map(|v| (*w, v)))
        .collect();
    let mut out = Check {
        shown: obd_vins.first().map(|o| o.1.clone()),
        ..Check::default()
    };
    let distinct: BTreeSet<&String> = obd_vins.iter().map(|o| &o.1).collect();
    if distinct.len() > 1 {
        out.notes.push(format!(
            "the modules answering 09 02 give different VINs: {}",
            obd_vins
                .iter()
                .map(|(w, v)| format!("{} {}", label(*w), crate::vin::masked(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    // one physical module: the answer IDs `same` joins, each led by its lowest
    let mut lead: BTreeMap<Who, Who> = BTreeMap::new();
    fn root(lead: &BTreeMap<Who, Who>, mut w: Who) -> Who {
        while let Some(n) = lead.get(&w).filter(|n| **n != w) {
            w = *n;
        }
        w
    }
    for (a, b) in same {
        let (ra, rb) = (root(&lead, *a), root(&lead, *b));
        lead.insert(ra.max(rb), ra.min(rb));
    }
    let mut groups: BTreeMap<Who, (BTreeSet<Who>, BTreeSet<String>)> = BTreeMap::new();
    for (who, v) in obd.iter().chain(stored) {
        if let Some(v) = normal(v) {
            let g = groups.entry(root(&lead, *who)).or_default();
            g.0.insert(*who);
            g.1.insert(v);
        }
    }
    let name = |members: &BTreeSet<Who>| {
        members
            .iter()
            .map(|w| label(*w))
            .collect::<Vec<_>>()
            .join(" and ")
    };
    // a module giving two VINs (its 09 02 answer and its stored one, or two addresses of it) gets no vote
    for (members, vins) in groups.values().filter(|g| g.1.len() > 1) {
        out.notes.push(format!(
            "{} gives two VINs ({}): it is left out of the count",
            name(members),
            vins.iter()
                .map(|v| crate::vin::masked(v))
                .collect::<Vec<_>>()
                .join(" and ")
        ));
    }
    let voting: Vec<(&BTreeSet<Who>, &String)> = groups
        .values()
        .filter(|g| g.1.len() == 1)
        .filter_map(|(m, v)| v.first().map(|v| (m, v)))
        .collect();
    let voters = voting.len();
    let mut votes: BTreeMap<&String, usize> = BTreeMap::new();
    for (_, v) in &voting {
        *votes.entry(v).or_default() += 1;
    }
    let n = votes.values().copied().max().unwrap_or(0);
    let tops: Vec<&String> = votes
        .iter()
        .filter(|(_, c)| **c == n)
        .map(|(v, _)| *v)
        .collect();
    if voters == 0 {
        return out;
    }
    if tops.len() != 1 || n * 2 <= voters {
        out.notes.push(if voters == 2 {
            let both: Vec<String> = voting
                .iter()
                .map(|(m, v)| format!("{} {}", name(m), crate::vin::masked(v)))
                .collect();
            format!(
                "two modules give different VINs ({}): which one is the vehicle's cannot be told from two",
                both.join(", ")
            )
        } else {
            format!(
                "the modules give {} different VINs and none is kept by most of the {voters} that give one: which is \
                 the vehicle's cannot be told",
                votes.len()
            )
        });
        return out;
    }
    let top = tops[0].clone();
    for (members, v) in voting.iter().filter(|(_, v)| **v != top) {
        for who in members.iter() {
            let what = if obd_vins.iter().any(|(w, o)| w == who && o == *v) {
                "answers 09 02 (the VIN a scan tool reads) with"
            } else {
                "keeps"
            };
            out.flags.push((
                *who,
                format!(
                    "possibly from another vehicle (a swapped or used module): it {what} {}, not the VIN {n} of the \
                     {voters} modules that give one keep",
                    crate::vin::masked(v)
                ),
            ));
        }
    }
    if obd_vins.first().is_some_and(|(_, v)| *v != top) {
        out.notes.push(
            "the VIN this vehicle answers 09 02 with is not the one most of its modules keep: Icarus names the vehicle \
             (its folder, its history) by the 09 02 answer"
                .into(),
        );
    }
    out.shown = Some(top.clone());
    out.vin = Some(top);
    out
}

impl Check {
    /// Why module `who` is flagged, if it is.
    pub fn flag(&self, who: Who) -> Option<&str> {
        self.flags
            .iter()
            .find(|(w, _)| *w == who)
            .map(|(_, f)| f.as_str())
    }

    /// A module's identity values as shown beside this check: its stored VIN (F190) in full only when it is the VIN
    /// shown for the vehicle (`shown`), masked otherwise (`vin::masked`), whatever form it has.
    pub fn identity_shown(
        &self,
        identity: &[(&'static str, String)],
    ) -> Vec<(&'static str, String)> {
        identity
            .iter()
            .map(|(n, v)| {
                if crate::uds::is_vin_name(n) && normal(v).as_ref() != self.shown.as_ref() {
                    (*n, crate::vin::masked(v))
                } else {
                    (*n, v.clone())
                }
            })
            .collect()
    }

    /// The VIN line for the vehicle as a whole beside its 09 02 answer `vin` (the report's Vehicle table, the window's
    /// Vehicle page): the majority's VIN where it is another than the 09 02 answer, which is then shown masked.
    pub fn vehicle_vin(&self, vin: Option<&str>) -> Option<String> {
        match (&self.vin, vin) {
            (Some(most), Some(obd)) if normal(obd).as_ref() != Some(most) => Some(format!(
                "{most} (the VIN most modules keep; the 09 02 answer is {}: see VINs below)",
                crate::vin::masked(obd)
            )),
            _ => vin.map(str::to_string),
        }
    }
}

/// Every module's identity values masked where they hold a VIN (F190): what a scan prints as each module is found,
/// before what all of them keep is known.
pub fn identity_masked(identity: &[(&'static str, String)]) -> Vec<(&'static str, String)> {
    identity
        .iter()
        .map(|(n, v)| {
            if crate::uds::is_vin_name(n) {
                (*n, crate::vin::masked(v))
            } else {
                (*n, v.clone())
            }
        })
        .collect()
}

/// Answer IDs that are one physical module (`check`'s `same`): those the vehicle profile marks with `same_as`, and two
/// whose identity reads give the same part and software numbers (`modules`: answer ID, address byte, identity values).
pub fn one_module<'a>(
    profile: Option<&crate::vehicles::Profile>,
    modules: impl IntoIterator<Item = Found<'a>>,
) -> Vec<(Who, Who)> {
    let mut same: Vec<(Who, Who)> = profile
        .map(crate::vehicles::aliases)
        .unwrap_or_default()
        .into_iter()
        .map(|(a, b)| ((a, None), (b, None)))
        .collect();
    let value = |identity: &[(&str, String)], did: u16| {
        let name = crate::uds::IDENTITY.iter().find(|(d, _)| *d == did)?.1;
        identity
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    let prints: Vec<(Who, (String, String))> = modules
        .into_iter()
        .filter_map(|(rx, ext, id)| Some(((rx, ext), (value(id, 0xF187)?, value(id, 0xF188)?))))
        .collect();
    for (i, (a, pa)) in prints.iter().enumerate() {
        for (b, pb) in &prints[i + 1..] {
            if pa == pb {
                same.push((*a, *b));
            }
        }
    }
    same
}

/// The check for a scan: `obd` the 09 02 answers as `j1979::vins` gives them, `modules` each module found (where it
/// answers from, its address byte, its identity values as read), `profile` the vehicle's (its `same_as` marks).
pub fn of_scan(
    obd: &[(String, String)],
    modules: &[Found],
    profile: Option<&crate::vehicles::Profile>,
) -> Check {
    let obd: Vec<(Who, String)> = obd
        .iter()
        .filter_map(|(from, v)| {
            u32::from_str_radix(from, 16)
                .ok()
                .map(|id| ((id, None), v.clone()))
        })
        .collect();
    let stored: Vec<(Who, String)> = modules
        .iter()
        .filter_map(|(rx, ext, identity)| {
            crate::uds::stored_vin(identity).map(|v| ((*rx, *ext), v.to_string()))
        })
        .collect();
    let same = one_module(profile, modules.iter().copied());
    check(&obd, &stored, &same)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: &str = "5TFICARUSSIM00001";
    const DONOR: &str = "5TFICARUSSIM04321";

    fn w(id: u32) -> Who {
        (id, None)
    }

    #[test]
    fn the_odd_module_out_is_flagged_by_majority() {
        // a used engine computer not yet given this vehicle's VIN: its 09 02 answer and its F190 are the donor's
        let c = check(
            &[(w(0x7E8), DONOR.into())],
            &[
                (w(0x7E8), DONOR.into()),
                (w(0x709), OWN.into()),
                (w(0x7C8), OWN.into()),
                (w(0x788), OWN.into()),
            ],
            &[],
        );
        assert_eq!(c.vin.as_deref(), Some(OWN));
        assert_eq!(c.flags.len(), 1);
        let flag = c.flag(w(0x7E8)).unwrap();
        assert!(
            flag.contains("answers 09 02") && flag.contains("5TFICARUSSI******"),
            "{flag}"
        );
        assert!(
            flag.contains("3 of the 4") && !flag.contains(DONOR),
            "{flag}"
        );
        assert!(
            c.notes.iter().any(|n| n.contains("names the vehicle")),
            "{:?}",
            c.notes
        );
        assert!(c
            .vehicle_vin(Some(DONOR))
            .unwrap()
            .starts_with(&format!("{OWN} (the VIN most")));
        assert_eq!(c.vehicle_vin(Some(OWN)).as_deref(), Some(OWN));
        // the identity shown: the donor's VIN masked, the vehicle's in full
        let id = [("VIN", DONOR.to_string())];
        assert_eq!(c.identity_shown(&id)[0].1, "5TFICARUSSI******");
        assert_eq!(c.identity_shown(&[("VIN", OWN.into())])[0].1, OWN);
        // a used cluster: the cluster alone is flagged, as keeping it
        let c = check(
            &[(w(0x7E8), OWN.into())],
            &[
                (w(0x7E8), OWN.into()),
                (w(0x709), OWN.into()),
                (w(0x7C8), DONOR.into()),
            ],
            &[],
        );
        assert!(c
            .flag(w(0x7C8))
            .unwrap()
            .contains("it keeps 5TFICARUSSI******"));
        assert!(c.flag(w(0x7E8)).is_none() && c.notes.is_empty());
    }

    /// ICA-178 second review: one engine computer answering at 7E8 (09 02 and F190) and at 708 (its own diagnostics) is
    /// one vote, so a donor engine computer beside a single other module accuses nobody; with more modules keeping the
    /// vehicle's VIN, the engine computer is flagged at both addresses and the others are not.
    #[test]
    fn one_computer_at_two_addresses_is_one_vote() {
        let same = [(w(0x708), w(0x7E8))];
        let c = check(
            &[(w(0x7E8), DONOR.into())],
            &[
                (w(0x7E8), DONOR.into()),
                (w(0x708), DONOR.into()),
                (w(0x7C8), OWN.into()),
            ],
            &same,
        );
        assert!(c.flags.is_empty() && c.vin.is_none(), "{c:?}");
        assert!(
            c.notes
                .iter()
                .any(|n| n.contains("cannot be told from two")),
            "{:?}",
            c.notes
        );
        let c = check(
            &[(w(0x7E8), DONOR.into())],
            &[
                (w(0x7E8), DONOR.into()),
                (w(0x708), DONOR.into()),
                (w(0x709), OWN.into()),
                (w(0x7C8), OWN.into()),
                (w(0x788), OWN.into()),
            ],
            &same,
        );
        assert_eq!(c.vin.as_deref(), Some(OWN));
        assert!(c.flag(w(0x7E8)).unwrap().contains("answers 09 02"));
        assert!(c.flag(w(0x708)).unwrap().contains("it keeps"));
        assert!(c.flag(w(0x708)).unwrap().contains("3 of the 4"));
        assert!(c.flag(w(0x7C8)).is_none() && c.flag(w(0x709)).is_none());
        // the same part and software numbers make two answer IDs one module
        let id = |part: &str| -> Vec<(&'static str, String)> {
            vec![
                ("part number", part.into()),
                ("software number", "SW-1".into()),
            ]
        };
        let (a, b, c) = (id("P-1"), id("P-1"), id("P-2"));
        let one = one_module(
            None,
            [
                (0x7E8, None, &a[..]),
                (0x708, None, &b[..]),
                (0x7C8, None, &c[..]),
            ],
        );
        assert_eq!(one, [(w(0x7E8), w(0x708))]);
    }

    /// ICA-178 second review: a module giving two VINs (09 02 the vehicle's, F190 another) gets no vote and is said, and
    /// with the two others disagreeing nobody is accused; a tie at the top is no majority either.
    #[test]
    fn a_module_giving_two_vins_has_no_vote_and_a_tie_no_majority() {
        let c = check(
            &[(w(0x7E8), OWN.into())],
            &[
                (w(0x7E8), DONOR.into()),
                (w(0x7C8), OWN.into()),
                (w(0x788), DONOR.into()),
            ],
            &[],
        );
        assert!(c.vin.is_none() && c.flags.is_empty(), "{c:?}");
        assert!(
            c.notes.iter().any(|n| n.starts_with("7E8 gives two VINs")),
            "{:?}",
            c.notes
        );
        assert!(
            c.notes
                .iter()
                .any(|n| n.contains("cannot be told from two")),
            "{:?}",
            c.notes
        );
        let c = check(
            &[],
            &[
                (w(0x7E8), OWN.into()),
                (w(0x709), OWN.into()),
                (w(0x7C8), DONOR.into()),
                (w(0x788), DONOR.into()),
            ],
            &[],
        );
        assert!(c.vin.is_none() && c.flags.is_empty(), "{c:?}");
    }

    #[test]
    fn two_that_disagree_accuse_nobody_and_blanks_do_not_vote() {
        let c = check(&[(w(0x7E8), OWN.into())], &[(w(0x7C8), DONOR.into())], &[]);
        assert!(c.vin.is_none() && c.flags.is_empty());
        assert!(
            c.notes[0].contains("cannot be told from two"),
            "{:?}",
            c.notes
        );
        assert_eq!(
            c.shown.as_deref(),
            Some(OWN),
            "the 09 02 answer is the one shown"
        );
        // padded in front, with spaces: read as 09 02 is
        assert_eq!(normal(" 00 5TFICARUSSIM00001").as_deref(), Some(OWN));
        for blank in [
            "",
            "00000000000000000",
            "FFFFFFFFFFFFFFFFF",
            "*****************",
            "5TFICARUSSI******",
            "00 00 00",
        ] {
            assert_eq!(normal(blank), None, "{blank:?}");
        }
        let c = check(
            &[(w(0x7E8), OWN.into())],
            &[
                (w(0x7E8), OWN.into()),
                (w(0x7C8), "00000000000000000".into()),
            ],
            &[],
        );
        assert!(c.flags.is_empty() && c.notes.is_empty() && c.vin.as_deref() == Some(OWN));
        // a blank F190 is still masked in the identity shown, being no VIN of the vehicle's
        assert_eq!(
            c.identity_shown(&[("VIN", "00000000000000000".into())])[0].1,
            "00000000000******"
        );
        assert_eq!(
            identity_masked(&[("VIN", OWN.into())])[0].1,
            "5TFICARUSSI******"
        );
        // 09 02 answers that disagree are said; with a third module, the majority holds
        let c = check(
            &[(w(0x7E8), OWN.into()), (w(0x7E9), DONOR.into())],
            &[(w(0x7C8), OWN.into())],
            &[],
        );
        assert!(
            c.notes[0].contains("answering 09 02 give different VINs"),
            "{:?}",
            c.notes
        );
        assert!(c.flag(w(0x7E9)).is_some() && c.vin.as_deref() == Some(OWN));
    }
}
