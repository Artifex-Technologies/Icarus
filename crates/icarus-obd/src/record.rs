//! What each vehicle answered (ICA-70, PLAN_LEARN_VEHICLES): every request Icarus sent to one module and what came back,
//! data, a refusal with its reason, or silence, kept per vehicle so a later connection (and jev, later) can learn from it.
//! What a vehicle refuses, and why, is data too.
//!
//! Kept in the vehicle's garage folder (`record.json`; the simulated vehicle's in Icarus's state folder), never in the
//! repository: VINs and what real vehicles answered stay out of it. One entry per module and request, with how often it was
//! asked, when first and last, and the adapter and protocol of the last time.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// What a module did with a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Got {
    /// An answer with this many bytes.
    Data(usize),
    /// A refusal (7F) with this reason code.
    Refused(u8),
    /// No answer.
    Silent,
}

/// One request to one module and what it brought back (`Elm::take_outcomes`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub tx: u32,
    /// The address byte in front of each frame, for a module behind a gateway (Toyota's 750).
    pub ext: Option<u8>,
    pub request: Vec<u8>,
    pub got: Got,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Entry {
    /// "7E0", or "750/2A" behind a gateway.
    pub module: String,
    /// The request's bytes in hex ("22F190").
    pub request: String,
    /// "data", "refused" or "silent".
    pub got: String,
    /// A refusal's code and its reason in words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// An answer's length.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<usize>,
    pub count: u32,
    /// Seconds since 1970, the first and the last time.
    pub first: u64,
    pub last: u64,
    pub adapter: String,
    pub protocol: String,
}

#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Record {
    /// By "MODULE REQUEST".
    pub requests: BTreeMap<String, Entry>,
}

fn id_text(id: u32) -> String {
    if id > 0x7FF {
        format!("{id:08X}")
    } else {
        format!("{id:03X}")
    }
}

impl Record {
    /// Takes in what one connection learned (`adapter`, `protocol` as said, `now` in seconds since 1970).
    pub fn add(&mut self, outcomes: &[Outcome], adapter: &str, protocol: &str, now: u64) {
        for o in outcomes {
            let module = match o.ext {
                Some(a) => format!("{}/{a:02X}", id_text(o.tx)),
                None => id_text(o.tx),
            };
            let request: String = o.request.iter().map(|b| format!("{b:02X}")).collect();
            let e = self
                .requests
                .entry(format!("{module} {request}"))
                .or_insert_with(|| Entry {
                    module,
                    request,
                    first: now,
                    ..Default::default()
                });
            let (got, code, reason, bytes) = match o.got {
                Got::Data(n) => ("data", None, None, Some(n)),
                Got::Refused(c) => (
                    "refused",
                    Some(c),
                    Some(crate::uds::nrc(c).to_string()),
                    None,
                ),
                Got::Silent => ("silent", None, None, None),
            };
            e.got = got.into();
            e.code = code;
            e.reason = reason;
            e.bytes = bytes;
            e.count += 1;
            e.last = now;
            e.adapter = adapter.into();
            e.protocol = protocol.into();
        }
    }

    /// A module's entries, by request.
    pub fn module(&self, module: &str) -> Vec<&Entry> {
        self.requests
            .values()
            .filter(|e| e.module == module)
            .collect()
    }
}

/// A read service: one whose lasting refusal may stand in for asking again (UDS 22 and 19, KWP2000 21, 1A and 18). Never a
/// session change, security access, a test, clearing or anything that writes.
pub fn is_read(request: &[u8]) -> bool {
    matches!(request.first(), Some(0x22 | 0x19 | 0x21 | 0x1A | 0x18))
}

/// A refusal that lasts (ICA-71): the service is not supported (11), the sub-function is not (12), or the identifier does
/// not exist here (31). Busy (21), conditions not correct (22) and response pending (78) are asked again; security (33, 35)
/// is never worked around.
pub fn lasting(code: u8) -> bool {
    matches!(code, 0x11 | 0x12 | 0x31)
}

