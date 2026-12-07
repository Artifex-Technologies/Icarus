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
    /// For an answer to an identity read, a checksum of it (`identity_sum`): another one than the record kept means the
    /// module was reflashed or replaced (ICA-229).
    pub sum: Option<u64>,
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
    /// An identity read's last answer as a checksum (`identity_sum`, 16 hex digits), never the value itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sum: Option<String>,
    /// How many reads in a row it answered otherwise than the read before (`sum_changes`): 2 or more, a value that
    /// changes by itself.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub sum_changes: u8,
    /// The module changed since this refusal (its calibration or its identity, ICA-229): the read is asked again
    /// before it is spared.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub module_changed: bool,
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
    /// The protocol number (`ATDPN`'s) the adapter was on when the vehicle last answered (ICA-171): the next connection
    /// tries it first (`hint`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_protocol: Option<u8>,
}

/// The protocol number a protocol's description names (`Protocol::describe`, which sessions give `merge`), if it is one
/// of the ELM327's numbered protocols.
pub fn protocol_number(described: &str) -> Option<u8> {
    (1..=9).find(|n| crate::elm::Protocol::from_number(*n).describe() == described)
}

fn is_zero(n: &u8) -> bool {
    *n == 0
}

fn id_text(id: u32) -> String {
    if id > 0x7FF {
        format!("{id:08X}")
    } else {
        format!("{id:03X}")
    }
}

/// A module as the record names it: "7E0", or "750/2A" behind a gateway.
pub fn module_name(tx: u32, ext: Option<u8>) -> String {
    match ext {
        Some(a) => format!("{}/{a:02X}", id_text(tx)),
        None => id_text(tx),
    }
}

/// The identity reads whose answer is kept as a checksum: UDS's identification values (`uds::IDENTITY`: part, software
/// and hardware numbers, the supplier, the system name) but the VIN, which tells nothing of the module. A reflash
/// changes the software's, a swap the part's and hardware's. Only an answer that echoes the identifier asked (`62 hi
/// lo ...`) is summed: a late answer to the identifier before is not this one's.
pub fn identity_sum(request: &[u8], answer: &[u8]) -> Option<u64> {
    let [0x22, hi, lo] = request else {
        return None;
    };
    let did = u16::from_be_bytes([*hi, *lo]);
    if did == 0xF190 || !crate::uds::IDENTITY.iter().any(|(d, _)| *d == did) {
        return None;
    }
    if answer.get(..3) != Some(&[0x62, *hi, *lo][..]) {
        return None;
    }
    // FNV-1a, 64 bits: enough to tell one answer from another, and no value kept
    Some(answer.iter().fold(0xCBF2_9CE4_8422_2325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01B3)
    }))
}

/// How many reads in a row an identity value has now answered otherwise than the read before, given the checksum kept
/// (`was`: the sum and this count) and the one just read. 1 is a change, which asks the module's refusals again; 2 or
/// more is a value that changes by itself (a counter, a time stamp), whose changes say nothing of the module and are
/// left alone until it reads the same twice in a row.
pub fn sum_changes(was: Option<(u64, u8)>, now: u64) -> u8 {
    match was {
        Some((s, n)) if s != now => n.saturating_add(1),
        _ => 0,
    }
}

impl Record {
    /// What this record says of the vehicle's protocol, for the next connection (`Elm::connect_hinted`).
    pub fn hint(&self) -> crate::elm::ProtocolHint {
        match self.last_protocol {
            Some(n) => crate::elm::ProtocolHint::remembered(n),
            None => crate::elm::ProtocolHint::default(),
        }
    }

