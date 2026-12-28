//! The other values in one standard answer (ICA-300). `j1979::PIDS` gives each PID one value, the one a gauge shows; many
//! answers hold more: a target beside the pressure, the second bank, turbo B. Each is there only when its bit in the
//! answer's first byte says so. Layouts: facts from OBDb's SAEJ1979 set (docs/REFERENCES.md), compared with it by a script.

use crate::link::Link;

/// How a part's bytes are scaled.
#[derive(Clone, Copy, Debug, PartialEq)]
enum As {
    /// One byte less 40.
    Temp,
    /// Two bytes in tenths, less 40.
    HotTemp,
    /// One byte of 255.
    Percent,
    /// One byte less 125.
    Torque,
    /// Two bytes times this.
    Two(f64),
    /// Two bytes, signed, times this.
    Signed(f64),
    /// One byte as it is.
    One,
}

impl As {
    fn read(self, b: &[u8]) -> Option<f64> {
        let one = || b.first().map(|v| f64::from(*v));
        let two = || Some(u16::from_be_bytes([*b.first()?, *b.get(1)?]));
        Some(match self {
            As::Temp => one()? - 40.0,
            As::HotTemp => f64::from(two()?) / 10.0 - 40.0,
            As::Percent => one()? * 100.0 / 255.0,
            As::Torque => one()? - 125.0,
            As::Two(k) => f64::from(two()?) * k,
            As::Signed(k) => f64::from(two()? as i16) * k,
            As::One => one()?,
        })
    }
}

/// PID, the bit that says it is there (None: always), where its bytes start, name, unit, scaling.
type Part = (u8, Option<u8>, usize, &'static str, &'static str, As);

const KPA32: As = As::Two(1.0 / 32.0);
const KPA100: As = As::Two(0.01);

#[rustfmt::skip]
const PARTS: &[Part] = &[
    (0x64, None, 1, "Engine torque at point 2", "%", As::Torque),
    (0x64, None, 2, "Engine torque at point 3", "%", As::Torque),
    (0x64, None, 3, "Engine torque at point 4", "%", As::Torque),
    (0x64, None, 4, "Engine torque at point 5", "%", As::Torque),
    (0x66, Some(1), 3, "Mass air flow, sensor B", "g/s", KPA32),
    (0x67, Some(1), 2, "Coolant temperature, sensor 2", "°C", As::Temp),
    (0x6A, Some(0), 1, "Intake air flow valve A target (diesel)", "%", As::Percent),
    (0x6A, Some(2), 3, "Intake air flow valve B target (diesel)", "%", As::Percent),
    (0x6A, Some(3), 4, "Intake air flow valve B position (diesel)", "%", As::Percent),
    (0x6C, Some(0), 1, "Throttle A target", "%", As::Percent),
    (0x6C, Some(2), 3, "Throttle B target", "%", As::Percent),
    (0x6C, Some(3), 4, "Throttle B position, relative", "%", As::Percent),
    (0x6F, Some(1), 2, "Turbo B inlet pressure", "kPa", As::One),
    (0x70, Some(0), 1, "Boost pressure A target", "kPa", KPA32),
    (0x70, Some(3), 5, "Boost pressure B target", "kPa", KPA32),
    (0x70, Some(4), 7, "Boost pressure B", "kPa", KPA32),
    (0x71, Some(0), 1, "Turbo A vane target", "%", As::Percent),
    (0x71, Some(3), 3, "Turbo B vane target", "%", As::Percent),
    (0x71, Some(4), 4, "Turbo B vane position", "%", As::Percent),
    (0x72, Some(0), 1, "Wastegate A target", "%", As::Percent),
    (0x72, Some(2), 3, "Wastegate B target", "%", As::Percent),
    (0x72, Some(3), 4, "Wastegate B position", "%", As::Percent),
    (0x73, Some(1), 3, "Exhaust pressure, bank 2", "kPa", KPA100),
    (0x74, Some(1), 3, "Turbo B speed", "rpm", As::Two(10.0)),
    (0x75, Some(0), 1, "Turbo A air temperature, going in", "°C", As::Temp),
    (0x75, Some(1), 2, "Turbo A air temperature, coming out", "°C", As::Temp),
    (0x75, Some(3), 5, "Turbo A exhaust temperature, coming out", "°C", As::HotTemp),
    (0x77, Some(1), 2, "Charge air temperature, bank 1 sensor 2", "°C", As::Temp),
    (0x77, Some(2), 3, "Charge air temperature, bank 2 sensor 1", "°C", As::Temp),
    (0x77, Some(3), 4, "Charge air temperature, bank 2 sensor 2", "°C", As::Temp),
    (0x78, Some(1), 3, "Exhaust gas temperature, bank 1 sensor 2", "°C", As::HotTemp),
    (0x78, Some(2), 5, "Exhaust gas temperature, bank 1 sensor 3", "°C", As::HotTemp),
    (0x78, Some(3), 7, "Exhaust gas temperature, bank 1 sensor 4", "°C", As::HotTemp),
    (0x79, Some(1), 3, "Exhaust gas temperature, bank 2 sensor 2", "°C", As::HotTemp),
    (0x79, Some(2), 5, "Exhaust gas temperature, bank 2 sensor 3", "°C", As::HotTemp),
    (0x79, Some(3), 7, "Exhaust gas temperature, bank 2 sensor 4", "°C", As::HotTemp),
    (0x7A, Some(1), 3, "Particulate filter pressure going in, bank 1", "kPa", KPA100),
    (0x7A, Some(2), 5, "Particulate filter pressure coming out, bank 1", "kPa", KPA100),
    (0x7C, Some(1), 3, "Particulate filter temperature coming out, bank 1", "°C", As::HotTemp),
    (0x7C, Some(2), 5, "Particulate filter temperature going in, bank 2", "°C", As::HotTemp),
    (0x7C, Some(3), 7, "Particulate filter temperature coming out, bank 2", "°C", As::HotTemp),
    (0x9A, Some(2), 4, "Hybrid or electric battery current", "A", As::Signed(0.1)),
];

