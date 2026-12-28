//! OBD on UDS (SAE J1979-2, ISO 27145; ICA-188): a vehicle whose emissions-related modules answer UDS's reading services
//! in place of OBD-II's own. It does not answer `01 00`; it answers `22 F400`. The ELM327 link finds such a vehicle when
//! it connects for a command that reads one (`elm::Search::AlsoUds`, `Link::obd_on_uds`), and `icarus obd live`,
//! `codes` and `info` read it through this module.
//!
//! Written from public descriptions of J1979-2 and ISO 27145 as generally known, from memory: both are paid documents, I
//! have not read them, and nothing here is checked against their text or tried on a vehicle. What is taken from memory:
//! - live values are the data identifiers F400-F4FF, F4xx holding what service 01's PID xx holds, laid out the same, so
//!   `j1979::pid`'s formulas read them; F400, F420... are the same bit maps of what is offered;
//! - vehicle information is F800-F8FF, F8xx holding what service 09's info type xx holds: F802 the VIN, F804 the
//!   calibration IDs, F806 the CVNs, F80A the module's name; whether service 09's count byte comes first there I do not
//!   remember, so one is taken off where the length says it is there;
//! - codes are read with service 19, of the emissions-related group (functional group 33): `19 42` (codes by status
//!   and severity) gives the stored and pending ones, `19 55` the permanent ones; each code is three bytes, SAE J2012's
//!   two and a failure type byte (format 04), with ISO 14229-1's status byte after it;
//! - readiness is read a group at a time with `19 56` (codes by readiness group): a group is complete when none of its
//!   codes has "test not completed since the last clear" set. The groups' numbers and names (`GROUPS`) are as I
//!   remember them.
//!
//! Every request goes to every module at once, as OBD-II's do, and each is a read: `ask` puts it to
//! `uds::check_read_only` and `lock::changes_vehicle` before it is sent, and the link asks the second again underneath.
//! J1979-2's way of clearing codes is not here: clearing stays as `clear.rs` has it.

use crate::elm::{Answer, ObdError};
use crate::j1979::{self, PerModule, Reading};
use crate::j1979_parts::Others;
use crate::link::Link;

/// The functional group of the emissions-related codes (ISO 14229-1's group identifier as J1979-2 uses it, from memory).
pub const EMISSIONS: u8 = 0x33;

/// The status bits asked for in `19 42`: pending (04) and confirmed (08).
const PENDING_OR_CONFIRMED: u8 = 0x0C;

/// Sends `req` to every module, after the read-only checks: a request `uds::check_read_only` or `lock::changes_vehicle`
/// does not count as a read is refused here with nothing sent. Nothing answering is no answers, not an error.
fn ask(link: &mut dyn Link, req: &[u8]) -> Result<Vec<Answer>, ObdError> {
    crate::uds::check_read_only(req)?;
    if crate::lock::changes_vehicle(req) {
        return Err(ObdError::Adapter(format!(
            "{req:02X?} is not a read: OBD on UDS sends only reads"
        )));
    }
    match link.request(req) {
        Err(ObdError::NoData) => Ok(vec![]),
        r => r,
    }
}

/// Each module's data for the identifier `did` (`22 <did>`): what follows `62 <did>`, positive answers only.
fn did(link: &mut dyn Link, did: u16) -> Result<Vec<(Answer, Vec<u8>)>, ObdError> {
    let [hi, lo] = did.to_be_bytes();
    Ok(ask(link, &[0x22, hi, lo])?
        .into_iter()
        .filter(|a| a.data.len() > 3 && a.data[..3] == [0x62, hi, lo])
        .map(|a| {
            let data = a.data[3..].to_vec();
            (a, data)
        })
        .collect())
}

