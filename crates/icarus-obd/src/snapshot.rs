//! A module's own freeze frames (ICA-176): the snapshot records a UDS module keeps with a trouble code, what it measured
//! at the moment the code set, as OBD-II's freeze frame is for the engine's emissions codes. The two requests are ISO
//! 14229-1's (their layouts as I know them, checked in review against a public description, not against the standard's
//! text):
//!
//! - `19 03` lists the records: the code and a record number each (`uds::snapshot_ids`);
//! - `19 04 <code> FF` gives every record of one code (`uds::snapshot_records`): the record's number, how many data
//!   identifiers it holds, then each identifier (two bytes) and its data.
//!
//! Nothing in the answer says how long an identifier's data is: the module's maker knows, a reader has to. So a record
//! is split only as far as the vehicle's module-data set knows the identifiers' lengths (`decode`), and only one thing
//! there is a length: the sample answer of one of the module's `22` definitions for that identifier (what the module
//! really sent for it). A definition without a sample (every imported set's, OBDb's among them) gives only the least
//! bytes its values need (`min_len`), which is a lower bound: the identifier may be longer. Such an identifier has its
//! values decoded, since they sit at known places from its start, and the splitting stops there: what follows it stays
//! raw, unless it uses exactly the rest of the answer. From the first identifier no definition has, the rest is raw
//! too, later records with it, since where they start is not known. Nothing is ever split by a guess.
//!
//! **Reads only, through the gates that are there.** Service 19 is on `uds`'s read-only list and nothing else is sent.
//! `refused` asks module data's gates before anything goes out: an airbag or occupant module gets no snapshot request,
//! nor an immobilizer, smart-key or certification module (the key modules' fence), nor a module of unknown kind where it
//! could be the airbag module (module data's caution: the make's profile names no airbag module, the make is not known,
//! or the module is on 29-bit CAN or K-line). Only the codes a module shows (those with a failure bit) are asked for, at
//! most `MAX_CODES` of them; KWP2000's freeze-frame service (12) is not read. Nothing of this is offered through
//! `icarus mcp`.

use crate::elm::ObdError;
use crate::fence::Fence;
use crate::link::Link;
use crate::moddata::{self, Gates, Loaded, Outcome, Reading};
use crate::uds::{self, Dialect, ModuleCodes, Snapshots};
use crate::vehicles::{ModuleAddr, Profile};
use icarus_core::moddata::{Ids, ModuleDef, ModuleHead, RequestDef};

/// The most codes of one module whose snapshot records are read.
pub const MAX_CODES: usize = 8;

/// One data identifier of a record, split out and decoded by its module-data definition.
#[derive(Clone, Debug, PartialEq)]
pub struct Identifier {
    pub did: u16,
    pub data: Vec<u8>,
    /// Its values as the definition decodes them (none when the definition names no value, or the data is short).
    pub values: Vec<Reading>,
}

/// One snapshot record.
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub number: u8,
    /// How many identifiers the module says the record holds.
    pub count: u8,
    /// Those decoded: all `count` of them, or fewer when the rest is in the snapshot's `raw`.
    pub identifiers: Vec<Identifier>,
}

/// The snapshot records of one code.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    /// "P0171".
    pub code: String,
    pub failure_type: u8,
    pub records: Vec<Record>,
    /// What could not be split: the bytes from the first identifier no definition knows (its two bytes first) to the end
    /// of the answer.
    pub raw: Vec<u8>,
    /// Why the rest is raw, when it is.
    pub why_raw: Option<String>,
}

/// What reading a module's snapshots came to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ModuleSnapshots {
    pub snapshots: Vec<Snapshot>,
    /// Why there are none, or fewer than the module keeps: the gates refused, the module has no `19 03`, a code's
    /// records were refused.
    pub notes: Vec<String>,
}

/// What a module-data definition says about how many data bytes an identifier holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Length {
    /// Its sample answer's: what the module sent for it.
    Exact(usize),
    /// The bytes its values need (`min_len`), with no sample: a lower bound, the identifier may be longer.
    AtLeast(usize),
}

/// What `def` knows of identifier `did`'s length, and the definition that says so: one of the module's `22` requests for
/// it (for the vehicle's model year when it is known and the request names years). Its sample answer gives the length;
/// without one, `min_len` gives only the least it can be. None when the module's file has no such request, or one that
/// says nothing of either.
fn known(def: Option<&ModuleDef>, did: u16, year: Option<u16>) -> Option<(&RequestDef, Length)> {
    def?.requests
        .iter()
        .filter(|r| r.service == 0x22 && r.ident == did)
        .filter(|r| {
            r.years.is_empty() || year.is_none_or(|y| icarus_core::moddata::year_in(&r.years, y))
        })
        .find_map(|r| {
            let len = match r.sample_data() {
                Ok(Some(d)) if !d.is_empty() => Length::Exact(d.len()),
                _ => Length::AtLeast(r.min_len.filter(|n| *n > 0)?),
            };
            Some((r, len))
        })
}

