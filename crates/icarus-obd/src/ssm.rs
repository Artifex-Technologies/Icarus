//! Subaru's own protocol for detailed live values (SSM, "Subaru Select Monitor"; ICA-284): values OBD-II has no
//! number for (knock correction, learned ignition timing, wastegate duty, boost, each camshaft's advance).
//!
//! The engine computer (7E0) is asked `AA` for its identity: `EA`, three bytes, its five-byte ROM ID and then flags, a bit
//! for each value it has. A value is read with `A8 00` and its three-byte address, answered `E8` and the byte. Only the
//! values of `VALUES`, which the computer says it has, are asked, one to a request, so a plain ELM327 can send it.
//!
//! Reads only. The same protocol writes (`B0`, `B8`) and reads memory in blocks (`A0`): none of that is here, and the
//! read-only floor on every link (`lock::changes_vehicle`) lets through only the two forms `is_read` names, whose address
//! is in the computer's table of values, never its memory. Asked of a vehicle whose VIN is a Subaru's and of no other.
//!
//! The facts are from public protocol notes (docs/REFERENCES.md). Not yet checked on a real
//! Subaru.
//!
//! A computer that does not answer over CAN is asked on the K-line (`Elm::ssm_kline`: 4800 baud, no wake-up), where the
//! first request is `BF`, answered `FF` and the same bytes; the reads are the same.

use crate::elm::Protocol;
use crate::link::Link;
use crate::vehicles::{self, Profile};

const ENGINE: (u32, u32) = (0x7E0, 0x7E8);
/// The first flag byte in the answer to `AA` (after `EA`, three bytes and the ROM ID's five).
const FLAGS: usize = 9;
/// The last address of the table of values.
const LAST: u16 = 0x011D;

/// A value the engine computer may have.
pub struct Def {
    /// Where its flag is: the byte in the answer to `AA`, and the bit.
    flag: (usize, u8),
    address: u16,
    pub name: &'static str,
    pub unit: &'static str,
    convert: fn(f64) -> f64,
}

const fn d(
    flag: (usize, u8),
    address: u16,
    name: &'static str,
    unit: &'static str,
    convert: fn(f64) -> f64,
) -> Def {
    Def {
        flag,
        address,
        name,
        unit,
        convert,
    }
}

fn as_is(v: f64) -> f64 {
    v
}
fn percent(v: f64) -> f64 {
    v * 100.0 / 255.0
}
fn trim(v: f64) -> f64 {
    (v - 128.0) / 1.28
}
fn half_degrees(v: f64) -> f64 {
    (v - 128.0) / 2.0
}
fn cam(v: f64) -> f64 {
    v - 50.0
}
fn celsius(v: f64) -> f64 {
    v - 40.0
}
fn above_outside(v: f64) -> f64 {
    v - 128.0
}
fn lambda(v: f64) -> f64 {
    v / 128.0
}
fn sensor_volts(v: f64) -> f64 {
    v * 0.02
}