/// A request as the record keys it: (request ID, address byte, request).
pub type Asked = (u32, Option<u8>, Vec<u8>);

impl Record {
    /// The reads this vehicle refused for good, with the refusal's code.
    pub fn refused_for_good(&self) -> Vec<(Asked, u8)> {
        let mut out = Vec::new();
        for e in self.requests.values() {
            let Some(code) = e.code.filter(|c| e.got == "refused" && lasting(*c)) else {
                continue;
            };
            let (id, ext) = match e.module.split_once('/') {
                Some((i, a)) => (i, u8::from_str_radix(a, 16).ok()),
                None => (e.module.as_str(), None),
            };
            let Ok(tx) = u32::from_str_radix(id, 16) else {
                continue;
            };
            let req: Vec<u8> = (0..e.request.len() / 2)
                .filter_map(|i| u8::from_str_radix(&e.request[2 * i..2 * i + 2], 16).ok())
                .collect();
            if req.len() * 2 == e.request.len() && is_read(&req) {
                out.push(((tx, ext, req), code));
            }
        }
        out
    }
}

/// Where `vin`'s record is kept: its garage folder (made when missing), or the state folder for the simulated vehicle.
/// A replayed capture has none (what one capture answered says nothing about the next one played), and neither has a
/// VIN that names no vehicle (`garage::storable`: every blank bench ECU would share it).
pub fn path(vin: &str) -> Result<PathBuf, String> {
    // it makes the folder: not for a guest's vehicle, nor the simulated one's in the state folder (ICA-172)
    crate::guest::writes("the vehicle's record")?;
    if crate::replay::vin_is_masked(vin) {
        return Err("a replayed capture has no record (its VIN is masked)".into());
    }
    if vin != crate::sim::VIN && !crate::garage::storable(vin) {
        return Err("a blank VIN, or one that is not a VIN, has no record".into());
    }
    let dir = if vin == crate::sim::VIN {
        crate::audit::path()
            .and_then(|p| p.parent().map(|d| d.join("sim")))
            .ok_or("no state folder")?
    } else {
        crate::garage::ensure(vin)
            .map_err(|e| format!("the vehicle's folder could not be made: {e}"))?
    };
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(dir.join("record.json"))
}

/// The record in `file` (empty when there is none or it does not read).
pub fn load_in(file: &Path) -> Record {
    std::fs::read(file)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Adds `outcomes` to the record in `file` (through a file beside it, renamed over, so a stop halfway leaves the old one).
pub fn merge_in(
    file: &Path,
    outcomes: &[Outcome],
    adapter: &str,
    protocol: &str,
    now: u64,
) -> Result<(), String> {
    if outcomes.is_empty() {
        return Ok(());
    }
    crate::guest::writes("the vehicle's record")?;
    let mut r = load_in(file);
    r.add(outcomes, adapter, protocol, now);
    let text = serde_json::to_string_pretty(&r).map_err(|e| e.to_string())?;
    let tmp = file.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, file).map_err(|e| format!("{}: {e}", file.display()))
}

