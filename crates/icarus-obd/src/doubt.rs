//! Module data held against what the vehicle itself says (ICA-307). A downloaded set often covers several engines and
//! model years, and an answer read with another engine's layout decodes to numbers that look like any other. Where one
//! cannot be true of this vehicle it is still shown, with the reason beside it, and is not offered for anything that
//! needs the number (the maintenance log's odometer).
//!
//! What it is held against is standard: the fuel (from the VIN, else PID 51), the distance since the codes were cleared
//! (PID 31), the engine computer's odometer (PID A6) and the coldest standard temperature (PIDs 05, 0F, 46). A fact the
//! vehicle does not give marks nothing, and a value without a mark is not thereby right.

use crate::link::Link;
use crate::moddata::{Outcome, Reading};
use crate::{garage, j1979, j1979_parts, vinmodel};
use icarus_core::moddata::{units, RequestDef, Shown, ValueDef};

/// How far below the coldest standard temperature a part may read, °C: sensors differ, and a car warms unevenly.
const COLDER: f64 = 20.0;
/// How far an odometer may be from the engine computer's own (a part of it, and km): they count apart.
const APART: (f64, f64) = (0.03, 100.0);

/// What the vehicle says of itself by standard requests; None where it does not say.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    /// It burns diesel (true) or gasoline (false).
    pub diesel: Option<bool>,
    pub since_clear_km: Option<f64>,
    pub odometer_km: Option<f64>,
    pub coldest_c: Option<f64>,
}

/// Why a value cannot be right on this vehicle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Doubt {
    /// It is a part of the other fuel's engine, or comes from an answer laid out for one. `diesel`: that engine's fuel.
    OtherFuel { diesel: bool },
    /// An odometer below the distance driven since the codes were cleared (km).
    BelowSinceClear(f64),
    /// An odometer unlike the engine computer's own (km).
    UnlikeStandard(f64),
    /// Colder than the coldest standard temperature (°C) can explain.
    Colder(f64),
}

impl Doubt {
    pub fn why(&self, us: bool) -> String {
        let km = |x: f64| {
            let (v, u) = units::shown("km", x, us);
            format!("{} {u}", j1979::thousands(v.round() as u64))
        };
        match *self {
            Doubt::OtherFuel { diesel } => {
                let (theirs, ours) = if diesel {
                    ("diesel", "gasoline")
                } else {
                    ("gasoline", "diesel")
                };
                format!("laid out for a {theirs} engine, and this one burns {ours}")
            }
            Doubt::BelowSinceClear(x) => {
                format!("less than the {} since the codes were cleared", km(x))
            }
            Doubt::UnlikeStandard(x) => format!("the engine computer's odometer says {}", km(x)),
            Doubt::Colder(x) => {
                let (v, u) = units::shown("°C", x, us);
                format!("the coldest standard temperature is {v:.0} {u}")
            }
        }
    }
}

impl Facts {
    /// Asks the vehicle (at most seven short standard requests, each only when it offers it); `vin` as read before.
    pub fn read(link: &mut dyn Link, vin: Option<&str>) -> Facts {
        let offered: Vec<u8> = j1979::supported(link)
            .map(|all| all.into_iter().flat_map(|(_, _, p)| p).collect())
            .unwrap_or_default();
        let mut number = |pid: u8| -> Vec<f64> {
            if !offered.contains(&pid) {
                return vec![];
            }
            j1979::read(link, pid)
                .map(|r| r.into_iter().map(|x| x.value).collect())
                .unwrap_or_default()
        };
        let most = |v: Vec<f64>| v.into_iter().reduce(f64::max).filter(|x| *x > 0.0);
        let since_clear_km = most(number(0x31));
        let odometer_km = most(number(0xA6));
        let coldest_c = [0x05, 0x0F, 0x46]
            .into_iter()
            .flat_map(&mut number)
            // the lowest these can say: a sensor not connected
            .filter(|t| *t > -40.0)
            .reduce(f64::min);
        let fuel = vin
            .zip(garage::model_year(vin))
            .and_then(|(v, y)| vinmodel::spec(v, y).fuel)
            .and_then(diesel)
            .or_else(|| {
                let on = offered.contains(&0x51);
                on.then(|| j1979_parts::read(link, &[0x51]).1)
                    .flatten()
                    .and_then(diesel)
            });
        Facts {
            diesel: fuel,
            since_clear_km,
            odometer_km,
            coldest_c,
        }
    }