fn hex(b: &[u8]) -> String {
    b.iter()
        .map(|x| format!("{x:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Splits the records of a `19 04` answer (the bytes after the code and its status) by the lengths `def` knows: the
/// records decoded, the bytes left raw, and why. An identifier is stepped over only by a length that is one (a
/// definition's sample answer); one whose definition gives only the least bytes its values need has its values decoded
/// and ends the splitting, unless it uses exactly the rest of the answer. It stops as well at the first identifier `def`
/// has nothing for, a record that ends too soon, or a record that says it holds no identifier.
pub fn decode(
    d: &[u8],
    def: Option<&ModuleDef>,
    year: Option<u16>,
) -> (Vec<Record>, Vec<u8>, Option<String>) {
    let mut records = Vec::new();
    let mut i = 0;
    while i < d.len() {
        if d.len() - i < 2 {
            return (
                records,
                d[i..].to_vec(),
                Some("a byte is left over after the last record".into()),
            );
        }
        let mut rec = Record {
            number: d[i],
            count: d[i + 1],
            identifiers: Vec::new(),
        };
        if rec.count == 0 {
            let why = format!(
                "record {:02X} says it holds no identifier, so what follows cannot be split",
                rec.number
            );
            return (records, d[i..].to_vec(), Some(why));
        }
        i += 2;
        for k in 0..rec.count {
            // the record as far as it got, the bytes from `from` on raw, and why
            let stop = |rec: Record, mut records: Vec<Record>, from: usize, why: String| {
                records.push(rec);
                (records, d[from..].to_vec(), Some(why))
            };
            if d.len() - i < 2 {
                let why = format!(
                    "record {:02X} ends before identifier {} of the {} it says it holds",
                    rec.number,
                    k + 1,
                    rec.count
                );
                return stop(rec, records, i, why);
            }
            let did = u16::from_be_bytes([d[i], d[i + 1]]);
            let Some((r, length)) = known(def, did, year) else {
                let why = format!(
                    "identifier {did:04X} is in no module-data definition for this module, so its length is not known: \
                     from it on the answer is raw"
                );
                return stop(rec, records, i, why);
            };
            let left = d.len() - (i + 2);
            let (len, whole) = match length {
                Length::Exact(n) => (n, true),
                // a lower bound that uses exactly what is left is the identifier whole
                Length::AtLeast(n) => (n, left == n),
            };
            if left < len {
                let why = format!(
                    "identifier {did:04X} holds {}{len} bytes by its definition, and the answer has fewer left: from \
                     it on the answer is raw",
                    if matches!(length, Length::Exact(_)) {
                        ""
                    } else {
                        "at least "
                    }
                );
                return stop(rec, records, i, why);
            }
            let data = &d[i + 2..i + 2 + len];
            let values = match moddata::decode_all(r, data, year) {
                Outcome::Values(v) => v,
                _ => Vec::new(),
            };
            rec.identifiers.push(Identifier {
                did,
                data: data.to_vec(),
                values,
            });
            i += 2 + len;
            if !whole {
                // its values sit at known places from its start, so they are decoded; where it ends is not known
                let why = format!(
                    "identifier {did:04X}'s definition has no sample answer: it gives the least bytes its values need \
                     ({len}), not the identifier's length, so where it ends is not known and what follows it is raw"
                );
                return stop(rec, records, i, why);
            }
        }
        records.push(rec);
    }
    (records, Vec::new(), None)
}

/// A value as shown beside a code: US units first and metric after where they differ ("194 °F (90 °C)").
pub fn value_text(v: &Reading) -> String {
    let (us, metric) = (v.text(true), v.text(false));
    if us == metric {
        us
    } else {
        format!("{us} ({metric})")
    }
}

impl Snapshot {
    /// The snapshot as lines of text (the report, the Modules page): each record with its identifiers' values, then the
    /// raw rest and why it is raw.
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        for r in &self.records {
            out.push(format!(
                "snapshot record {:02X} ({} identifier{}{}):",
                r.number,
                r.count,
                if r.count == 1 { "" } else { "s" },
                if r.identifiers.len() < r.count as usize {
                    format!(", {} decoded", r.identifiers.len())
                } else {
                    String::new()
                }
            ));
            for id in &r.identifiers {
                if id.values.is_empty() {
                    out.push(format!("  {:04X}: {}", id.did, hex(&id.data)));
                }
                for v in &id.values {
                    out.push(format!("  {}: {}", v.name, value_text(v)));
                }
            }
        }
        if !self.raw.is_empty() {
            out.push(format!(
                "{}: {}{}",
                if self.records.is_empty() {
                    "snapshot, raw"
                } else {
                    "the rest, raw"
                },
                hex(&self.raw),
                self.why_raw
                    .as_ref()
                    .map(|w| format!(" ({w})"))
                    .unwrap_or_default()
            ));
        }
        out
    }
}

impl ModuleSnapshots {
    /// The snapshot of `code` with failure type `failure_type`, when one was read.
    pub fn of(&self, code: &str, failure_type: Option<u8>) -> Option<&Snapshot> {
        self.snapshots
            .iter()
            .find(|s| s.code == code && failure_type.is_none_or(|f| f == s.failure_type))
    }

    pub fn is_empty(&self) -> bool {
        self.snapshots.is_empty() && self.notes.is_empty()
    }
}

/// The module at `m` as module data's gates judge one: its address, and the name and kind the profile gives it.
pub(crate) fn head(m: &ModuleAddr) -> ModuleHead {
    ModuleHead {
        name: m.name.clone(),
        tx: m.tx,
        rx: Some(m.rx()),
        ext: m.ext,
        tester: None,
        ids: if m.tx > 0x7FF { Ids::Can29 } else { Ids::Can11 },
        bus: m.bus.clone(),
        dialect: None,
        kind: m.kind.clone(),
        identity: Vec::new(),
        protocol: None,
        header_byte: None,
    }
}

/// The vehicle's module-data file for the module at `m`, when its set has one.
pub(crate) fn file<'s>(set: Option<&'s Loaded>, m: &ModuleAddr) -> Option<&'s ModuleDef> {
    set?.modules
        .iter()
        .find(|d| d.module.tx == m.tx && d.module.ext == m.ext)
}