/// One of the other values in an answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Value {
    pub name: &'static str,
    pub unit: &'static str,
    pub value: f64,
}

/// The other values in the answer to `pid` (`b`: its data bytes), those that are there.
pub fn parts(pid: u8, b: &[u8]) -> Vec<Value> {
    PARTS
        .iter()
        .filter(|p| p.0 == pid)
        .filter(|p| {
            p.1.is_none_or(|bit| b.first().is_some_and(|s| s & (1 << bit) != 0))
        })
        .filter_map(|&(_, _, at, name, unit, scale)| {
            Some(Value {
                name,
                unit,
                value: scale.read(b.get(at..)?)?,
            })
        })
        .collect()
}

/// The other values an answer to `pid` can hold: name and unit, fitted or not (a recording's columns are fixed as it starts).
pub fn columns(pid: u8) -> impl Iterator<Item = (&'static str, &'static str)> {
    PARTS.iter().filter(move |p| p.0 == pid).map(|p| (p.3, p.4))
}

/// The other values one module gave with a live value (`j1979::read_many_with`).
#[derive(Clone, Debug, PartialEq)]
pub struct Others {
    pub pid: u8,
    pub from: String,
    pub values: Vec<Value>,
}

impl Others {
    /// What `from`'s answer to `pid` holds beside its main value; None when it holds nothing more.
    pub fn of(pid: u8, from: &str, b: &[u8]) -> Option<Others> {
        let values = parts(pid, b);
        (!values.is_empty()).then(|| Others {
            pid,
            from: from.to_string(),
            values,
        })
    }
}

/// The other values of `pid` to show: the engine computer's (7E8) when it gave some, else the first module's.
pub fn preferred(all: &[Others], pid: u8) -> &[Value] {
    let mut of = all.iter().filter(|o| o.pid == pid);
    let first = of.clone().next();
    of.find(|o| o.from == "7E8")
        .or(first)
        .map_or(&[], |o| &o.values)
}

/// PID 51, the fuel the vehicle uses now, in words.
pub fn fuel_type(v: u8) -> Option<&'static str> {
    Some(match v {
        1 => "gasoline",
        2 => "methanol",
        3 => "ethanol",
        4 => "diesel",
        5 => "propane mix (LPG)",
        6 => "natural gas (CNG)",
        7 => "propane",
        8 => "electric",
        9..=14 => "one of two fuels",
        15 | 16 => "a second fuel and electric",
        17 => "hybrid, gasoline",
        18 => "hybrid, ethanol",
        19 => "hybrid, diesel",
        20 => "hybrid, electric",
        21 => "hybrid, both at once",
        22 => "hybrid, charging by braking",
        23 => "one of two fuels, diesel",
        _ => return None,
    })
}

/// The first engine's data bytes for `pid`, if it answers.
fn bytes(link: &mut dyn Link, pid: u8) -> Option<Vec<u8>> {
    let all = crate::j1979::raw(link, pid).ok()?;
    let good = |a: &&crate::elm::Answer| a.data.len() > 2 && a.data[..2] == [0x41, pid];
    let a = all
        .iter()
        .filter(good)
        .find(|a| a.from == "7E8")
        .or(all.iter().find(good))?;
    Some(a.data[2..].to_vec())
}

