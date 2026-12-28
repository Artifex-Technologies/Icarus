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
    /// One byte times this.
    Times(f64),
    /// Two bytes in twentieths, less 1600.
    Amps,
    /// Four bytes times this.
    Four(f64),
    /// This bit of the byte: 1 or 0.
    Bit(u8),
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
            As::Times(k) => one()? * k,
            As::Amps => f64::from(two()?) / 20.0 - 1600.0,
            As::Four(k) => {
                f64::from(u32::from_be_bytes([
                    *b.first()?,
                    *b.get(1)?,
                    *b.get(2)?,
                    *b.get(3)?,
                ])) * k
            }
            As::Bit(n) => f64::from(b.first()? >> n & 1),
        })
    }
}

/// PID, the bit that says it is there (None: always), where its bytes start, name, unit, scaling.
type Part = (u8, Option<u8>, usize, &'static str, &'static str, As);

const KPA32: As = As::Two(1.0 / 32.0);
const KPA100: As = As::Two(0.01);
const OXYGEN: As = As::Two(100.0 / 65535.0);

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
    (0x7B, Some(1), 3, "Particulate filter pressure going in, bank 2", "kPa", KPA100),
    (0x7B, Some(2), 5, "Particulate filter pressure coming out, bank 2", "kPa", KPA100),
    (0x7C, Some(1), 3, "Particulate filter temperature coming out, bank 1", "°C", As::HotTemp),
    (0x7C, Some(2), 5, "Particulate filter temperature going in, bank 2", "°C", As::HotTemp),
    (0x7C, Some(3), 7, "Particulate filter temperature coming out, bank 2", "°C", As::HotTemp),
    (0x7F, Some(1), 5, "Engine idling time, total", "h", As::Four(1.0 / 3600.0)),
    (0x7F, Some(2), 9, "Engine time driving other equipment (PTO), total", "h", As::Four(1.0 / 3600.0)),
    (0x83, Some(1), 3, "NOx, bank 1 sensor 2", "ppm", As::Two(1.0)),
    (0x83, Some(2), 5, "NOx, bank 2 sensor 1", "ppm", As::Two(1.0)),
    (0x83, Some(3), 7, "NOx, bank 2 sensor 2", "ppm", As::Two(1.0)),
    (0x85, Some(1), 3, "Exhaust fluid (DEF) use asked for, average", "L/h", As::Two(1.0 / 200.0)),
    (0x85, Some(2), 5, "Exhaust fluid (DEF) level by its dosing system", "%", As::Percent),
    (0x86, Some(1), 3, "Soot in the exhaust, bank 2 sensor 1", "mg/m³", As::Two(1.0 / 80.0)),
    (0x87, Some(1), 3, "Intake manifold pressure B, absolute (wide range)", "kPa", KPA32),
    (0x8B, Some(0), 1, "Particulate filter cleaning itself now", "1 = yes", As::Bit(0)),
    (0x8B, Some(5), 3, "Average time between filter cleanings", "min", As::Two(1.0)),
    (0x8B, Some(6), 5, "Average distance between filter cleanings", "km", As::Two(1.0)),
    (0x8C, Some(1), 3, "Exhaust oxygen, bank 1 sensor 2 (diesel)", "%", OXYGEN),
    (0x8C, Some(2), 5, "Exhaust oxygen, bank 2 sensor 1 (diesel)", "%", OXYGEN),
    (0x8C, Some(3), 7, "Exhaust oxygen, bank 2 sensor 2 (diesel)", "%", OXYGEN),
    (0x8C, Some(4), 9, "Exhaust lambda, bank 1 sensor 1 (diesel)", "λ", As::Two(1.0 / 8192.0)),
    (0x8C, Some(5), 11, "Exhaust lambda, bank 1 sensor 2 (diesel)", "λ", As::Two(1.0 / 8192.0)),
    (0x8C, Some(6), 13, "Exhaust lambda, bank 2 sensor 1 (diesel)", "λ", As::Two(1.0 / 8192.0)),
    (0x8C, Some(7), 15, "Exhaust lambda, bank 2 sensor 2 (diesel)", "λ", As::Two(1.0 / 8192.0)),
    (0x98, Some(1), 3, "Exhaust gas temperature, bank 1 sensor 6", "°C", As::HotTemp),
    (0x98, Some(2), 5, "Exhaust gas temperature, bank 1 sensor 7", "°C", As::HotTemp),
    (0x98, Some(3), 7, "Exhaust gas temperature, bank 1 sensor 8", "°C", As::HotTemp),
    (0x99, Some(1), 3, "Exhaust gas temperature, bank 2 sensor 6", "°C", As::HotTemp),
    (0x99, Some(2), 5, "Exhaust gas temperature, bank 2 sensor 7", "°C", As::HotTemp),
    (0x99, Some(3), 7, "Exhaust gas temperature, bank 2 sensor 8", "°C", As::HotTemp),
    (0x9A, Some(2), 4, "Hybrid or electric battery current", "A", As::Signed(0.1)),
    (0x9B, Some(1), 1, "Exhaust fluid (DEF) strength", "%", As::Times(0.25)),
    (0x9B, Some(2), 2, "Exhaust fluid (DEF) tank temperature", "°C", As::Temp),
    (0xA5, Some(1), 2, "Exhaust fluid (DEF) used on this drive", "L", As::Two(1.0 / 2000.0)),
    (0xB3, Some(0), 3, "Hybrid battery pack A charge rate", "kW", As::Two(0.05)),
    (0xB3, Some(1), 5, "Hybrid battery pack B charge rate", "kW", As::Two(0.05)),
    (0xB4, Some(0), 2, "Hybrid battery pack A temperature", "°C", As::Temp),
    (0xB4, Some(1), 3, "Hybrid battery pack B temperature", "°C", As::Temp),
    (0xB5, Some(0), 3, "Hybrid battery pack A current", "A", As::Amps),
    (0xB5, Some(1), 5, "Hybrid battery pack B current", "A", As::Amps),
    (0xB6, Some(0), 3, "Hybrid battery pack A voltage", "V", As::Two(0.05)),
    (0xB6, Some(1), 5, "Hybrid battery pack B voltage", "V", As::Two(0.05)),
    (0xB7, Some(0), 1, "Hybrid battery cell temperature, coldest", "°C", As::Temp),
    (0xB7, Some(2), 3, "Hybrid battery cell temperature, average", "°C", As::Temp),
    (0xB7, Some(3), 4, "Hybrid battery bus bar temperature", "°C", As::Temp),
    (0xB7, Some(4), 5, "Hybrid battery cooling fluid temperature", "°C", As::Temp),
    (0xB9, None, 2, "Hybrid battery cell voltage, highest", "V", As::Two(0.001)),
    (0xBA, None, 1, "Hybrid battery charging current limit", "A", As::Signed(0.1)),
    (0xBA, None, 3, "Hybrid battery discharging current limit", "A", As::Signed(0.1)),
    (0xBE, Some(0), 2, "Hybrid battery pack A health", "%", As::Times(0.4)),
    (0xBE, Some(1), 3, "Hybrid battery pack B health", "%", As::Times(0.4)),
    (0xC3, Some(1), 2, "Fuel level, tank B", "%", As::Percent),
    (0xCB, Some(1), 3, "Exhaust pressure, bank 2 sensor 2", "kPa", KPA100),
    (0xCC, Some(1), 3, "Electric motor B speed", "rpm", As::Signed(1.0)),
    (0xCC, Some(2), 5, "Electric motor C speed", "rpm", As::Signed(1.0)),
    (0xCC, Some(3), 7, "Electric motor D speed", "rpm", As::Signed(1.0)),
    (0xCD, Some(1), 3, "Electric motor B torque", "Nm", As::Signed(1.0)),
    (0xCD, Some(2), 5, "Electric motor C torque", "Nm", As::Signed(1.0)),
    (0xCD, Some(3), 7, "Electric motor D torque", "Nm", As::Signed(1.0)),
    (0xCF, Some(1), 3, "Catalyst temperature B (wide range)", "°C", As::HotTemp),
    (0xCF, Some(2), 5, "Catalyst temperature C (wide range)", "°C", As::HotTemp),
    (0xCF, Some(3), 7, "Catalyst temperature D (wide range)", "°C", As::HotTemp),
    (0xD1, None, 0, "Hybrid battery charging power limit", "kW", As::Two(0.05)),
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
            let bytes = match scale {
                As::Temp | As::Percent | As::Torque | As::One | As::Times(_) | As::Bit(_) => 1,
                As::HotTemp | As::Two(_) | As::Signed(_) | As::Amps => 2,
                As::Four(_) => 4,
            };
            if let Some(n) = crate::j1979::data_len(*pid) {
                assert!(at + bytes <= n, "{pid:02X} {name}");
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

    /// ICA-300: a diesel's and a hybrid's answers, with made-up numbers.
    #[test]
    fn diesel_and_hybrid_answers_give_every_value_they_hold() {
        let of = |pid: u8, b: &[u8]| -> Vec<(&'static str, f64)> {
            let round = |v: f64| (v * 1000.0).round() / 1000.0;
            parts(pid, b)
                .iter()
                .map(|v| (v.name, round(v.value)))
                .collect()
        };
        // the filter burns itself clean now; no average yet
        assert_eq!(
            of(0x8B, &[0x11, 0x01, 0xFF, 0, 0, 0, 0]),
            [("Particulate filter cleaning itself now", 1.0)]
        );
        assert_eq!(
            of(0x9B, &[0x0E, 130, 65, 128]),
            [
                ("Exhaust fluid (DEF) strength", 32.5),
                ("Exhaust fluid (DEF) tank temperature", 25.0)
            ]
        );
        let idle = [0x03, 0, 0, 0x0E, 0x10, 0, 0, 0x1C, 0x20, 0, 0, 0, 0];
        assert_eq!(of(0x7F, &idle), [("Engine idling time, total", 2.0)]);
        let mut amps = [0u8; 19];
        amps[0] = 0x01;
        amps[3..5].copy_from_slice(&32_200u16.to_be_bytes());
        assert_eq!(of(0xB5, &amps), [("Hybrid battery pack A current", 10.0)]);
        assert_eq!(
            of(0xB9, &[0x0E, 0x74, 0x0F, 0xA0]),
            [("Hybrid battery cell voltage, highest", 4.0)]
        );
        let main = |pid: u8, b: &[u8]| crate::j1979::pid(pid).unwrap().decode(b);
        assert_eq!(main(0x7F, &idle), Some(1.0));
        assert_eq!(main(0xB9, &[0x0E, 0x74, 0x0F, 0xA0]), Some(3.7));
        assert_eq!(main(0xBE, &[0, 200]), Some(80.0));
        assert_eq!(main(0xC2, &[0, 0x01, 0x11, 0x70]), Some(70.0));
        assert_eq!(main(0xCC, &[1, 0xFF, 0x38]), Some(-200.0));
        assert_eq!(main(0xCC, &[0, 0xFF, 0x38]), None, "no motor A");
        assert_eq!(main(0xB4, &[0]), None, "too short");
    }

    #[test]
    fn the_fuel_has_words() {
        assert_eq!(fuel_type(1), Some("gasoline"));
        assert_eq!(fuel_type(0), None);
        assert_eq!(fuel_type(200), None);
    }
}