/// The one-byte values, those a tuner or a mechanic looks at first. The two-byte ones (engine speed, air flow, oxygen
/// sensor volts) are left to OBD-II, which gives them too: two requests could catch one between its bytes. Pressures: a
/// step is 37/255 psi, 1 kPa.
pub const VALUES: &[Def] = &[
    d((11, 1), 0x22, "Knock correction", "°", half_degrees),
    d((12, 3), 0x28, "Learned ignition timing", "°", half_degrees),
    d((10, 6), 0x11, "Ignition timing", "°", half_degrees),
    d(
        (12, 7),
        0x24,
        "Manifold pressure against outside air (boost)",
        "kPa",
        above_outside,
    ),
    d((9, 1), 0x0D, "Manifold absolute pressure", "kPa", as_is),
    d((11, 0), 0x23, "Atmospheric pressure", "kPa", as_is),
    d((13, 3), 0x30, "Primary wastegate duty", "%", percent),
    d((13, 2), 0x31, "Secondary wastegate duty", "%", percent),
    d((9, 7), 0x07, "Engine load", "%", percent),
    d((10, 3), 0x15, "Throttle opening", "%", percent),
    d((12, 2), 0x29, "Accelerator opening", "%", |v| v / 2.56),
    d((9, 5), 0x09, "Fuel correction 1", "%", trim),
    d((9, 4), 0x0A, "Fuel learning 1", "%", trim),
    d((9, 3), 0x0B, "Fuel correction 2", "%", trim),
    d((9, 2), 0x0C, "Fuel learning 2", "%", trim),
    d((16, 3), 0xD0, "Fuel correction 3", "%", trim),
    d((16, 2), 0xD1, "Fuel learning 3", "%", trim),
    d((16, 5), 0x46, "Air/fuel sensor 1", "λ", lambda),
    d((16, 4), 0x47, "Air/fuel sensor 2", "λ", lambda),
    d((11, 3), 0x20, "Injector pulse width 1", "ms", |v| v * 0.256),
    d((11, 2), 0x21, "Injector pulse width 2", "ms", |v| v * 0.256),
    d((14, 0), 0x3B, "Fuel pump duty", "%", percent),
    d((41, 2), 0x105, "Fuel pressure, high side", "kPa", |v| {
        v * 40.0
    }),
    d((9, 6), 0x08, "Coolant temperature", "°C", celsius),
    d((10, 5), 0x12, "Intake air temperature", "°C", celsius),
    d((12, 1), 0x2A, "Fuel temperature", "°C", celsius),
    d((41, 1), 0x106, "Exhaust gas temperature", "°C", |v| {
        (v + 40.0) * 5.0
    }),
    d((11, 7), 0x1C, "Battery voltage", "V", |v| v * 0.08),
    d((11, 6), 0x1D, "Air flow sensor", "V", sensor_volts),
    d((15, 7), 0x3C, "Intake cam advance, right", "°", cam),
    d((15, 6), 0x3D, "Intake cam advance, left", "°", cam),
    d((44, 7), 0x118, "Exhaust cam advance, right", "°", cam),
    d((44, 6), 0x119, "Exhaust cam advance, left", "°", cam),
    d((13, 1), 0x32, "Purge valve duty", "%", percent),
    d((14, 1), 0x3A, "Alternator duty", "%", as_is),
    d((10, 7), 0x10, "Vehicle speed", "km/h", as_is),
    d((17, 5), 0x4A, "Gear", "", |v| v + 1.0),
    d((56, 7), 0xCE, "Roughness, cylinder 1", "", as_is),
    d((56, 6), 0xCF, "Roughness, cylinder 2", "", as_is),
    d((56, 5), 0xD8, "Roughness, cylinder 3", "", as_is),
    d((56, 4), 0xD9, "Roughness, cylinder 4", "", as_is),
];

/// Whether `data` is one of the two requests sent here: what the computer is and has (`AA` alone), or one value of its
/// table, once (`A8 00` and an address no higher than the table's last). Block and memory reads, reads that repeat until
/// stopped, several addresses at once and every write are not.
pub fn is_read(data: &[u8]) -> bool {
    match data {
        [0xAA] => true,
        [0xA8, 0x00, 0x00, hi, lo] => u16::from_be_bytes([*hi, *lo]) <= LAST,
        _ => false,
    }
}

/// The same two on the K-line, where the first is `BF`. The read-only floor does not know `BF`: only `Elm::ssm_kline` sends it.
pub fn kline_read(data: &[u8]) -> bool {
    data == [0xBF] || (data.first() == Some(&0xA8) && is_read(data))
}

/// What the engine computer says it is and has.
pub struct Computer {
    /// It answers on the K-line, not over CAN.
    pub kline: bool,
    /// Its ROM ID, ten hex digits: the software it runs.
    pub rom_id: String,
    pub values: Vec<&'static Def>,
}

/// Why SSM is not asked of this vehicle, if it is not.
fn refused(link: &mut dyn Link, profiles: &[Profile]) -> Option<String> {
    match crate::j1979::vin(link) {
        Ok(Some(v)) if vehicles::for_vin(profiles, &v).is_some_and(|p| p.id == "subaru") => None,
        Ok(Some(_)) => Some(
            "this is not a Subaru by its VIN: these values are Subaru's own, and nothing was asked"
                .into(),
        ),
        Ok(None) => Some(
            "the vehicle gave no VIN, so it is not known to be a Subaru, and nothing was asked"
                .into(),
        ),
        Err(e) => Some(format!(
            "the VIN could not be read ({e}), so nothing was asked"
        )),
    }
}