    /// Marks the values of request `r` that cannot be right on this vehicle.
    pub fn mark(&self, r: &RequestDef, o: &mut Outcome) {
        let Outcome::Values(vs) = o else { return };
        let others = self.other_fuel(r);
        for v in vs {
            let def = r.values.iter().find(|d| d.id == v.id);
            v.doubt = match (self.diesel, def) {
                (Some(d), Some(def)) if others.contains(&def.id.as_str()) => {
                    Some(Doubt::OtherFuel { diesel: !d })
                }
                _ => self.against(v),
            };
        }
    }

    /// The values of `r` that belong to the other fuel's engine. One of them says so of itself alone, since a set may list
    /// several engines' readings of the same bytes. Two or more make the whole answer that engine's layout: the values
    /// beside them, on other bytes, are then read from it too.
    fn other_fuel<'r>(&self, r: &'r RequestDef) -> Vec<&'r str> {
        let Some(ours) = self.diesel else {
            return vec![];
        };
        let theirs: Vec<&ValueDef> = r
            .values
            .iter()
            .filter(|v| named_for(&v.name) == Some(!ours))
            .collect();
        // knock is a gasoline engine's: an answer with it is not laid out for a diesel alone
        let mixed = r.values.iter().any(|v| {
            named_for(&v.name) == Some(ours)
                || (!ours && words(&v.name).iter().any(|w| w == "knock"))
        });
        let whole = theirs.len() >= 2 && !mixed;
        r.values
            .iter()
            .filter(|v| {
                theirs.iter().any(|t| t.id == v.id)
                    || (whole && !theirs.iter().any(|t| overlap(t, v)))
            })
            .map(|v| v.id.as_str())
            .collect()
    }

    /// One number against the standard ones.
    fn against(&self, v: &Reading) -> Option<Doubt> {
        let Shown::Number(x) = v.shown else {
            return None;
        };
        let words = words(&v.name);
        let any = |list: &[&str]| words.iter().any(|w| list.contains(&w.as_str()));
        match v.unit.as_str() {
            "km" | "mi" if any(&["odometer"]) && !any(NOT_THE_ODOMETER) => {
                let km = if v.unit == "mi" { x * 1.609344 } else { x };
                if let Some(o) = self.odometer_km {
                    if (km - o).abs() > (o * APART.0).max(APART.1) {
                        return Some(Doubt::UnlikeStandard(o));
                    }
                }
                self.since_clear_km
                    .filter(|s| km < s * (1.0 - APART.0))
                    .map(Doubt::BelowSinceClear)
            }
            "°C" | "°F" if !any(NOT_A_PART) => {
                let c = if v.unit == "°F" { (x - 32.0) / 1.8 } else { x };
                self.coldest_c.filter(|t| c < t - COLDER).map(Doubt::Colder)
            }
            _ => None,
        }
    }
}

/// An odometer reading kept from some moment, or a distance, not the odometer now.
const NOT_THE_ODOMETER: &[&str] = &[
    "at",
    "last",
    "since",
    "trip",
    "when",
    "offset",
    "next",
    "until",
    "previous",
    "remaining",
];
/// Temperatures that are cooled on purpose, or are no temperature of a part.
const NOT_A_PART: &[&str] = &[
    "evaporator",
    "evaporation",
    "refrigerant",
    "conditioning",
    "conditioner",
    "ac",
    "climate",
    "cabin",
    "chiller",
    "duct",
    "vent",
    "outlet",
    "target",
    "setpoint",
    "set",
    "desired",
    "minimum",
    "min",
    "difference",
    "delta",
    "offset",
    "correction",
    "change",
    "gradient",
    "limit",
    "threshold",
    "dew",
];