    /// Takes in what one connection learned (`adapter`, `protocol` as said, `now` in seconds since 1970). An identity
    /// read answered otherwise than the record last saw (`sum`) means the module changed: its refusals that this
    /// connection did not ask again are marked so (`changed`), and asked again next time.
    pub fn add(&mut self, outcomes: &[Outcome], adapter: &str, protocol: &str, now: u64) {
        // the protocol that answered, when a session names it as the adapter's protocol does
        // only when a vehicle answered something (data, or a refusal, which is an answer) on it
        let answered = outcomes
            .iter()
            .any(|o| matches!(o.got, Got::Data(_) | Got::Refused(_)));
        if let Some(n) = protocol_number(protocol).filter(|_| answered) {
            self.last_protocol = Some(n);
        }
        let mut asked = std::collections::BTreeSet::new();
        let mut changed = std::collections::BTreeSet::new();
        for o in outcomes {
            let module = module_name(o.tx, o.ext);
            let request: String = o.request.iter().map(|b| format!("{b:02X}")).collect();
            let key = format!("{module} {request}");
            asked.insert(key.clone());
            let e = self.requests.entry(key).or_insert_with(|| Entry {
                module: module.clone(),
                request,
                first: now,
                ..Default::default()
            });
            if let (Got::Data(_), Some(sum)) = (&o.got, o.sum) {
                let was = e
                    .sum
                    .as_deref()
                    .and_then(|s| u64::from_str_radix(s, 16).ok())
                    .map(|s| (s, e.sum_changes));
                e.sum_changes = sum_changes(was, sum);
                if e.sum_changes == 1 {
                    changed.insert(module);
                }
                e.sum = Some(format!("{sum:016X}"));
            }
            e.module_changed = false;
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
        for module in changed {
            self.mark_changed(&module, &asked);
        }
    }

    /// Marks the lasting refusals of reads of `module` (`module_name`) but those in `asked` as from before the module
    /// changed; how many.
    fn mark_changed(&mut self, module: &str, asked: &std::collections::BTreeSet<String>) -> usize {
        let mut n = 0;
        for (k, e) in self.requests.iter_mut() {
            let lasting = e.got == "refused" && e.code.is_some_and(lasting);
            if e.module == module && lasting && !e.module_changed && !asked.contains(k) {
                e.module_changed = true;
                n += 1;
            }
        }
        n
    }

    /// The module at `tx` (behind a gateway, `ext`) changed (`calibration` saw another calibration): what it refused
    /// for good is asked again before it is spared. How many reads that was.
    pub fn ask_again(&mut self, tx: u32, ext: Option<u8>) -> usize {
        self.mark_changed(&module_name(tx, ext), &Default::default())
    }

    /// The identity reads' checksums as kept (`identity_sum`), each with its `sum_changes`, by request.
    pub fn sums(&self) -> Vec<(Asked, (u64, u8))> {
        self.requests
            .values()
            .filter_map(|e| {
                let sum = u64::from_str_radix(e.sum.as_deref()?, 16).ok()?;
                Some((asked(e)?, (sum, e.sum_changes)))
            })
            .collect()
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

/// An entry's request as the record keys it, when its module and bytes read back.
fn asked(e: &Entry) -> Option<Asked> {
    let (id, ext) = match e.module.split_once('/') {
        Some((i, a)) => (i, Some(u8::from_str_radix(a, 16).ok()?)),
        None => (e.module.as_str(), None),
    };
    let tx = u32::from_str_radix(id, 16).ok()?;
    let req: Vec<u8> = (0..e.request.len() / 2)
        .filter_map(|i| u8::from_str_radix(&e.request[2 * i..2 * i + 2], 16).ok())
        .collect();
    (req.len() * 2 == e.request.len()).then_some((tx, ext, req))
}

impl Record {
    /// The reads this vehicle refused for good, with the refusal's code; not those of a module that changed since
    /// (`module_changed`).
    pub fn refused_for_good(&self) -> Vec<(Asked, u8)> {
        let mut out = Vec::new();
        for e in self.requests.values().filter(|e| !e.module_changed) {
            let Some(code) = e.code.filter(|c| e.got == "refused" && lasting(*c)) else {
                continue;
            };
            if let Some(a) = asked(e).filter(|a| is_read(&a.2)) {
                out.push((a, code));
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
    if crate::bench::on() {
        return Err("a bench session (--bench) keeps no vehicle's record".into());
    }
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
    save_in(file, &r)
}

/// Writes `r` to `file` through a file beside it, renamed over.
fn save_in(file: &Path, r: &Record) -> Result<(), String> {
    let text = serde_json::to_string_pretty(r).map_err(|e| e.to_string())?;
    let tmp = file.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, file).map_err(|e| format!("{}: {e}", file.display()))
}

/// Whether `vin`'s record is kept at all: not for a guest's vehicle (ICA-172), a replayed capture, a VIN that names
/// no vehicle, or in a bench session (ICA-194); quietly, since it is asked at every connect.
fn kept_for(vin: &str) -> bool {
    !crate::guest::on() && crate::garage::keeps(vin)
}

/// Adds `outcomes` to `vin`'s record.
pub fn merge(vin: &str, outcomes: &[Outcome], adapter: &str, protocol: &str) -> Result<(), String> {
    // what a guest's modules answered is not kept: nothing to say every few seconds
    if !kept_for(vin) {
        return Ok(());
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    merge_in(&path(vin)?, outcomes, adapter, protocol, now)?;
    // the vehicle a next connection is most likely to meet again (ICA-171), named only when a vehicle answered on this
    // connection (data or a refusal): a failed or silent one moves nothing. A pointer that cannot be written costs only the hint.
    if outcomes
        .iter()
        .any(|o| matches!(o.got, Got::Data(_) | Got::Refused(_)))
    {
        let _ = note_last_used(vin);
    }
    Ok(())
}

/// The small pointer to the last-used vehicle (ICA-171): `.last-vehicle.json` at the top of the vehicle library (the
/// garage folder, where VINs are kept). The garage record is keyed by VIN, which is not known before the adapter connects,
/// so the next connection takes its protocol hint from the vehicle named here. It holds a VIN whole, so it stays in the
/// garage on this computer, never in the repository and never printed.
///
/// Where tests run (`cargo test`, or a build with the `test-home` feature) there is none unless a test names one (a test's
/// own file, `POINTER`), so tests running side by side never leak a vehicle into each other's connections.
pub fn last_used_path() -> Option<PathBuf> {
    #[cfg(test)]
    {
        POINTER.with(|p| p.borrow().clone())
    }
    #[cfg(not(test))]
    {
        if crate::test_home_active() {
            return None;
        }
        crate::env("HOME")?;
        Some(crate::garage::library().join(".last-vehicle.json"))
    }
}

#[cfg(test)]
thread_local! {
    /// The pointer file a test uses in place of the state folder's.
    static POINTER: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Names `vin` as the last-used vehicle, when its record is kept at all (`kept_for`'s rule).
pub fn note_last_used(vin: &str) -> Result<(), String> {
    // the simulated vehicle is nobody's: it never becomes the vehicle a real adapter's first connection is hinted by
    if !kept_for(vin) || crate::garage::no_vehicle(vin) {
        return Ok(());
    }
    let file = last_used_path().ok_or("no state folder")?;
    note_last_used_in(&file, vin)
}

fn note_last_used_in(file: &Path, vin: &str) -> Result<(), String> {
    crate::guest::writes("the last-used vehicle")?;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let text = serde_json::json!({ "vin": vin }).to_string();
    let tmp = file.with_extension("json.tmp");
    std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, file).map_err(|e| format!("{}: {e}", file.display()))
}

/// What the last-used vehicle's record says of its protocol (`Record::hint`), for the connection about to be made. With
/// no pointer, no record, a guest or bench session, or a vehicle whose record is not kept, the default: the automatic
/// search alone, as every connection made before.
pub fn last_used_hint() -> crate::elm::ProtocolHint {
    match last_used_path() {
        Some(file) => hint_from(&file),
        None => Default::default(),
    }
}

/// What of a last-used vehicle's hint may steer the connection to whatever vehicle is plugged in next: that vehicle may
/// not be the one the record is of. So only a 500 kbit/s CAN protocol (6, 7) is tried first, and it falls back to the
/// automatic search as before; never an older protocol (a K-line or J1850 try on a CAN vehicle's pin 7), never the older
/// protocols' one-by-one tries, never a 250 kbit/s one (a wrong-rate transmission, ICA-107). A record's own full hint
/// (`Record::hint`) is for a connection known to be to that vehicle.
fn pointer_hint(h: crate::elm::ProtocolHint) -> crate::elm::ProtocolHint {
    crate::elm::ProtocolHint {
        last: h.last.filter(|n| matches!(n, 6 | 7)),
        allowed: Vec::new(),
    }
}

fn hint_from(pointer: &Path) -> crate::elm::ProtocolHint {
    let vin = std::fs::read(pointer)
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v.get("vin")?.as_str().map(str::to_string));
    match vin {
        Some(vin) if kept_for(&vin) && !crate::garage::no_vehicle(&vin) => path(&vin)
            .map(|f| pointer_hint(load_in(&f).hint()))
            .unwrap_or_default(),
        _ => Default::default(),
    }
}

/// The modules at `places` (request ID, address byte) changed (ICA-229: another calibration): in `vin`'s record, what
/// each refused for good is to be asked again (`Record::ask_again`). How many reads that was; nothing is written when
/// none, or when the record is not kept (`merge`'s rule).
pub fn ask_again(vin: &str, places: &[(u32, Option<u8>)]) -> Result<usize, String> {
    if !kept_for(vin) {
        return Ok(0);
    }
    let file = path(vin)?;
    let mut r = load_in(&file);
    let n = places.iter().map(|(tx, ext)| r.ask_again(*tx, *ext)).sum();
    if n > 0 {
        save_in(&file, &r)?;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::Elm;
    use crate::link::Link;

    fn protocol_log(sent: &std::sync::Mutex<Vec<String>>) -> Vec<String> {
        sent.lock()
            .unwrap()
            .iter()
            .map(|c| c.trim().to_string())
            .filter(|c| c.starts_with("ATSP") || c.starts_with("ATTP") || c == "ATPC")
            .collect()
    }

    /// A made-up vehicle for the pointer tests, its record and the pointer in a folder of their own.
    const MADE_UP: &str = "ZZFICARUSLASTUS01";
    /// A second one, for the test that runs beside it.
    const OTHER_MADE_UP: &str = "ZZFICARUSLASTUS02";

    fn answered() -> Outcome {
        Outcome {
            tx: 0x7E0,
            ext: None,
            request: vec![0x01, 0x00],
            got: Got::Data(6),
            sum: None,
        }
    }

    /// ICA-171: the last-used pointer names the vehicle a connection takes its hint from. With none, or one naming a
    /// vehicle with no record, the hint is the default and a connection is the automatic search alone, as before; the
    /// simulated vehicle connected again starts with the protocol that answered the first time.
    #[test]
    fn a_connection_starts_with_the_last_used_vehicles_protocol() {
        use crate::sim::recording::Recorder;
        let dir = crate::TestDir::new("last-used");
        let pointer = dir.path().join("last-vehicle.json");
        // no pointer: the default hint, and today's connection (ATSP0 alone)
        assert_eq!(hint_from(&pointer), Default::default());
        let (port, sent) = Recorder::new(crate::sim::SimCar::new());
        let first = Elm::connect_hinted(Box::new(port), &hint_from(&pointer)).unwrap();
        assert_eq!(protocol_log(&sent), ["ATSP0"]);
        // the pointer names a vehicle whose record holds nothing yet: still the default
        let file = path(MADE_UP).unwrap();
        let _ = std::fs::remove_file(&file);
        note_last_used_in(&pointer, MADE_UP).unwrap();
        assert_eq!(hint_from(&pointer), Default::default());
        // what the first connection learned goes into the record, as `merge` does
        merge_in(&file, &[answered()], "sim", first.protocol.describe(), 1).unwrap();
        let hint = hint_from(&pointer);
        assert_eq!(hint.last, Some(6));
        assert!(hint.allowed.is_empty());
        // the second connection: the remembered protocol first, no search
        let (port, sent) = Recorder::new(crate::sim::SimCar::new());
        Elm::connect_hinted(Box::new(port), &hint).unwrap();
        assert_eq!(protocol_log(&sent), ["ATTP6"]);
        // through the one entry the window and the command open adapters by
        POINTER.with(|p| *p.borrow_mut() = Some(pointer.clone()));
        assert_eq!(last_used_hint(), hint);
        let target = crate::port::Target::parse("sim").unwrap();
        assert!(crate::elm::connect_target_as(&target, crate::elm::Search::ObdIi).is_ok());
        POINTER.with(|p| *p.borrow_mut() = None);
        assert_eq!(last_used_hint(), Default::default());
        let _ = std::fs::remove_file(&file);
    }

    /// ICA-171: what the pointer lets steer another vehicle's connection is a 500 kbit/s CAN protocol and nothing else; the
    /// pointer is moved only by a connection a vehicle answered on, and never to the simulated vehicle.
    #[test]
    fn the_pointer_hints_only_a_500_kbit_protocol_and_moves_only_on_an_answer() {
        let dir = crate::TestDir::new("last-used-bounds");
        let pointer = dir.path().join("last-vehicle.json");
        let file = path(OTHER_MADE_UP).unwrap();
        for (n, kept) in [
            (1u8, None),
            (4, None),
            (8, None),
            (9, None),
            (6, Some(6)),
            (7, Some(7)),
        ] {
            let _ = std::fs::remove_file(&file);
            note_last_used_in(&pointer, OTHER_MADE_UP).unwrap();
            save_in(
                &file,
                &Record {
                    last_protocol: Some(n),
                    ..Default::default()
                },
            )
            .unwrap();
            assert_eq!(hint_from(&pointer).last, kept, "protocol {n}");
            assert!(hint_from(&pointer).allowed.is_empty(), "protocol {n}");
        }
        let _ = std::fs::remove_file(&file);
        // a silent connection (every request timed out) does not name the vehicle; an answered one does
        POINTER.with(|p| *p.borrow_mut() = Some(pointer.clone()));
        let _ = std::fs::remove_file(&pointer);
        let silent = Outcome {
            got: Got::Silent,
            ..answered()
        };
        merge(OTHER_MADE_UP, &[silent], "sim", "CAN").unwrap();
        assert!(!pointer.exists());
        merge(
            OTHER_MADE_UP,
            &[answered()],
            "sim",
            crate::elm::Protocol::Can11At500.describe(),
        )
        .unwrap();
        assert!(pointer.exists());
        // the simulated vehicle is kept a record but is never the one a connection is hinted by
        let _ = std::fs::remove_file(&pointer);
        merge(
            crate::sim::VIN,
            &[answered()],
            "sim",
            crate::elm::Protocol::Can11At500.describe(),
        )
        .unwrap();
        assert!(!pointer.exists());
        POINTER.with(|p| *p.borrow_mut() = None);
        let _ = std::fs::remove_file(&file);
    }

    /// ICA-171: a vehicle whose record says CAN, 11-bit, 500 kbit/s (the Tacoma's) is, when it does not answer, tried on
    /// the automatic search and nothing else: never ATSP8 or ATSP9 (a wrong rate, ICA-107), never a K-line or J1850
    /// protocol (pin 7 is SIL). A pre-CAN vehicle's record lets the older protocols be tried, and finds a vehicle the
    /// search misses.
    #[test]
    fn a_record_that_says_can_never_lets_another_rate_or_the_k_line_be_tried() {
        use crate::sim::recording::Recorder;
        let can = Record {
            last_protocol: protocol_number(crate::elm::Protocol::Can11At500.describe()),
            ..Default::default()
        };
        assert_eq!(can.last_protocol, Some(6));
        let (port, sent) = Recorder::new(crate::sim::SimCar::pre_can_hidden_from_search(4));
        let err = Elm::connect_hinted(Box::new(port), &can.hint())
            .map(|_| ())
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("the adapter answers, but no vehicle does"),
            "{err}"
        );
        let log = protocol_log(&sent);
        assert_eq!(log, ["ATTP6", "ATPC", "ATSP0"]);
        assert!(!log.iter().any(|c| c == "ATSP8" || c == "ATSP9"), "{log:?}");
        // an older vehicle's record: the search misses it, the allowed protocols find it
        let old = Record {
            last_protocol: Some(2),
            ..Default::default()
        };
        let (port, _) = Recorder::new(crate::sim::SimCar::pre_can_hidden_from_search(4));
        let elm = Elm::connect_hinted(Box::new(port), &old.hint()).unwrap();
        assert_eq!(elm.protocol, crate::elm::Protocol::Kwp5Baud);
    }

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

    /// ICA-229: an engine computer whose software number reads otherwise than the record kept (reflashed, its
    /// calibration not read, as on `icarus obd module`) has what it refused before asked again on that same connection;
    /// what it still refuses is spared again on the next. A refusal the connection did not ask again is kept as from
    /// before the change, and asked the next time.
    #[test]
    fn an_identity_that_changed_asks_again_what_was_refused() {
        let file = crate::test_home().join("record-ica229.json");
        let _ = std::fs::remove_file(&file);
        let read = |car: crate::sim::SimCar, now: u64| {
            let mut elm = Elm::connect(Box::new(car)).unwrap();
            elm.remember(&load_in(&file));
            let (values, _) = crate::uds::module_identity_notes(&mut elm, 0x7E0, 0x7E8).unwrap();
            merge_in(&file, &elm.take_outcomes(), "sim", "CAN", now).unwrap();
            let version = values.iter().any(|v| v.0 == "software version");
            (elm.spared, version)
        };
        assert_eq!(read(crate::sim::SimCar::new(), 1), (0, false));
        let (before, _) = read(crate::sim::SimCar::new(), 2);
        assert!(before > 0, "spared as before");
        let kept = load_in(&file);
        assert!(
            kept.requests["7E0 22F188"]
                .sum
                .as_ref()
                .is_some_and(|s| s.len() == 16),
            "a checksum, not the value: {:?}",
            kept.requests["7E0 22F188"]
        );
        assert_eq!(
            read(crate::sim::SimCar::new().reflashed(), 3),
            (0, true),
            "asked again on the connection that saw the change, and answered"
        );
        let (again, _) = read(crate::sim::SimCar::new().reflashed(), 4);
        assert!(again > 0 && again < before, "{again} of {before}");
        let _ = std::fs::remove_file(&file);
        // a refusal not asked again on the connection that saw the change waits for the next
        let out = |request: &[u8], got: Got, sum: Option<u64>| Outcome {
            tx: 0x7E0,
            ext: None,
            request: request.to_vec(),
            got,
            sum,
        };
        let mut r = Record::default();
        r.add(
            &[
                out(&[0x22, 0x12, 0x34], Got::Refused(0x31), None),
                out(&[0x22, 0xF1, 0x88], Got::Data(9), Some(1)),
            ],
            "sim",
            "CAN",
            1,
        );
        assert_eq!(r.refused_for_good().len(), 1);
        r.add(
            &[out(&[0x22, 0xF1, 0x88], Got::Data(9), Some(2))],
            "sim",
            "CAN",
            2,
        );
        assert!(r.refused_for_good().is_empty(), "asked again next time");
        r.add(
            &[out(&[0x22, 0x12, 0x34], Got::Refused(0x31), None)],
            "sim",
            "CAN",
            3,
        );
        assert_eq!(r.refused_for_good().len(), 1, "refused again: spared again");
        // the calibration's way in: the module named by its request ID
        assert_eq!(r.ask_again(0x7E0, None), 1);
        assert!(r.refused_for_good().is_empty());
        assert_eq!(
            identity_sum(&[0x22, 0xF1, 0x90], &[0x62, 0xF1, 0x90, b'x']),
            None,
            "never the VIN"
        );
    }

    /// ICA-229 review: an identity value that changes by itself (a counter, a time stamp; here the simulated engine's
    /// software number, read otherwise on every connection) asks the module's refusals again once, when it first
    /// changes, and not again while it keeps changing. And a late answer to another identifier is not summed as the
    /// one asked.
    #[test]
    fn an_identity_that_changes_by_itself_asks_again_only_once() {
        let file = crate::test_home().join("record-ica229-unstable.json");
        let _ = std::fs::remove_file(&file);
        let read = |car: crate::sim::SimCar, now: u64| {
            let mut elm = Elm::connect(Box::new(car)).unwrap();
            elm.remember(&load_in(&file));
            crate::uds::module_identity_notes(&mut elm, 0x7E0, 0x7E8).unwrap();
            merge_in(&file, &elm.take_outcomes(), "sim", "CAN", now).unwrap();
            elm.spared
        };
        assert_eq!(read(crate::sim::SimCar::new(), 1), 0);
        assert!(read(crate::sim::SimCar::new(), 2) > 0, "spared");
        assert_eq!(
            read(crate::sim::SimCar::new().reflashed(), 3),
            0,
            "the first change: asked again"
        );
        assert!(
            read(crate::sim::SimCar::new(), 4) > 0,
            "changed again at once: a value that changes by itself, spared as before"
        );
        assert!(read(crate::sim::SimCar::new().reflashed(), 5) > 0);
        assert!(load_in(&file).requests["7E0 22F188"].sum_changes >= 2);
        let _ = std::fs::remove_file(&file);
        assert_eq!(
            (sum_changes(None, 7), sum_changes(Some((7, 3)), 7)),
            (0, 0),
            "the first read, and the same value again, are no change"
        );
        assert_eq!(
            (sum_changes(Some((7, 0)), 8), sum_changes(Some((8, 1)), 9)),
            (1, 2)
        );
        // the answer must echo the identifier asked: a late F187 in F188's place is not F188's
        assert_eq!(
            identity_sum(&[0x22, 0xF1, 0x88], &[0x62, 0xF1, 0x87, b'1']),
            None
        );
        assert!(identity_sum(&[0x22, 0xF1, 0x88], &[0x62, 0xF1, 0x88, b'1']).is_some());
        assert_eq!(identity_sum(&[0x22, 0xF1, 0x88], &[0x7F, 0x22, 0x31]), None);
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
        let dir = crate::TestDir::new("record");
        let file = dir.join("record.json");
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