fn ask(link: &mut dyn Link, kline: bool, data: &[u8]) -> Result<Vec<u8>, String> {
    let (tx, rx) = ENGINE;
    let answers = if kline {
        vec![link.ssm_kline(data).map_err(|e| e.to_string())?]
    } else if is_read(data) {
        let a = link.request_to(tx, rx, data).map_err(|e| e.to_string())?;
        a.into_iter().map(|a| a.data).collect()
    } else {
        return Err("not one of the reads Icarus sends a Subaru".into());
    };
    if let Some([_, _, code, ..]) = answers
        .iter()
        .find(|a| a.first() == Some(&0x7F))
        .map(Vec::as_slice)
    {
        return Err(format!(
            "the engine computer refuses it ({})",
            crate::uds::nrc(*code)
        ));
    }
    answers
        .into_iter()
        // BF is answered FF, AA EA, A8 E8
        .find(|a| a.first() == Some(&(data[0] | 0x40)))
        .ok_or_else(|| "the engine computer gave no answer Icarus can read".into())
}

/// Asks the engine computer of a Subaru what it is and which of `VALUES` it has.
pub fn computer(link: &mut dyn Link, profiles: &[Profile]) -> Result<Computer, String> {
    if let Some(why) = refused(link, profiles) {
        return Err(why);
    }
    // over CAN where the vehicle has it; else, or if the computer does not answer there, on the K-line
    let can = if link.protocol() == Protocol::Can11At500 {
        ask(link, false, &[0xAA])
    } else {
        Err("this vehicle's OBD-II is not on 11-bit CAN at 500 kbit/s".into())
    };
    let (kline, a) = match can {
        Ok(a) => (false, a),
        Err(can) => match ask(link, true, &[0xBF]) {
            Ok(a) => (true, a),
            Err(line) => {
                let back = link.leave_ssm_line();
                let back = back.map_err(|e| {
                    format!(" The adapter was not set back ({e}): unplug it and plug it in again.")
                });
                return Err(format!(
                    "no values of Subaru's own: over CAN, {can}; on the K-line, {line}.{}",
                    back.err().unwrap_or_default()
                ));
            }
        },
    };
    if a.len() <= FLAGS {
        return Err("the engine computer's answer is too short to say which values it has".into());
    }
    Ok(Computer {
        kline,
        rom_id: a[4..FLAGS].iter().map(|b| format!("{b:02X}")).collect(),
        values: VALUES
            .iter()
            .filter(|v| a.get(v.flag.0).is_some_and(|b| b >> v.flag.1 & 1 == 1))
            .collect(),
    })
}

/// One value of the computer's own now, in its unit.
pub fn read(link: &mut dyn Link, c: &Computer, v: &Def) -> Result<f64, String> {
    let [hi, lo] = v.address.to_be_bytes();
    match ask(link, c.kline, &[0xA8, 0x00, 0x00, hi, lo])?.as_slice() {
        [_, b] => Ok((v.convert)(f64::from(*b))),
        other => Err(format!(
            "{} bytes came where one was asked for",
            other.len().saturating_sub(1)
        )),
    }
}

/// The OBD-II value that is the same thing as the one at an address, to compare the two on a real Subaru.
const STANDARD: &[(u16, u8)] = &[
    (0x07, 0x04),
    (0x08, 0x05),
    (0x09, 0x06),
    (0x0A, 0x07),
    (0x0B, 0x08),
    (0x0C, 0x09),
    (0x0D, 0x0B),
    (0x10, 0x0D),
    (0x11, 0x0E),
    (0x12, 0x0F),
    (0x15, 0x11),
    (0x1C, 0x42),
    (0x23, 0x33),
];

