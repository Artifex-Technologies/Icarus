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

    #[test]
    fn the_fuel_has_words() {
        assert_eq!(fuel_type(1), Some("gasoline"));
        assert_eq!(fuel_type(0), None);
        assert_eq!(fuel_type(200), None);
    }
}