/// Why the module at `m` gets no snapshot request on a vehicle of `make` (a profile's id; None: not known), if it gets
/// none, as module data's gates say it (`moddata::Gates`): an airbag or occupant module; an immobilizer, smart-key or
/// certification module (`fence`: the fence as it stands, `fence::current`); or a module whose kind is not known where
/// it could be the airbag module. `set` is the module-data set chosen for the vehicle, whose file for this module (its
/// kind, its name) counts as the profile's entry does.
pub fn refused(
    profiles: &[Profile],
    make: Option<&str>,
    m: &ModuleAddr,
    set: Option<&Loaded>,
    fence: &Fence,
) -> Option<String> {
    let bare = ModuleDef {
        format: 1,
        file: String::new(),
        module: head(m),
        requests: Vec::new(),
    };
    let mut gates = match set {
        Some(s) => Gates::for_vehicle(profiles, &s.modules, &s.set.make, make),
        None => Gates::for_vehicle(
            profiles,
            std::slice::from_ref(&bare),
            make.unwrap_or(""),
            make,
        ),
    };
    gates.fence_also(fence);
    let own = file(set, m).map(|d| &d.module);
    // an airbag or key module by either description of it
    if let Some(why) = std::iter::once(&bare.module)
        .chain(own)
        .find_map(|h| gates.identity_only(h))
    {
        return Some(why);
    }
    // of unknown kind only when neither the profile nor the set's file says what it is
    let unknown = gates.unknown_kind(&bare.module)?;
    match own.map(|h| gates.unknown_kind(h)) {
        Some(None) => None,
        _ => Some(unknown),
    }
}

/// What a module's negative answer to a snapshot request comes to in words. "Response pending" (78) and "busy" (21)
/// are waited out and the request sent again (`uds`'s window of `WINDOW_SENDS`); a module that still answers one of
/// them after the last send was busy, not refusing.
fn refusal(request: &str, code: u8) -> String {
    match code {
        0x78 | 0x21 => format!(
            "the module was still busy after {} tries at {request}",
            uds::WINDOW_SENDS
        ),
        c => format!("the module refuses {request} ({})", uds::nrc(c)),
    }
}

/// Reads the snapshot records of the codes `codes` shows, from the module at `m`, decoded by `def` (its module-data
/// file). A module that answered its codes in KWP2000, or shows none, is asked nothing. Not gated: only `Context::read`
/// calls it, after `refused`.
fn read(
    link: &mut dyn Link,
    m: &ModuleAddr,
    codes: &ModuleCodes,
    def: Option<&ModuleDef>,
    year: Option<u16>,
) -> Result<ModuleSnapshots, ObdError> {
    let mut out = ModuleSnapshots::default();
    if codes.dialect != Dialect::Uds || codes.codes.is_empty() {
        return Ok(out);
    }
    let (tx, rx) = (m.tx, m.rx());
    uds::at_module(link, m, |l| {
        let ids = match uds::snapshot_ids(l, tx, rx)? {
            Snapshots::Given(ids) => ids,
            Snapshots::Refused(c) => {
                out.notes
                    .push(format!("no snapshot records: {}", refusal("19 03", c)));
                return Ok(());
            }
            Snapshots::Silent => {
                out.notes
                    .push("no snapshot records: no answer to 19 03".into());
                return Ok(());
            }
            Snapshots::Unreadable => {
                out.notes
                    .push("no snapshot records: an answer to 19 03 Icarus could not read".into());
                return Ok(());
            }
        };
        let mut asked = 0;
        for c in &codes.codes {
            let (Some(b), Some(ft)) = (crate::j1979::dtc_bytes(&c.code), c.failure_type) else {
                continue;
            };
            let bytes = [b[0], b[1], ft];
            if !ids.iter().any(|(code, _)| *code == bytes) {
                continue;
            }
            if asked == MAX_CODES {
                out.notes.push(format!(
                    "more codes have snapshot records: only the first {MAX_CODES} are read"
                ));
                break;
            }
            asked += 1;
            match uds::snapshot_records(l, tx, rx, bytes)? {
                Snapshots::Given((_, data)) => {
                    let (records, raw, why_raw) = decode(&data, def, year);
                    out.snapshots.push(Snapshot {
                        code: c.code.clone(),
                        failure_type: ft,
                        records,
                        raw,
                        why_raw,
                    });
                }
                Snapshots::Refused(code) => out.notes.push(format!(
                    "{}-{ft:02X}: its snapshot was not read: {}",
                    c.code,
                    refusal("19 04", code)
                )),
                Snapshots::Silent => out
                    .notes
                    .push(format!("{}-{ft:02X}: no answer for its snapshot", c.code)),
                Snapshots::Unreadable => out.notes.push(format!(
                    "{}-{ft:02X}: an answer for its snapshot Icarus could not read",
                    c.code
                )),
            }
        }
        Ok(())
    })?;
    Ok(out)
}