/// The live values each module offers (F400, F420...: the same bit maps as service 01's PID 00, 20...).
pub fn supported(link: &mut dyn Link) -> Result<PerModule<Vec<u8>>, ObdError> {
    let mut out: PerModule<Vec<u8>> = Vec::new();
    let mut base = 0u8;
    loop {
        let mut more = false;
        for (a, data) in did(link, 0xF400 | base as u16)? {
            let Some(map) = data.get(..4) else { continue };
            let pids = j1979::bitmap(base, map);
            more |= pids.contains(&base.wrapping_add(0x20));
            match out.iter_mut().find(|o| o.0 == a.from) {
                Some(o) => o.2.extend(pids),
                None => out.push((a.from.clone(), a.module(), pids)),
            }
        }
        if !more || base >= 0xE0 {
            return Ok(out);
        }
        base += 0x20;
    }
}

/// Every module's reading of the live value `pid` (`22 F4<pid>`, read by `j1979::pid`'s formula).
pub fn read(link: &mut dyn Link, pid: u8) -> Result<Vec<Reading>, ObdError> {
    read_with(link, pid, &mut Vec::new())
}

/// `read`, the other values in each answer added to `others` (ICA-300).
fn read_with(
    link: &mut dyn Link,
    pid: u8,
    others: &mut Vec<Others>,
) -> Result<Vec<Reading>, ObdError> {
    let p = j1979::pid(pid)
        .ok_or_else(|| ObdError::Garbled(format!("Icarus does not know PID {pid:02X} yet")))?;
    Ok(did(link, 0xF400 | pid as u16)?
        .into_iter()
        .filter_map(|(a, data)| {
            others.extend(Others::of(pid, &a.from, &data));
            p.decode(&data).map(|value| Reading {
                from: a.from.clone(),
                module: a.module(),
                value,
            })
        })
        .collect())
}

/// Several live values, one identifier a request (an ELM327 sends one CAN frame, which holds three identifiers at
/// most, and one a request keeps an answer from being split by guessed lengths): each PID asked that Icarus knows, with
/// its readings, in the order asked, as `j1979::read_many` gives them.
pub fn read_many(link: &mut dyn Link, pids: &[u8]) -> Result<Vec<(u8, Vec<Reading>)>, ObdError> {
    read_many_with(link, pids, &mut Vec::new())
}

/// `read_many`, the other values in the same answers added to `others`, as `j1979::read_many_with` does.
pub fn read_many_with(
    link: &mut dyn Link,
    pids: &[u8],
    others: &mut Vec<Others>,
) -> Result<Vec<(u8, Vec<Reading>)>, ObdError> {
    pids.iter()
        .filter(|p| j1979::pid(**p).is_some())
        .map(|&p| read_with(link, p, others).map(|r| (p, r)))
        .collect()
}

/// The text items in a module's answer to an F8xx identifier, each `len` bytes (the printable characters, padding
/// taken off), a leading count byte taken off when the length says it is there.
fn text_items(data: &[u8], len: usize) -> Vec<String> {
    let body = if data.len() % len == 1 {
        &data[1..]
    } else {
        data
    };
    body.chunks(len)
        .map(|c| {
            c.iter()
                .filter(|b| b.is_ascii_graphic() || **b == b' ')
                .map(|&b| b as char)
                .collect::<String>()
                .trim()
                .to_string()
        })
        .filter(|s| !s.is_empty())
        .collect()
}

fn texts(link: &mut dyn Link, id: u16, len: usize) -> Result<PerModule<Vec<String>>, ObdError> {
    Ok(did(link, id)?
        .into_iter()
        .map(|(a, data)| (a.from.clone(), a.module(), text_items(&data, len)))
        .collect())
}

/// The VIN each module gives (F802), by its answer ID, in the order they answered: only one of seventeen characters.
pub fn vins(link: &mut dyn Link) -> Result<Vec<(String, String)>, ObdError> {
    Ok(texts(link, 0xF802, 17)?
        .into_iter()
        .filter_map(|(from, _, items)| {
            items
                .into_iter()
                .map(|s| s.replace(' ', ""))
                .find(|s| s.len() == 17)
                .map(|s| (from, s))
        })
        .collect())
}

