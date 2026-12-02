//! Which VIN the vehicle's modules keep, and a module that keeps another (ICA-178): possibly from another vehicle, a
//! swapped or used module.
//!
//! The VIN a scan tool reads (service 09 PID 02) is itself one module's stored VIN, the engine computer's on most
//! vehicles, so it is no reference: a used engine computer not yet given this vehicle's VIN answers 09 02 with its
//! donor's, and every other module would look like the odd one out against it. So every source counts alike: each
//! module's 09 02 answer and each module's stored VIN (22 F190, from the identity read every scan makes: nothing more is
//! asked), one vote a module for each VIN it gives. The VIN more than half of the modules keep is the vehicle's, and a
//! module that keeps another is flagged against that, with its source said. With no majority (two modules that
//! disagree, or several VINs none of which most modules keep), the disagreement is said and nobody is accused.
//!
//! Neither VIN is shown in full where they differ: a module's VIN that is not the vehicle's is someone else's (its
//! donor's), and a scan's output or a report is the kind of thing that gets pasted into a forum or handed to a shop. It is
//! masked as everywhere in Icarus (`vin::masked`: positions 12-17, the serial, hidden). A VIN that cannot name a vehicle
//! (blank, all zeros or F's, masked, not 17 letters and digits once spaces are dropped: `garage::storable`) is no vote.

use std::collections::{BTreeMap, BTreeSet};

/// A module as the check knows it: its answer ID and, behind a gateway, its address byte.
pub type Who = (u32, Option<u8>);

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
    /// The VIN more than half of the modules that give one keep.
    pub vin: Option<String>,
    /// The VIN shown in full where a module keeps it: the majority's, else the first 09 02 answer's (the one Icarus
    /// names the vehicle by).
    pub shown: Option<String>,
    /// About the vehicle as a whole: 09 02 answers that disagree, modules that disagree with no majority.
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

/// The check over each module's 09 02 answer (`obd`: its answer ID and the VIN as read) and each module's stored VIN
/// (`stored`: who, and the F190 value as the identity read shows it).
pub fn check(obd: &[(Who, String)], stored: &[(Who, String)]) -> Check {
    let mut gives: BTreeMap<Who, BTreeSet<String>> = BTreeMap::new();
    for (who, v) in obd.iter().chain(stored) {
        if let Some(v) = normal(v) {
            gives.entry(*who).or_default().insert(v);
        }
    }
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
    let voters = gives.len();
    let mut votes: BTreeMap<&String, usize> = BTreeMap::new();
    for vins in gives.values() {
        for v in vins {
            *votes.entry(v).or_default() += 1;
        }
    }
    let Some((top, n)) = votes
        .iter()
        .max_by_key(|(_, n)| **n)
        .map(|(v, n)| ((*v).clone(), *n))
    else {
        return out;
    };
    if n * 2 <= voters {
        out.notes.push(if voters == 2 {
            let both: Vec<String> = gives
                .iter()
                .map(|(w, vins)| {
                    let v: Vec<String> = vins.iter().map(|v| crate::vin::masked(v)).collect();
                    format!("{} {}", label(*w), v.join(" and "))
                })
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
    let obd_of: BTreeMap<Who, &String> = obd_vins.iter().map(|(w, v)| (*w, v)).collect();
    for (who, vins) in &gives {
        if vins.contains(&top) {
            if vins.len() > 1 {
                out.notes.push(format!(
                    "{} gives two VINs: its 09 02 answer and the VIN it keeps differ",
                    label(*who)
                ));
            }
            continue;
        }
        let other: Vec<String> = vins.iter().map(|v| crate::vin::masked(v)).collect();
        let what = match obd_of.get(who) {
            Some(_) => "answers 09 02 (the VIN a scan tool reads) with",
            None => "keeps",
        };
        out.flags.push((
            *who,
            format!(
                "possibly from another vehicle (a swapped or used module): it {what} {}, not the VIN {n} of the \
                 {voters} modules that give one keep",
                other.join(" and ")
            ),
        ));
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
}

/// The check for a scan: `obd` the 09 02 answers as `j1979::vins` gives them, `modules` each module found (where it
/// answers from, its address byte, its identity values as read).
pub fn of_scan<'a>(
    obd: &[(String, String)],
    modules: impl IntoIterator<Item = (u32, Option<u8>, &'a [(&'static str, String)])>,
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
        .into_iter()
        .filter_map(|(rx, ext, identity)| {
            crate::uds::stored_vin(identity).map(|v| ((rx, ext), v.to_string()))
        })
        .collect();
    check(&obd, &stored)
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
        );
        assert!(c
            .flag(w(0x7C8))
            .unwrap()
            .contains("it keeps 5TFICARUSSI******"));
        assert!(c.flag(w(0x7E8)).is_none() && c.notes.is_empty());
    }

    #[test]
    fn two_that_disagree_accuse_nobody_and_blanks_do_not_vote() {
        let c = check(&[(w(0x7E8), OWN.into())], &[(w(0x7C8), DONOR.into())]);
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
        );
        assert!(c.flags.is_empty() && c.notes.is_empty() && c.vin.as_deref() == Some(OWN));
        // a blank F190 is still masked in the identity shown, being no VIN of the vehicle's
        assert_eq!(
            c.identity_shown(&[("VIN", "00000000000000000".into())])[0].1,
            "00000000000******"
        );
        // 09 02 answers that disagree are said; with a third module, the majority holds
        let c = check(
            &[(w(0x7E8), OWN.into()), (w(0x7E9), DONOR.into())],
            &[(w(0x7C8), OWN.into())],
        );
        assert!(
            c.notes[0].contains("answering 09 02 give different VINs"),
            "{:?}",
            c.notes
        );
        assert!(c.flag(w(0x7E9)).is_some() && c.vin.as_deref() == Some(OWN));
    }
}