/// Adds `outcomes` to `vin`'s record.
pub fn merge(vin: &str, outcomes: &[Outcome], adapter: &str, protocol: &str) -> Result<(), String> {
    // what a guest's modules answered is not kept (ICA-172): nothing to say every few seconds; nor a replayed capture's,
    // nor those of a VIN that names no vehicle
    if crate::guest::on() || (vin != crate::sim::VIN && !crate::garage::storable(vin)) {
        return Ok(());
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    merge_in(&path(vin)?, outcomes, adapter, protocol, now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::Elm;
    use crate::link::Link;

    /// ICA-71: the simulated vehicle connected twice: the second identity read sends fewer requests (the identifiers it
    /// refused for good are not asked again) and gives the same values and the same notes; a security refusal or a busy one
    /// would be asked again.
    #[test]
    fn a_second_connection_asks_less_and_learns_the_same() {
        let mut first = Elm::connect(Box::new(crate::sim::SimCar::new())).unwrap();
        first.take_sent();
        let one = crate::uds::module_identity_notes(&mut first, 0x7E0, 0x7E8).unwrap();
        let asked_first = first.take_sent().len();
        let mut r = Record::default();
        r.add(&first.take_outcomes(), "sim", "CAN", 1);
        let mut second = Elm::connect(Box::new(crate::sim::SimCar::new())).unwrap();
        second.remember(&r);
        second.take_sent();
        let two = crate::uds::module_identity_notes(&mut second, 0x7E0, 0x7E8).unwrap();
        let asked_second = second.take_sent().len();
        assert_eq!(one, two, "the same values and notes");
        assert!(
            asked_second < asked_first && second.spared > 0,
            "{asked_second} < {asked_first}, {} spared",
            second.spared
        );
        // only lasting refusals of reads: busy, conditions and security are asked again, and nothing that is not a read
        assert!(
            lasting(0x31)
                && lasting(0x11)
                && !lasting(0x21)
                && !lasting(0x22)
                && !lasting(0x33)
                && !lasting(0x78)
        );
        assert!(
            is_read(&[0x22, 0xF1, 0x90])
                && !is_read(&[0x2F, 0x01, 0x00])
                && !is_read(&[0x10, 0x03])
                && !is_read(&[0x27, 0x01])
        );
    }

    /// ICA-70: a scan of the simulated vehicle's engine module leaves each request with its outcome in the record: the
    /// values it gave, the ones it refused with the reason, and a module behind the gateway by its address byte; a second
    /// connection adds to the counts.
    #[test]
    fn each_request_is_kept_with_what_came_back() {
        let mut elm = Elm::connect(Box::new(crate::sim::SimCar::new())).unwrap();
        crate::uds::module_identity_notes(&mut elm, 0x7E0, 0x7E8).unwrap();
        crate::uds::at(&mut elm, Some(0x2A), |l| {
            l.request_to(0x750, 0x758, &[0x21, 0x04]).map(|_| ())
        })
        .unwrap();
        let out = elm.take_outcomes();
        assert!(!out.is_empty());
        assert!(elm.take_outcomes().is_empty(), "taken once");
        let file = std::env::temp_dir().join(format!("icarus-record-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&file);
        let adapter = Link::adapter(&elm);
        merge_in(&file, &out, &adapter, "ISO 15765-4 CAN", 1_800_000_000).unwrap();
        let r = load_in(&file);
        let engine = r.module("7E0");
        let vin = engine
            .iter()
            .find(|e| e.request == "22F190")
            .expect("the VIN read");
        assert_eq!((vin.got.as_str(), vin.count), ("data", 1));
        let refused: Vec<&&Entry> = engine.iter().filter(|e| e.got == "refused").collect();
        assert!(!refused.is_empty(), "{engine:?}");
        assert!(
            refused
                .iter()
                .all(|e| e.code.is_some() && e.reason.as_deref().is_some_and(|r| !r.is_empty())),
            "each refusal with its reason"
        );
        assert!(
            r.requests.contains_key("750/2A 2104"),
            "behind the gateway: {:?}",
            r.requests.keys().collect::<Vec<_>>()
        );
        // a second connection: the same keys, counted twice, the first time kept
        merge_in(&file, &out, &adapter, "ISO 15765-4 CAN", 1_800_000_100).unwrap();
        let again = load_in(&file);
        let e = &again.requests["7E0 22F190"];
        assert_eq!(
            (e.count, e.first, e.last),
            (2, 1_800_000_000, 1_800_000_100)
        );
        assert_eq!(again.requests.len(), r.requests.len());
        let _ = std::fs::remove_file(&file);
    }
}