/// Each module's calibration IDs (F804, sixteen bytes each).
pub fn calibration_ids(link: &mut dyn Link) -> Result<PerModule<Vec<String>>, ObdError> {
    texts(link, 0xF804, 16)
}

/// Each module's name (F80A, twenty bytes).
pub fn ecu_names(link: &mut dyn Link) -> Result<PerModule<Vec<String>>, ObdError> {
    texts(link, 0xF80A, 20)
}

/// Each module's calibration verification numbers (F806, four bytes each), as hex.
pub fn cvns(link: &mut dyn Link) -> Result<Vec<(String, Vec<String>)>, ObdError> {
    Ok(did(link, 0xF806)?
        .into_iter()
        .map(|(a, data)| {
            let body = if data.len() % 4 == 1 {
                &data[1..]
            } else {
                &data[..]
            };
            (
                a.from.clone(),
                body.as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| c.iter().map(|b| format!("{b:02X}")).collect())
                    .collect(),
            )
        })
        .collect())
}

/// One code as service 19 gives it on OBD on UDS.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Code {
    /// SAE J2012's code ("P0171"); for a code in another format than J2012's, its three bytes in hex.
    pub code: String,
    /// The failure type byte (00: none given).
    pub failure_type: u8,
    /// ISO 14229-1's status byte.
    pub status: u8,
}

impl Code {
    /// Confirmed (status bit 3): a stored code, as service 03's.
    pub fn confirmed(&self) -> bool {
        self.status & 0x08 != 0
    }

    /// Pending (status bit 2), as service 07's.
    pub fn pending(&self) -> bool {
        self.status & 0x04 != 0
    }

    /// It asks for the check-engine light (status bit 7, "warning indicator requested").
    pub fn light(&self) -> bool {
        self.status & 0x80 != 0
    }

    /// What is said beside the code: its failure type when it has one.
    pub fn words(&self) -> String {
        if self.failure_type == 0 {
            String::new()
        } else {
            format!("failure type {:02X}", self.failure_type)
        }
    }
}

/// The codes in a service 19 answer from `start` on, each three bytes and a status byte, after `lead` bytes of its
/// own (19 42's severity byte); `format` is the answer's code format (04: SAE J2012's, with a failure type byte).
fn codes_in(body: &[u8], lead: usize, format: u8) -> Vec<Code> {
    body.chunks_exact(lead + 4)
        .map(|r| {
            let c = &r[lead..];
            Code {
                code: if format == 0x04 {
                    j1979::dtc(c[0], c[1])
                } else {
                    format!("{:02X}{:02X}{:02X}", c[0], c[1], c[2])
                },
                failure_type: if format == 0x04 { c[2] } else { 0 },
                status: c[3],
            }
        })
        .collect()
}

/// A module that refused a service 19 read (`7F 19 <code>`): what it is, and the refusal's code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub from: String,
    pub module: &'static str,
    pub code: u8,
}

impl Refusal {
    /// "engine (ECM/PCM) (7E8) refused it: conditions not correct (...)", with the code's meaning (`uds::nrc`).
    pub fn words(&self) -> String {
        format!(
            "{} ({}) refused it: {} ({:02X})",
            self.module,
            self.from,
            crate::uds::nrc(self.code),
            self.code
        )
    }
}

/// What a service 19 read gave: each module's answer as read, and each module that refused it, so a refusal is never
/// taken for "none".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Read<T> {
    pub modules: PerModule<T>,
    pub refused: Vec<Refusal>,
}

/// The modules in `answers` that refused a service 19 request, each once, added to `refused`.
fn refusals_in(answers: &[Answer], refused: &mut Vec<Refusal>) {
    for a in answers {
        if let Some((0x19, code)) = a.refusal() {
            if !refused.iter().any(|r| r.from == a.from) {
                refused.push(Refusal {
                    from: a.from.clone(),
                    module: a.module(),
                    code,
                });
            }
        }
    }
}