fn words(name: &str) -> Vec<String> {
    name.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(String::from)
        .collect()
}

/// "diesel" and "hybrid, diesel" are true, "gasoline" and its hybrid false, the rest not told apart here.
fn diesel(fuel: &str) -> Option<bool> {
    match fuel {
        "diesel" | "hybrid, diesel" => Some(true),
        "gasoline" | "hybrid, gasoline" => Some(false),
        _ => None,
    }
}

/// Whose engine a value's name speaks of: a diesel's (true), a gasoline engine's (false), or either's.
fn named_for(name: &str) -> Option<bool> {
    let w = words(name);
    let has = |x: &str| w.iter().any(|w| w == x);
    let pair = |a: &str, b: &str| w.windows(2).any(|p| p[0] == a && p[1] == b);
    let burns_diesel = has("diesel")
        || has("dpf")
        || has("adblue")
        || has("urea")
        || has("glowplug")
        || pair("glow", "plug")
        || pair("glow", "plugs")
        || pair("pilot", "injection")
        || pair("post", "injection");
    let burns_gasoline = has("gasoline") || has("petrol") || has("gpf") || has("spark");
    match (burns_diesel, burns_gasoline) {
        (true, false) => Some(true),
        (false, true) => Some(false),
        _ => None,
    }
}