/// What a scan needs to read snapshots on one vehicle, found once: the make the gates follow, the vehicle's
/// module-data set (its definitions decode, its files say what a module is), the key modules' fence and the model year.
pub struct Context {
    profiles: Vec<Profile>,
    make: Option<String>,
    set: Option<Loaded>,
    fence: Fence,
    year: Option<u16>,
}

impl Context {
    /// For the vehicle on `link`: its VIN read, its make as a write would take it (`benchmake::for_vin`: the VIN's, or
    /// the make named for a bench ECU whose VIN reads blank), and its module-data set as `icarus obd data` chooses it
    /// (`vehicledata::choose_for`; none when no set fits, and then every identifier is raw). `fence` is the key modules'
    /// fence as it stands (`fence::current`).
    pub fn for_vehicle(link: &mut dyn Link, profiles: &[Profile], fence: Fence) -> Context {
        let vin = crate::j1979::vin(link).map_err(|e| e.to_string());
        let year = vin
            .as_ref()
            .ok()
            .and_then(|v| v.as_deref())
            .and_then(|v| crate::vin::decode(v).ok())
            .and_then(|d| d.year);
        let make = crate::benchmake::for_vin(profiles, vin, link.bench_make().as_deref())
            .ok()
            .and_then(|m| m.make);
        let set = crate::vehicledata::choose_for(link, profiles)
            .ok()
            .map(|c| c.set);
        Context {
            profiles: profiles.to_vec(),
            make,
            set,
            fence,
            year,
        }
    }

    /// The snapshots of the codes `codes` shows at the module `m`: nothing sent when the gates refuse (`refused`, the
    /// reason in the notes), when the module spoke KWP2000 or shows no code.
    pub fn read(
        &self,
        link: &mut dyn Link,
        m: &ModuleAddr,
        codes: &ModuleCodes,
    ) -> Result<ModuleSnapshots, ObdError> {
        if codes.dialect != Dialect::Uds || codes.codes.is_empty() {
            return Ok(ModuleSnapshots::default());
        }
        if let Some(why) = refused(
            &self.profiles,
            self.make.as_deref(),
            m,
            self.set.as_ref(),
            &self.fence,
        ) {
            return Ok(ModuleSnapshots {
                snapshots: Vec::new(),
                notes: vec![format!("its snapshot records are not read ({why})")],
            });
        }
        read(link, m, codes, file(self.set.as_ref(), m), self.year)
    }