/// Each module's stored and pending codes (`19 42 33 0C FF`: pending or confirmed, every severity). The answer is
/// `59 42 33`, the status bits the module supports, the severity bits it supports, the code format, then each code as
/// its severity, three bytes and its status.
pub fn codes(link: &mut dyn Link) -> Result<Read<Vec<Code>>, ObdError> {
    let answers = ask(link, &[0x19, 0x42, EMISSIONS, PENDING_OR_CONFIRMED, 0xFF])?;
    let mut refused = Vec::new();
    refusals_in(&answers, &mut refused);
    let modules = answers
        .iter()
        .filter(|a| a.data.len() >= 6 && a.data[..3] == [0x59, 0x42, EMISSIONS])
        .map(|a| {
            (
                a.from.clone(),
                a.module(),
                codes_in(&a.data[6..], 1, a.data[5]),
            )
        })
        .collect();
    Ok(Read { modules, refused })
}

/// Each module's permanent codes (`19 55 33`): `59 55 33`, the status bits supported, the code format, then each code
/// as three bytes and its status.
pub fn permanent(link: &mut dyn Link) -> Result<Read<Vec<Code>>, ObdError> {
    let answers = ask(link, &[0x19, 0x55, EMISSIONS])?;
    let mut refused = Vec::new();
    refusals_in(&answers, &mut refused);
    let modules = answers
        .iter()
        .filter(|a| a.data.len() >= 5 && a.data[..3] == [0x59, 0x55, EMISSIONS])
        .map(|a| {
            (
                a.from.clone(),
                a.module(),
                codes_in(&a.data[5..], 0, a.data[4]),
            )
        })
        .collect();
    Ok(Read { modules, refused })
}

/// The readiness groups asked, with their names: the spark-ignition engine's monitors, numbered as I remember SAE
/// J1979-2's list (not checked against it). A diesel's own groups are not asked.
pub const GROUPS: &[(u8, &str)] = &[
    (0x01, "misfire"),
    (0x02, "fuel system"),
    (0x03, "comprehensive components"),
    (0x04, "catalyst"),
    (0x05, "heated catalyst"),
    (0x06, "evaporative system"),
    (0x07, "secondary air"),
    (0x09, "oxygen sensor"),
    (0x0A, "oxygen sensor heater"),
    (0x0B, "EGR / VVT"),
];

/// One readiness group of one module: whether every code in it has run its test since the last clear, and this drive
/// cycle (status bits 4 and 6 clear).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub id: u8,
    pub name: &'static str,
    pub complete: bool,
    pub this_cycle: bool,
    /// How many codes the module counts in the group.
    pub codes: usize,
}