/// The other values of every PID in `offered` that has some, and the fuel in words. A PID that does not answer is left out.
pub fn read(link: &mut dyn Link, offered: &[u8]) -> (Vec<Value>, Option<&'static str>) {
    let mut out = Vec::new();
    for p in offered.iter().filter(|p| PARTS.iter().any(|x| x.0 == **p)) {
        if let Some(b) = bytes(link, *p) {
            out.extend(parts(*p, &b));
        }
    }
    let fuel = offered
        .contains(&0x51)
        .then(|| bytes(link, 0x51)?.first().copied())
        .flatten()
        .and_then(fuel_type);
    (out, fuel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_is_read_only_when_its_bit_says_so() {
        let all = [0x3F, 0x12, 0xC0, 0x10, 0, 0, 0, 0, 0, 0];
        let v = parts(0x70, &all);
        assert_eq!(v[0].name, "Boost pressure A target");
        assert_eq!((v[0].value, v[0].unit), (150.0, "kPa"));
        assert_eq!(v.len(), 3);
        // only the sensor's own bit: no target
        assert!(parts(0x70, &[0x02, 0x12, 0xC0, 0x10, 0, 0, 0, 0, 0, 0]).is_empty());
        assert!(parts(0x70, &[0x01, 0x12]).is_empty(), "too short");
        assert!(parts(0x70, &[]).is_empty());
        assert!(parts(0x0C, &[0xFF, 0xFF]).is_empty());
        let a = parts(0x9A, &[0x04, 0, 0, 0, 0xFF, 0x9C]);
        assert_eq!(a[0].value, -10.0);
    }

    #[test]
    fn every_part_belongs_to_a_pid_with_a_value_of_its_own() {
        for (pid, bit, at, name, _, scale) in PARTS {
            let d = crate::j1979::pid(*pid).unwrap();
            assert_ne!(d.name, *name);
            assert!(bit.is_none() || (bit.unwrap() < 8 && *at > 0), "{name}");
            let wide = !matches!(scale, As::Temp | As::Percent | As::Torque | As::One);
            if let Some(n) = crate::j1979::data_len(*pid) {
                assert!(at + usize::from(wide) < n, "{pid:02X} {name}");
            }
        }
        let mut names: Vec<_> = PARTS.iter().map(|p| p.3).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), PARTS.len());
    }

    /// A link whose modules answer every request with the same made-up answers; the requests are kept.
    struct Canned(Vec<crate::elm::Answer>, Vec<Vec<u8>>);

    impl Link for Canned {
        fn request(
            &mut self,
            data: &[u8],
        ) -> Result<Vec<crate::elm::Answer>, crate::elm::ObdError> {
            self.1.push(data.to_vec());
            Ok(self.0.clone())
        }
        fn request_to(
            &mut self,
            _: u32,
            _: u32,
            _: &[u8],
        ) -> Result<Vec<crate::elm::Answer>, crate::elm::ObdError> {
            Err(crate::elm::ObdError::NoData)
        }
        fn protocol(&self) -> crate::elm::Protocol {
            crate::elm::Protocol::Can11At500
        }
        fn adapter(&self) -> String {
            "canned".into()
        }
        fn voltage(&mut self) -> Option<f64> {
            None
        }
    }

    /// ICA-300: the other values come with the main ones from one request, the engine computer's before another module's,
    /// and also when the main value is not there (only turbo B's sensor fitted).
    #[test]
    fn the_other_values_come_in_the_same_answer() {
        let a = |from: &str, data: &[u8]| crate::elm::Answer {
            from: from.into(),
            data: data.to_vec(),
        };
        let mut link = Canned(
            vec![
                a("7E9", &[0x41, 0x72, 0x04, 0, 0, 0xFF, 0]),
                a(
                    "7E8",
                    &[0x41, 0x0C, 0x1A, 0xF8, 0x72, 0x03, 0xFF, 0x33, 0, 0],
                ),
            ],
            vec![],
        );
        let mut others = Vec::new();
        let all = crate::j1979::read_many_with(&mut link, &[0x0C, 0x72], &mut others).unwrap();
        assert_eq!(link.1, [vec![0x01, 0x0C, 0x72]], "one request");
        assert_eq!(all[0].1[0].value, 1726.0);
        assert_eq!(all[1].1.len(), 1, "{all:?}");
        let v = preferred(&others, 0x72);
        assert_eq!(
            (v.len(), v[0].name, v[0].value),
            (1, "Wastegate A target", 100.0)
        );
        assert!(preferred(&others, 0x0C).is_empty());

        let mut b_only = Canned(vec![a("7E8", &[0x41, 0x6F, 0x02, 0, 150])], vec![]);
        others.clear();
        let all = crate::j1979::read_many_with(&mut b_only, &[0x6F], &mut others).unwrap();
        assert!(all[0].1.is_empty(), "no sensor A: {all:?}");
        assert_eq!(preferred(&others, 0x6F)[0].name, "Turbo B inlet pressure");
    }

    /// A recording's columns can be told apart from every standard value's.
    #[test]
    fn no_other_value_has_a_standard_values_name() {
        for p in PARTS {
            assert!(crate::j1979::PIDS.iter().all(|d| d.name != p.3), "{}", p.3);
        }
        assert_eq!(columns(0x72).count(), 3);
        assert_eq!(columns(0x0C).count(), 0);
    }

    #[test]
    fn the_fuel_has_words() {
        assert_eq!(fuel_type(1), Some("gasoline"));
        assert_eq!(fuel_type(0), None);
        assert_eq!(fuel_type(200), None);
    }
}