    /// `read`, with a failure to read (the link, a garbled answer) as a note instead of an error: a scan goes on to the
    /// next module, whose own first request finds a dead link.
    pub fn read_or_note(
        &self,
        link: &mut dyn Link,
        m: &ModuleAddr,
        codes: &ModuleCodes,
    ) -> ModuleSnapshots {
        self.read(link, m, codes)
            .unwrap_or_else(|e| ModuleSnapshots {
                snapshots: Vec::new(),
                notes: vec![format!("its snapshot records could not be read ({e})")],
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::Elm;
    use crate::sim::recording::Recorder;
    use crate::sim::SimCar;
    use std::sync::{Arc, Mutex};

    /// The simulated vehicle behind a recorded adapter: the link, and what was sent to the adapter (cleared after
    /// connecting).
    fn recorded(car: SimCar) -> (Elm, Arc<Mutex<Vec<String>>>) {
        let (rec, sent) = Recorder::new(car);
        let elm = Elm::connect(Box::new(rec)).unwrap();
        sent.lock().unwrap().clear();
        (elm, sent)
    }

    /// The requests (hex lines, not adapter commands) sent since the last call, and forgotten.
    fn requests(sent: &Mutex<Vec<String>>) -> Vec<String> {
        std::mem::take(&mut *sent.lock().unwrap())
            .into_iter()
            .map(|l| l.trim_end_matches('\r').to_string())
            .filter(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_hexdigit()))
            .collect()
    }

    fn addr(tx: u32, name: &str) -> ModuleAddr {
        ModuleAddr {
            tx,
            rx: None,
            name: name.into(),
            ext: None,
            bus: None,
            kind: String::new(),
            checked: false,
            source: String::new(),
        }
    }

    /// P0301 pending and failed since cleared, among codes the engine can set.
    const P0301: [u8; 8] = [0x01, 0x00, 0x00, 0x50, 0x03, 0x01, 0x00, 0x24];

    /// ICA-176's done: the simulated UDS module answers 19 03 and 19 04, and its snapshot is decoded up to the first
    /// identifier its module-data file does not have.
    #[test]
    fn a_snapshot_is_decoded_up_to_the_first_unknown_identifier() {
        let (mut elm, sent) = recorded(SimCar::new().with_codes(0x700, &P0301));
        let profiles = crate::vehicles::builtin();
        let ctx = Context::for_vehicle(&mut elm, &profiles, Fence::builtin());
        assert_eq!(ctx.make.as_deref(), Some("toyota"));
        assert_eq!(ctx.set.as_ref().map(|s| s.set.name.as_str()), Some("sim"));
        let m = addr(0x700, "engine (UDS)");
        let codes = uds::module_dtcs(&mut elm, 0x700, 0x708).unwrap().unwrap();
        assert_eq!(codes.codes.len(), 1);
        requests(&sent);
        let got = ctx.read(&mut elm, &m, &codes).unwrap();
        assert_eq!(
            requests(&sent),
            ["1903", "1904030100FF"],
            "the list, then the one shown code's records; nothing else"
        );
        assert!(got.notes.is_empty(), "{:?}", got.notes);
        let s = got.of("P0301", Some(0x00)).unwrap();
        // record 01 whole (1F01, whose definition has a sample answer: 20 bytes); record 02 as far as its 1F01, then
        // 1F30 that no file has, and 1F06 after it stays raw though the file has it
        assert_eq!(s.records.len(), 2);
        assert_eq!((s.records[0].number, s.records[0].count), (1, 1));
        assert_eq!(s.records[0].identifiers.len(), 1);
        assert_eq!(s.records[0].identifiers[0].data.len(), 20);
        assert_eq!((s.records[1].number, s.records[1].count), (2, 3));
        let dids: Vec<u16> = s.records[1].identifiers.iter().map(|i| i.did).collect();
        assert_eq!(dids, [0x1F01]);
        assert_eq!(
            s.raw,
            [0x1F, 0x30, 0x12, 0x34, 0x56, 0x1F, 0x06, 0x01, 0x10, 0xCC, 0x5A]
        );
        let lines = s.lines();
        let want = [
            "snapshot record 01 (1 identifier):",
            "  coolant temperature: 185 °F (85 °C)",
            "  intake air temperature: 68 °F (20 °C)",
            "  engine speed: 1800 rpm",
            "  vehicle speed: 37.28 mph (60 km/h)",
            "  knock correction: 0.0 °",
            "  battery voltage: 14.0 V",
            "  calibration tag: ICARUS",
            "snapshot record 02 (3 identifiers, 1 decoded):",
            "  coolant temperature: 194 °F (90 °C)",
            "  intake air temperature: 75.2 °F (24 °C)",
            "  engine speed: 2150 rpm",
            "  vehicle speed: 44.74 mph (72 km/h)",
            "  knock correction: -1.0 °",
            "  battery voltage: 13.9 V",
            "  calibration tag: ICARUS",
            "the rest, raw: 1F 30 12 34 56 1F 06 01 10 CC 5A (identifier 1F30 is in no module-data definition for \
             this module, so its length is not known: from it on the answer is raw)",
        ];
        assert_eq!(lines, want, "{lines:#?}");
    }

    /// A module no file describes: its snapshot is raw from the first identifier, and the note says why.
    #[test]
    fn a_module_without_definitions_gives_its_snapshot_raw() {
        let (mut elm, sent) = recorded(SimCar::new());
        let profiles = crate::vehicles::builtin();
        let ctx = Context::for_vehicle(&mut elm, &profiles, Fence::builtin());
        let m = addr(0x7E0, "engine");
        let codes = uds::module_dtcs(&mut elm, 0x7E0, 0x7E8).unwrap().unwrap();
        requests(&sent);
        let got = ctx.read(&mut elm, &m, &codes).unwrap();
        assert_eq!(requests(&sent), ["1903", "1904017100FF"]);
        let s = got.of("P0171", None).unwrap();
        assert_eq!(s.records.len(), 1);
        assert!(s.records[0].identifiers.is_empty());
        assert_eq!(
            s.lines(),
            [
                "snapshot record 01 (2 identifiers, 0 decoded):",
                "the rest, raw: 1F 40 21 98 1F 41 82 (identifier 1F40 is in no module-data definition for this \
                 module, so its length is not known: from it on the answer is raw)"
            ]
        );
        // a module with no code shown is asked nothing: the engine's UDS side lists only codes it can set
        let quiet = uds::module_dtcs(&mut elm, 0x700, 0x708).unwrap().unwrap();
        assert!(quiet.codes.is_empty() && quiet.not_failed > 0);
        requests(&sent);
        let got = ctx
            .read(&mut elm, &addr(0x700, "engine (UDS)"), &quiet)
            .unwrap();
        assert!(got.is_empty());
        assert!(requests(&sent).is_empty());
        // nor a module that gave its codes in KWP2000 (the ABS)
        let abs = uds::module_dtcs(&mut elm, 0x7B0, 0x7B8).unwrap().unwrap();
        assert_eq!(abs.dialect, Dialect::Kwp);
        requests(&sent);
        assert!(ctx
            .read(&mut elm, &addr(0x7B0, "ABS / VSC / TRC"), &abs)
            .unwrap()
            .is_empty());
        assert!(requests(&sent).is_empty());
    }

    /// The gates: the airbag module, a key module and a module of unknown kind where it could be the airbag module are
    /// sent no snapshot request; and a module that keeps no snapshot records says so once.
    #[test]
    fn the_gates_keep_snapshot_requests_off_airbag_key_and_unknown_modules() {
        let profiles = crate::vehicles::builtin();
        let failed = [0x90u8, 0x01, 0x00, 0x09];
        // the airbag module, with a code
        let (mut elm, sent) = recorded(SimCar::new().with_codes(0x780, &failed));
        let ctx = Context::for_vehicle(&mut elm, &profiles, Fence::builtin());
        let codes = uds::module_dtcs(&mut elm, 0x780, 0x788).unwrap().unwrap();
        assert_eq!(codes.codes.len(), 1);
        requests(&sent);
        let got = ctx
            .read(&mut elm, &addr(0x780, "airbag (SRS)"), &codes)
            .unwrap();
        assert!(
            requests(&sent).is_empty(),
            "nothing sent to the airbag module"
        );
        assert!(got.snapshots.is_empty());
        assert_eq!(
            got.notes,
            ["its snapshot records are not read (airbag module: identity only)"]
        );
        // by its address alone, whatever it is called
        let got = ctx
            .read(&mut elm, &addr(0x780, "something"), &codes)
            .unwrap();
        assert!(requests(&sent).is_empty());
        assert!(got.notes[0].contains("airbag module"), "{:?}", got.notes);
        // a key module: by the fence (an address a file gives the kind), and by its own kind
        let mut fence = Fence::builtin();
        fence.push(crate::fence::Fenced {
            tx: 0x7C0,
            rx: 0x7C8,
            ext: None,
            kind: crate::fence::Kind::Immobilizer,
            name: "immobilizer".into(),
        });
        let (mut elm, sent) = recorded(SimCar::new().with_codes(0x7C0, &failed));
        let keyed = Context::for_vehicle(&mut elm, &profiles, fence);
        let codes = uds::module_dtcs(&mut elm, 0x7C0, 0x7C8).unwrap().unwrap();
        requests(&sent);
        let got = keyed
            .read(&mut elm, &addr(0x7C0, "instrument cluster"), &codes)
            .unwrap();
        assert!(requests(&sent).is_empty(), "nothing sent to a key module");
        assert_eq!(
            got.notes,
            ["its snapshot records are not read (immobilizer module: identity only)"]
        );
        let mut own = addr(0x7C0, "instrument cluster");
        own.kind = "smart-key".into();
        let open = Context::for_vehicle(&mut elm, &profiles, Fence::builtin());
        requests(&sent);
        let got = open.read(&mut elm, &own, &codes).unwrap();
        assert!(requests(&sent).is_empty());
        assert!(got.notes[0].contains("smart-key module"), "{:?}", got.notes);
        // without either, the cluster's snapshot is read
        let got = open
            .read(&mut elm, &addr(0x7C0, "instrument cluster"), &codes)
            .unwrap();
        assert_eq!(requests(&sent), ["1903", "1904900100FF"]);
        assert_eq!(got.snapshots.len(), 1);
        // module data's caution: GM's profile names no airbag module, so a module it does not name could be it
        let (mut elm, sent) = recorded(SimCar::gm());
        let gm = Context::for_vehicle(&mut elm, &profiles, Fence::builtin());
        assert_eq!(gm.make.as_deref(), Some("gm"));
        let codes = uds::module_dtcs(&mut elm, 0x241, 0x641).unwrap().unwrap();
        assert_eq!(codes.codes.len(), 1);
        requests(&sent);
        let got = gm
            .read(&mut elm, &addr(0x241, "found by sweep"), &codes)
            .unwrap();
        assert!(
            requests(&sent).is_empty(),
            "nothing sent to a module of unknown kind"
        );
        assert!(
            got.notes[0].contains("could be the airbag module"),
            "{:?}",
            got.notes
        );
        // a module that keeps no snapshot records (the body module behind the gateway): asked once, and it says so
        let (mut elm, sent) = recorded(SimCar::new());
        let ctx = Context::for_vehicle(&mut elm, &profiles, Fence::builtin());
        let mut body = addr(0x750, "main body");
        body.ext = Some(0x40);
        body.rx = Some(0x758);
        let codes = uds::at_module(&mut elm, &body, |l| uds::module_dtcs(l, 0x750, 0x758))
            .unwrap()
            .unwrap();
        assert_eq!(codes.codes.len(), 1);
        requests(&sent);
        let got = ctx.read(&mut elm, &body, &codes).unwrap();
        assert_eq!(requests(&sent), ["1903"]);
        assert_eq!(
            got.notes,
            ["no snapshot records: the module refuses 19 03 (sub-function not supported)"]
        );
    }

    /// Only the first `MAX_CODES` codes' records are read, and the rest are said.
    #[test]
    fn a_module_with_many_codes_is_asked_for_the_first_eight() {
        let codes: Vec<u8> = (1..=10u8).flat_map(|n| [0x90, n, 0x00, 0x09]).collect();
        let (mut elm, sent) = recorded(SimCar::new().with_codes(0x7C0, &codes));
        let ctx = Context::for_vehicle(&mut elm, &crate::vehicles::builtin(), Fence::builtin());
        let read = uds::module_dtcs(&mut elm, 0x7C0, 0x7C8).unwrap().unwrap();
        assert_eq!(read.codes.len(), 10);
        requests(&sent);
        let got = ctx
            .read(&mut elm, &addr(0x7C0, "instrument cluster"), &read)
            .unwrap();
        let asked = requests(&sent);
        assert_eq!(asked.len(), 1 + MAX_CODES, "{asked:?}");
        assert_eq!(asked[0], "1903");
        assert_eq!(asked[MAX_CODES], "1904900800FF");
        assert_eq!(got.snapshots.len(), MAX_CODES);
        assert_eq!(
            got.notes,
            ["more codes have snapshot records: only the first 8 are read"]
        );
    }

    /// A definition as an importer leaves it (OBDb's, a capture's without its answer): values at their places, no sample
    /// answer. Here the module's identifier 2001 really holds 8 bytes, and its values use the first 4.
    const IMPORTED: &str = r#"
format = 1

[module]
name = "body"
tx = 0x7C0
kind = "body"

[[request]]
service = 0x22
ident = 0x2001

  [[request.value]]
  id = "T_SPEED"
  name = "wheel speed"
  byte = 0
  bits = 16
  div = 100.0
  unit = "km/h"

  [[request.value]]
  id = "T_VOLT"
  name = "supply voltage"
  byte = 2
  bits = 16
  div = 1000.0
  decimals = 1
  unit = "V"

[[request]]
service = 0x22
ident = 0x2002

  [[request.value]]
  id = "T_TEMP"
  name = "temperature"
  byte = 0
  bits = 8
  add = -40.0
  unit = "°C"
"#;

    /// The review's finding: `min_len` is the least bytes a definition's values need, not the identifier's length. An
    /// 8-byte identifier whose values use 4 must not have its tail read as the next identifier: its values are decoded
    /// and the splitting stops, the rest raw with the reason. Only a sample answer steps over an identifier.
    #[test]
    fn a_definition_without_a_sample_answer_does_not_split_what_follows() {
        let def = icarus_core::moddata::parse_module(IMPORTED, "a test").unwrap();
        assert_eq!(
            def.requests[0].min_len,
            Some(4),
            "filled in from the values"
        );
        assert!(def.requests[0].sample.is_none());
        // record 01: 2001 (8 bytes on this module: 72.00 km/h, 13.9 V, then four bytes no value names, which read as
        // an identifier 2002 and its data if the 4 were taken for a length), then the real 2002 (61 C)
        let d = [
            0x01, 0x02, 0x20, 0x01, 0x1C, 0x20, 0x36, 0x4C, 0x20, 0x02, 0x7B, 0x00, 0x20, 0x02, 101,
        ];
        let (records, raw, why) = decode(&d, Some(&def), None);
        assert_eq!(records.len(), 1);
        assert_eq!((records[0].number, records[0].count), (1, 2));
        // one identifier, its values right; no second one made out of its tail
        assert_eq!(records[0].identifiers.len(), 1, "{records:?}");
        let id = &records[0].identifiers[0];
        assert_eq!((id.did, &id.data[..]), (0x2001, &d[4..8]));
        let values: Vec<String> = id.values.iter().map(value_text).collect();
        assert_eq!(values, ["44.74 mph (72 km/h)", "13.9 V"]);
        assert_eq!(raw, d[8..], "everything after the bytes its values need");
        assert_eq!(
            why.as_deref(),
            Some(
                "identifier 2001's definition has no sample answer: it gives the least bytes its values need (4), not \
                 the identifier's length, so where it ends is not known and what follows it is raw"
            )
        );
        let s = Snapshot {
            code: "B1001".into(),
            failure_type: 0,
            records,
            raw,
            why_raw: why,
        };
        let lines = s.lines();
        assert_eq!(lines[0], "snapshot record 01 (2 identifiers, 1 decoded):");
        assert_eq!(lines[1], "  wheel speed: 44.74 mph (72 km/h)");
        assert!(
            lines[3].starts_with(
                "the rest, raw: 20 02 7B 00 20 02 65 (identifier 2001's definition has no sample"
            ),
            "{lines:?}"
        );
        assert!(
            !lines.iter().any(|l| l.contains("temperature")),
            "{lines:?}"
        );
        // when it uses exactly the rest of the answer, it is the identifier whole: nothing raw
        let (records, raw, why) = decode(
            &[0x01, 0x01, 0x20, 0x01, 0x1C, 0x20, 0x36, 0x4C],
            Some(&def),
            None,
        );
        assert_eq!(records[0].identifiers.len(), 1);
        assert!(raw.is_empty() && why.is_none(), "{raw:?} {why:?}");
        // fewer bytes than its values need
        let (records, raw, why) = decode(
            &[0x01, 0x01, 0x20, 0x01, 0x1C, 0x20, 0x36],
            Some(&def),
            None,
        );
        assert!(records[0].identifiers.is_empty());
        assert_eq!(raw, [0x20, 0x01, 0x1C, 0x20, 0x36]);
        assert!(
            why.unwrap()
                .starts_with("identifier 2001 holds at least 4 bytes by its definition, and the answer has fewer left"),
        );
        // with the module's own answer as a sample (8 bytes), the definition has a length: 2001 is stepped over and
        // the real 2002 after it is found
        let with_sample = IMPORTED.replacen(
            "ident = 0x2001\n",
            "ident = 0x2001\nsample = \"62 20 01 1C 20 36 4C 20 02 7B 00\"\n",
            1,
        );
        let def = icarus_core::moddata::parse_module(&with_sample, "a test").unwrap();
        let (records, raw, why) = decode(&d, Some(&def), None);
        assert_eq!(records[0].identifiers.len(), 2);
        assert_eq!(records[0].identifiers[0].data, d[4..12]);
        // 2002 has no sample either, and here it uses exactly the rest: whole
        assert_eq!(
            value_text(&records[0].identifiers[1].values[0]),
            "141.8 °F (61 °C)"
        );
        assert!(raw.is_empty() && why.is_none(), "{raw:?} {why:?}");
    }

    /// A module still answering "response pending" or "busy" after the last send was busy, not refusing.
    #[test]
    fn a_module_still_busy_is_not_said_to_refuse() {
        assert_eq!(
            refusal("19 03", 0x78),
            "the module was still busy after 4 tries at 19 03"
        );
        assert_eq!(
            refusal("19 04", 0x21),
            "the module was still busy after 4 tries at 19 04"
        );
        assert_eq!(
            refusal("19 03", 0x12),
            "the module refuses 19 03 (sub-function not supported)"
        );
    }

    #[test]
    fn records_are_split_by_the_lengths_a_definition_knows() {
        let set = moddata::load_set("sim", None, &crate::vehicles::builtin()).unwrap();
        let def = set.module(0x700);
        // 1F01's definition has a sample answer (20 bytes): a length. 1F02's and 1F07's have none: lower bounds
        let long: Vec<u8> = (1..=20).collect();
        let d = [
            &[0x01, 0x01, 0x1F, 0x01][..],
            &long[..],
            &[0x05, 0x01, 0x1F, 0x07, 1, 2, 3][..],
        ]
        .concat();
        let (records, raw, why) = decode(&d, def, Some(2017));
        assert!(raw.is_empty() && why.is_none(), "{raw:?} {why:?}");
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].identifiers[0].data, long);
        assert_eq!(records[1].number, 5);
        assert_eq!(
            records[1].identifiers[0].data,
            [1, 2, 3],
            "exactly the rest"
        );
        // 1F02 without a sample, and more after it: its two values decoded, the next record raw
        let d = [
            0x01, 0x01, 0x1F, 0x02, 131, 143, 0x05, 0x01, 0x1F, 0x07, 1, 2, 3,
        ];
        let (records, raw, why) = decode(&d, def, Some(2017));
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].identifiers[0].values.len(), 2);
        assert_eq!(raw, d[6..]);
        assert!(why
            .unwrap()
            .starts_with("identifier 1F02's definition has no sample answer"));
        // with no definition at all: raw from the first identifier, the record's number and count kept
        let (records, raw, why) = decode(&d, None, None);
        assert_eq!(records.len(), 1);
        assert_eq!((records[0].number, records[0].count), (1, 1));
        assert_eq!(raw, d[2..]);
        assert!(why
            .unwrap()
            .starts_with("identifier 1F02 is in no module-data definition"));
        // an identifier with a length, cut short
        let (records, raw, why) = decode(&[0x01, 0x01, 0x1F, 0x01, 1, 2, 3], def, None);
        assert_eq!(records.len(), 1);
        assert_eq!(raw, [0x1F, 0x01, 1, 2, 3]);
        assert!(why.unwrap().starts_with(
            "identifier 1F01 holds 20 bytes by its definition, and the answer has fewer left"
        ),);
        // a record that ends before the identifiers it says it holds, a stray byte, a record with none
        let whole = [&[0x01, 0x02, 0x1F, 0x01][..], &long[..]].concat();
        let (_, raw, why) = decode(&whole, def, None);
        assert!(raw.is_empty());
        assert_eq!(
            why.unwrap(),
            "record 01 ends before identifier 2 of the 2 it says it holds"
        );
        let stray = [&[0x01, 0x01, 0x1F, 0x01][..], &long[..], &[0x02][..]].concat();
        let (records, raw, why) = decode(&stray, def, None);
        assert_eq!((records.len(), raw), (1, vec![0x02]));
        assert_eq!(why.unwrap(), "a byte is left over after the last record");
        let (records, raw, why) = decode(&[0x01, 0x00, 0x1F, 0x02], def, None);
        assert!(records.is_empty());
        assert_eq!(raw, [0x01, 0x00, 0x1F, 0x02]);
        assert!(why
            .unwrap()
            .starts_with("record 01 says it holds no identifier"));
        // 1F06 where it can be decoded (it uses exactly the rest): its value prints by its name
        let (records, raw, why) =
            decode(&[0x01, 0x01, 0x1F, 0x06, 0x01, 0x10, 0xCC, 0x5A], def, None);
        let s = Snapshot {
            code: "P0301".into(),
            failure_type: 0,
            records,
            raw,
            why_raw: why,
        };
        assert_eq!(
            s.lines(),
            [
                "snapshot record 01 (1 identifier):",
                "  22 1F06 (4 bytes): 01 10 CC 5A"
            ]
        );
        // a definition for other model years does not describe this vehicle's identifier
        let (_, raw, _) = decode(&[0x01, 0x01, 0x1F, 0x04, 9], def, Some(2017));
        assert_eq!(raw, [0x1F, 0x04, 9]);
        // the list of records
        assert_eq!(
            uds::parse_snapshot_ids(&[0x59, 0x03, 0x03, 0x01, 0x00, 0x01, 0x03, 0x01, 0x00, 0x02]),
            Some(vec![([0x03, 0x01, 0x00], 1), ([0x03, 0x01, 0x00], 2)])
        );
        assert_eq!(uds::parse_snapshot_ids(&[0x59, 0x03]), Some(vec![]));
        assert_eq!(uds::parse_snapshot_ids(&[0x7F, 0x19, 0x12]), None);
    }
}