impl Def {
    /// The engine's OBD-II reading of the same value now, where OBD-II has one and the engine gives it.
    pub fn standard(&self, link: &mut dyn Link) -> Option<f64> {
        let pid = STANDARD.iter().find(|s| s.0 == self.address)?.1;
        let r = crate::j1979::read(link, pid).ok()?;
        r.iter().find(|r| r.from == "7E8").map(|r| r.value)
    }

    /// A reading in words: "7.3 psi (50.0 kPa)", "-1.5 °".
    pub fn text(&self, v: f64) -> String {
        let dec = match self.unit {
            "" => 0,
            "λ" => 2,
            _ => 1,
        };
        if self.unit.is_empty() {
            format!("{v:.0}")
        } else {
            crate::units::both(self.unit, v, dec)
        }
    }

    /// Its column in a recording, as the standard values' are named.
    pub fn column(&self) -> String {
        if self.unit.is_empty() {
            self.name.to_string()
        } else {
            format!("{} [{}]", self.name, self.unit)
        }
    }
}

/// The simulated Subaru's answers (`SimCar::subaru`), made up: the values a turbo engine has at a warm idle.
pub(crate) mod made_up {
    use super::*;

    /// The byte each value reads; one not here is a value this computer does not have.
    const BYTES: &[(u16, u8)] = &[
        (0x22, 128),
        (0x28, 134),
        (0x11, 156),
        (0x24, 60),
        (0x0D, 33),
        (0x23, 101),
        (0x30, 0),
        (0x07, 45),
        (0x15, 10),
        (0x29, 0),
        (0x09, 130),
        (0x0A, 124),
        (0x46, 128),
        (0x20, 9),
        (0x08, 128),
        (0x12, 70),
        (0x1C, 176),
        (0x3C, 50),
        (0x3D, 50),
        (0x10, 0),
    ];