/// Each module's readiness, a group at a time (`19 56 33 <group>`, for each of `GROUPS`): `59 56 33`, the status bits
/// supported, the code format, the group, then each code of the group as three bytes and its status. A group a module
/// lists no code in is not one it has, and is left out; a module that refuses a group is listed in `refused` (once).
pub fn readiness(link: &mut dyn Link) -> Result<Read<Vec<Group>>, ObdError> {
    let mut out: PerModule<Vec<Group>> = Vec::new();
    let mut refused = Vec::new();
    for &(id, name) in GROUPS {
        let answers = ask(link, &[0x19, 0x56, EMISSIONS, id])?;
        refusals_in(&answers, &mut refused);
        for a in answers {
            if a.data.len() < 6 || a.data[..3] != [0x59, 0x56, EMISSIONS] || a.data[5] != id {
                continue;
            }
            let codes = codes_in(&a.data[6..], 0, a.data[4]);
            if codes.is_empty() {
                continue;
            }
            let g = Group {
                id,
                name,
                complete: codes.iter().all(|c| c.status & 0x10 == 0),
                this_cycle: codes.iter().all(|c| c.status & 0x40 == 0),
                codes: codes.len(),
            };
            match out.iter_mut().find(|o| o.0 == a.from) {
                Some(o) => o.2.push(g),
                None => out.push((a.from.clone(), a.module(), vec![g])),
            }
        }
    }
    Ok(Read {
        modules: out,
        refused,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::Elm;
    use crate::sim::SimCar;

    /// Every request a link is asked to send, kept, around the simulated vehicle's link.
    struct Watched {
        inner: Elm,
        sent: Vec<Vec<u8>>,
    }

    impl Link for Watched {
        fn request(&mut self, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
            self.sent.push(data.to_vec());
            self.inner.request(data)
        }
        fn request_to(&mut self, tx: u32, rx: u32, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
            self.sent.push(data.to_vec());
            self.inner.request_to(tx, rx, data)
        }
        fn protocol(&self) -> crate::elm::Protocol {
            self.inner.protocol()
        }
        fn adapter(&self) -> String {
            self.inner.adapter()
        }
        fn voltage(&mut self) -> Option<f64> {
            None
        }
        fn obd_on_uds(&self) -> bool {
            Link::obd_on_uds(&self.inner)
        }
    }

    fn on_uds() -> Watched {
        let inner = Elm::connect_or_uds(Box::new(SimCar::on_uds_obd())).unwrap();
        Watched {
            inner,
            sent: Vec::new(),
        }
    }

    /// ICA-188: the simulated vehicle on OBD over UDS is read as J1979-2 has it: its live values through `j1979::pid`'s
    /// formulas, the VIN and the modules' information, stored, pending and permanent codes with their failure types, and
    /// readiness by group; and every request sent was a read by both read-only checks.
    #[test]
    fn a_vehicle_on_obd_over_uds_is_read_and_sent_only_reads() {
        let mut link = on_uds();
        assert!(link.obd_on_uds());
        let sup = supported(&mut link).unwrap();
        assert_eq!(sup[0].0, "7E8");
        assert!(sup[0].2.contains(&0x0C) && sup[0].2.contains(&0x05));
        let live = read_many(&mut link, &[0x0C, 0x05, 0xFE]).unwrap();
        assert_eq!(live.len(), 2, "an unknown PID is not asked");
        assert_eq!(live[1].1[0].value, 88.0, "coolant, A - 40");
        assert!(live[0].1[0].value > 500.0, "engine speed, (256A + B) / 4");
        assert_eq!(
            vins(&mut link).unwrap(),
            [("7E8".to_string(), crate::sim::VIN.to_string())],
            "F802"
        );
        // and through `j1979::vin`, which everything kept by VIN asks
        assert_eq!(
            j1979::vin(&mut link).unwrap().as_deref(),
            Some(crate::sim::VIN)
        );
        assert_eq!(
            calibration_ids(&mut link).unwrap()[0].2,
            ["ICARUS-SIM-CAL01"]
        );
        assert_eq!(cvns(&mut link).unwrap()[0].1, ["1CA50F3E"]);
        assert_eq!(ecu_names(&mut link).unwrap()[0].2, ["ECM-EngineControl"]);
        let c = codes(&mut link).unwrap();
        assert!(c.refused.is_empty());
        let engine = &c.modules.iter().find(|m| m.0 == "7E8").unwrap().2;
        let stored: Vec<_> = engine.iter().filter(|c| c.confirmed()).collect();
        let pending: Vec<_> = engine
            .iter()
            .filter(|c| c.pending() && !c.confirmed())
            .collect();
        assert_eq!(
            (stored[0].code.as_str(), stored[0].light()),
            ("P0171", true)
        );
        assert_eq!(
            (pending[0].code.as_str(), pending[0].words().as_str()),
            ("P0128", "failure type 1C")
        );
        assert_eq!(permanent(&mut link).unwrap().modules[0].2[0].code, "P0171");
        let r = readiness(&mut link).unwrap();
        let groups = &r.modules.iter().find(|m| m.0 == "7E8").unwrap().2;
        let g = |name: &str| groups.iter().find(|g| g.name == name).unwrap();
        assert!(g("misfire").complete && g("oxygen sensor").complete);
        assert!(!g("catalyst").complete && !g("catalyst").this_cycle);
        assert!(!g("evaporative system").complete && !g("evaporative system").this_cycle);
        assert!(groups.iter().all(|g| g.name != "secondary air"));
        assert!(!link.sent.is_empty());
        for req in &link.sent {
            assert!(
                crate::uds::check_read_only(req).is_ok() && !crate::lock::changes_vehicle(req),
                "{req:02X?}"
            );
            assert!(matches!(req[0], 0x22 | 0x19), "{req:02X?}");
        }
    }

    /// A link whose modules answer every request with what `answers` gives for it.
    struct Canned(fn(&[u8]) -> Vec<Answer>);

    impl Link for Canned {
        fn request(&mut self, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
            match (self.0)(data) {
                a if a.is_empty() => Err(ObdError::NoData),
                a => Ok(a),
            }
        }
        fn request_to(&mut self, _: u32, _: u32, _: &[u8]) -> Result<Vec<Answer>, ObdError> {
            Err(ObdError::NoData)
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

    /// ICA-188 review: a module that refuses a code or readiness read (`7F 19 22`, conditions not correct) is listed
    /// as refusing, once, beside the modules that answered, never dropped as if it had no codes.
    #[test]
    fn a_module_that_refuses_a_read_is_said_not_dropped() {
        let mut link = Canned(|req| {
            let a = |from: &str, data: &[u8]| Answer {
                from: from.into(),
                data: data.to_vec(),
            };
            match req {
                [0x19, 0x42, ..] => vec![
                    a("7E8", &[0x59, 0x42, 0x33, 0xFF, 0xE0, 0x04]),
                    a("7E9", &[0x7F, 0x19, 0x22]),
                ],
                [0x19, 0x55, ..] => vec![a("7E9", &[0x7F, 0x19, 0x22])],
                [0x19, 0x56, ..] => vec![a("7E9", &[0x7F, 0x19, 0x22])],
                _ => vec![],
            }
        });
        let c = codes(&mut link).unwrap();
        assert_eq!(c.modules.len(), 1);
        assert!(c.modules[0].2.is_empty());
        assert_eq!(
            c.refused,
            [Refusal {
                from: "7E9".into(),
                module: "transmission (TCM)",
                code: 0x22
            }]
        );
        assert!(
            c.refused[0]
                .words()
                .starts_with("transmission (TCM) (7E9) refused it: conditions not correct"),
            "{}",
            c.refused[0].words()
        );
        assert_eq!(permanent(&mut link).unwrap().refused.len(), 1);
        let r = readiness(&mut link).unwrap();
        assert!(r.modules.is_empty());
        assert_eq!(
            r.refused.len(),
            1,
            "one refusal a module, however many groups"
        );
    }

    /// A request that is not a read never leaves `ask`, whatever asks it: a clear (14) and a routine (31) are refused
    /// with nothing sent.
    #[test]
    fn ask_sends_only_reads() {
        let mut link = on_uds();
        for req in [
            &[0x14, 0xFF, 0xFF, 0x33][..],
            &[0x31, 0x01, 0xFF, 0x00],
            &[0x04],
        ] {
            assert!(ask(&mut link, req).is_err(), "{req:02X?}");
        }
        assert!(link.sent.is_empty());
    }

    /// The code layouts: a J2012 code with its failure type, one in another format kept as its bytes, a short record
    /// left out; a count byte before F8xx text taken off only where the length says it is there.
    #[test]
    fn codes_and_text_items_are_split_by_their_layouts() {
        let c = codes_in(&[0x01, 0x71, 0x00, 0xAF, 0x05, 0x00], 0, 0x04);
        assert_eq!(
            c,
            [Code {
                code: "P0171".into(),
                failure_type: 0,
                status: 0xAF
            }]
        );
        assert_eq!(
            codes_in(&[0x40, 0x12, 0x34, 0x56, 0x08], 1, 0x01)[0].code,
            "123456"
        );
        assert_eq!(
            text_items(b"\x01ABCDEFGHIJKLMNOPQ", 17),
            ["ABCDEFGHIJKLMNOPQ"]
        );
        assert_eq!(text_items(b"ABCDEFGHIJKLMNOPQ", 17), ["ABCDEFGHIJKLMNOPQ"]);
    }
}