/// Whether two values share bits of the answer.
fn overlap(a: &ValueDef, b: &ValueDef) -> bool {
    let span = |v: &ValueDef| {
        let from = v.byte * 8 + usize::from(v.bit);
        (from, from + usize::from(v.bits))
    };
    let ((a0, a1), (b0, b1)) = (span(a), span(b));
    a0 < b1 && b0 < a1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::Elm;
    use crate::moddata::decode_all;
    use crate::sim::SimCar;

    /// A made-up answer: (name, first byte, bits, unit).
    fn request(values: &[(&str, usize, u16, &str)]) -> RequestDef {
        let mut r = RequestDef {
            service: 0x21,
            ident: 3,
            every: None,
            min_len: None,
            timeout_ms: None,
            years: vec![],
            unverified: vec![],
            needs_session: None,
            sample: None,
            samples: vec![],
            values: vec![],
        };
        for (i, (name, byte, bits, unit)) in values.iter().enumerate() {
            let mut v = ValueDef::new(&format!("V{i}"), name, *byte, *bits);
            v.unit = unit.to_string();
            v.signed = unit.starts_with('°');
            r.values.push(v);
        }
        r
    }

    fn doubts(f: &Facts, r: &RequestDef, data: &[u8]) -> Vec<Option<Doubt>> {
        let mut o = decode_all(r, data, None);
        f.mark(r, &mut o);
        match o {
            Outcome::Values(v) => v.into_iter().map(|v| v.doubt).collect(),
            o => panic!("{o:?}"),
        }
    }

    fn gasoline() -> Facts {
        Facts {
            diesel: Some(false),
            ..Default::default()
        }
    }

    #[test]
    fn a_diesels_layout_marks_every_value_of_the_answer_on_a_gasoline_engine() {
        let r = request(&[
            ("Exhaust gas temperature", 0, 8, "°C"),
            ("Odometer at last DPF regeneration", 1, 16, "km"),
            ("Distance since last DPF regeneration", 3, 16, "km"),
            ("Odometer", 5, 16, "km"),
        ]);
        let other = Some(Doubt::OtherFuel { diesel: true });
        assert_eq!(doubts(&gasoline(), &r, &[0; 7]), [other; 4]);
        for diesel in [Some(true), None] {
            let f = Facts {
                diesel,
                ..Default::default()
            };
            assert_eq!(doubts(&f, &r, &[0; 7]), [None; 4], "{diesel:?}");
        }
    }

    #[test]
    fn another_reading_of_the_same_bytes_is_left_alone() {
        // a make-wide set: the same bytes as each engine has them
        let r = request(&[
            ("Diesel particulate filter soot mass", 0, 16, "g"),
            ("DPF soot mass, measured", 0, 16, "g"),
            ("Misfires, cylinder 1", 0, 16, ""),
        ]);
        let other = Some(Doubt::OtherFuel { diesel: true });
        assert_eq!(doubts(&gasoline(), &r, &[0; 2]), [other, other, None]);
        // one diesel word among a status byte's bits says nothing of the others
        let r = request(&[
            ("Glow plug, commanded status", 0, 1, ""),
            ("Low oil pressure switch", 1, 1, ""),
        ]);
        assert_eq!(doubts(&gasoline(), &r, &[0; 2]), [other, None]);
        // and an answer with both engines' values is neither's layout
        let r = request(&[
            ("DPF soot mass", 0, 8, "g"),
            ("DPF regenerations", 1, 8, ""),
            ("Gasoline particulate filter soot mass", 2, 8, "g"),
            ("Engine oil level", 3, 8, "mm"),
        ]);
        assert_eq!(doubts(&gasoline(), &r, &[0; 4]), [other, other, None, None]);
        let k = request(&[
            ("Pilot injection volume", 0, 8, "mg"),
            ("Post injection volume", 1, 8, "mg"),
            ("Knock retard cylinder 1", 2, 8, "°"),
        ]);
        assert_eq!(doubts(&gasoline(), &k, &[0; 3]), [other, other, None]);
        let diesel = Facts {
            diesel: Some(true),
            ..Default::default()
        };
        let theirs = Some(Doubt::OtherFuel { diesel: false });
        assert_eq!(doubts(&diesel, &r, &[0; 4]), [None, None, theirs, None]);
    }

    #[test]
    fn an_odometer_is_held_against_the_standard_distances() {
        let r = request(&[
            ("Odometer", 0, 16, "km"),
            ("Odometer at the last service", 2, 16, "km"),
        ]);
        let at = |km: u16| [km.to_be_bytes(), [0, 1]].concat();
        let f = Facts {
            since_clear_km: Some(10_000.0),
            ..Default::default()
        };
        let low = Some(Doubt::BelowSinceClear(10_000.0));
        assert_eq!(doubts(&f, &r, &at(130)), [low, None]);
        assert_eq!(doubts(&f, &r, &at(9_900)), [None, None]);
        assert_eq!(doubts(&f, &r, &at(60_000)), [None, None]);
        let f = Facts {
            odometer_km: Some(50_000.0),
            ..f
        };
        let unlike = Some(Doubt::UnlikeStandard(50_000.0));
        assert_eq!(doubts(&f, &r, &at(31_000)), [unlike, None]);
        assert_eq!(doubts(&f, &r, &at(50_400)), [None, None]);
        assert_eq!(
            Doubt::BelowSinceClear(10_000.0).why(true),
            "less than the 6,214 mi since the codes were cleared"
        );
    }

    #[test]
    fn a_part_far_colder_than_the_car_is_marked() {
        let r = request(&[
            ("Clutch temperature", 0, 8, "°C"),
            ("Evaporator temperature", 1, 8, "°C"),
        ]);
        let f = Facts {
            coldest_c: Some(5.0),
            ..Default::default()
        };
        let cold = Some(Doubt::Colder(5.0));
        assert_eq!(
            doubts(&f, &r, &[(-30i8) as u8, (-30i8) as u8]),
            [cold, None]
        );
        assert_eq!(doubts(&f, &r, &[(-10i8) as u8, 0]), [None, None]);
        // a winter morning
        let f = Facts {
            coldest_c: Some(-28.0),
            ..Default::default()
        };
        assert_eq!(doubts(&f, &r, &[(-30i8) as u8, 0]), [None, None]);
        assert_eq!(
            Doubt::Colder(5.0).why(true),
            "the coldest standard temperature is 41 °F"
        );
    }

    #[test]
    fn the_facts_come_from_standard_requests() {
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        let f = Facts::read(&mut elm, None);
        assert!(
            f.coldest_c.is_some_and(|t| (-40.0..60.0).contains(&t)),
            "{f:?}"
        );
        // nothing it offers says more than it knows
        assert_eq!(f.odometer_km, None);
    }
}