    pub(crate) fn answer(req: &[u8]) -> Vec<u8> {
        match req {
            [first @ (0xAA | 0xBF)] => {
                let mut a = vec![first | 0x40, 0xA2, 0x10, 0x0F, 0x12, 0x34, 0x56, 0x78, 0x9A];
                a.resize(57, 0);
                for v in VALUES
                    .iter()
                    .filter(|v| BYTES.iter().any(|b| b.0 == v.address))
                {
                    a[v.flag.0] |= 1 << v.flag.1;
                }
                a
            }
            [0xA8, 0x00, 0x00, hi, lo] => {
                let at = u16::from_be_bytes([*hi, *lo]);
                let b = BYTES.iter().find(|b| b.0 == at).map_or(0, |b| b.1);
                vec![0xE8, b]
            }
            _ => vec![0x7F, req.first().copied().unwrap_or(0), 0x11],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::Elm;
    use crate::sim::SimCar;

    fn profiles() -> Vec<Profile> {
        vehicles::load(None).0
    }

    #[test]
    fn only_the_two_reads_are_let_through() {
        for ok in [
            &[0xAA][..],
            &[0xA8, 0, 0, 0, 0x22],
            &[0xA8, 0, 0, 0x01, 0x1D],
        ] {
            assert!(
                is_read(ok) && !crate::lock::changes_vehicle(ok),
                "{ok:02X?}"
            );
        }
        for no in [
            &[][..],
            // writes a value, writes memory
            &[0xB8, 0, 0, 0x6F, 0x01],
            &[0xB0, 0x20, 0, 0, 1, 2, 3, 4],
            // memory in blocks; again and again until stopped; outside the table; memory; two at once; cut short
            &[0xA0, 0, 0x20, 0, 0, 0x7F],
            &[0xA8, 1, 0, 0, 0x22],
            &[0xA8, 0, 0, 0x01, 0x1E],
            &[0xA8, 0, 0xFF, 0x20, 0x00],
            &[0xA8, 0, 0, 0, 0x22, 0, 0, 0x23],
            &[0xA8, 0, 0, 0],
            &[0xAA, 0],
            &[0xBF],
        ] {
            assert!(
                !is_read(no) && crate::lock::changes_vehicle(no),
                "{no:02X?}"
            );
        }
        assert!(VALUES
            .iter()
            .all(|v| v.address <= LAST && v.flag.0 >= FLAGS && v.flag.1 < 8));
        for (i, v) in VALUES.iter().enumerate() {
            assert!(
                VALUES[..i]
                    .iter()
                    .all(|o| o.address != v.address && o.flag != v.flag && o.name != v.name),
                "{}",
                v.name
            );
        }
    }

    #[test]
    fn a_subaru_says_what_it_has_and_only_that_is_read() {
        let mut elm = Elm::connect(Box::new(SimCar::subaru())).unwrap();
        let c = computer(&mut elm, &profiles()).unwrap();
        assert_eq!(c.rom_id, "123456789A");
        assert_eq!(c.values.len(), 20);
        assert!(!c.values.iter().any(|v| v.name == "Exhaust gas temperature"));
        let mut now = |name: &str| {
            let v = c.values.iter().find(|v| v.name == name).unwrap();
            v.text(read(&mut elm, &c, v).unwrap())
        };
        assert_eq!(now("Knock correction"), "0.0 °");
        assert_eq!(now("Learned ignition timing"), "3.0 °");
        assert_eq!(now("Ignition timing"), "14.0 °");
        assert_eq!(now("Coolant temperature"), "190.4 °F (88.0 °C)");
        assert_eq!(now("Battery voltage"), "14.1 V");
        assert_eq!(now("Air/fuel sensor 1"), "1.00 λ");
        assert!(now("Manifold pressure against outside air (boost)").starts_with("-9.9 psi"));
    }

    #[test]
    fn a_computer_silent_over_can_is_read_on_the_k_line_and_the_adapter_set_back() {
        let (rec, sent) = crate::sim::recording::Recorder::new(SimCar::subaru_kline());
        let mut elm = Elm::connect(Box::new(rec)).unwrap();
        let c = computer(&mut elm, &profiles()).unwrap();
        assert!(c.kline && c.rom_id == "123456789A" && c.values.len() == 20);
        let v = |n: &str| *c.values.iter().find(|v| v.name == n).unwrap();
        let coolant = v("Coolant temperature");
        assert_eq!(read(&mut elm, &c, coolant), Ok(88.0));
        // OBD-II in between puts the adapter back, and the K-line is set again after
        assert!(coolant.standard(&mut elm).is_some());
        assert_eq!(read(&mut elm, &c, v("Learned ignition timing")), Ok(3.0));
        assert!(elm.request_to(0x7E1, 0x7E9, &[0x3E, 0x00]).is_ok());
        for no in [
            &[0xB8, 0, 0, 0x6F, 1][..],
            &[0xA0, 0, 0, 0, 0, 1],
            &[0xAA],
            &[0xBF, 0],
            &[],
        ] {
            let before = sent.lock().unwrap().len();
            assert!(elm.ssm_kline(no).is_err());
            assert_eq!(sent.lock().unwrap().len(), before, "{no:02X?}");
        }
        let log = sent.lock().unwrap().concat();
        assert_eq!(log.matches("ATIB48").count(), 2);
        assert_eq!(log.matches("ATIB10").count(), 2);
        assert!(!log.contains("ATSP3"), "never stored as the default");
    }

    #[test]
    fn a_subaru_that_answers_neither_way_says_so_and_still_gives_obd() {
        let car = SimCar::new().with_vin(crate::sim::SUBARU_VIN);
        let mut elm = Elm::connect(Box::new(car)).unwrap();
        let why = computer(&mut elm, &profiles()).err().unwrap();
        assert!(
            why.contains("over CAN") && why.contains("on the K-line"),
            "{why}"
        );
        assert!(crate::j1979::read(&mut elm, 0x0C).is_ok());
    }

    #[test]
    fn another_make_is_asked_nothing() {
        for car in [SimCar::new(), SimCar::gm(), SimCar::honda()] {
            let (rec, sent) = crate::sim::recording::Recorder::new(car);
            let mut elm = Elm::connect(Box::new(rec)).unwrap();
            assert!(computer(&mut elm, &profiles()).is_err());
            let all = sent.lock().unwrap().join("\n");
            assert!(
                !all.split(['\r', '\n'])
                    .any(|l| l == "AA" || l.starts_with("A8")),
                "{all}"
            );
        }
    }
}
