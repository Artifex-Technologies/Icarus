//! A checklist around an engine computer swap (ICA-195): `icarus ecu swap before|after`, read-only by construction. It
//! tells me what to have in hand before the replacement goes in and what Toyota's own steps are afterwards; it performs
//! none of them (the VIN written with Techstream, the ECU communication ID registered per TIS, B2799 cleared, and every
//! key and pairing registration are Toyota's and stay so).
//!
//! - **Reads only** (`ReadLink`): every request meets `lock::changes_vehicle` first, then ICA-193's allow-list
//!   (`bench::allowed`: the support bit maps, the codes 03, 07 and 0A, service 09's identity items, tester present and the
//!   `uds::IDENTITY` reads of 22) and one more read, UDS `19 02` (codes by status), and goes only to the engine computer's
//!   addresses and the modules the caller named. Nothing else is sent; a test walks it.
//! - **Before** (`read`): the installed ECM's identity (every calibration ID and CVN, the VIN, the ECU names, the label's
//!   part number as I typed it, the photo's path), the codes of every module (the engine computer's through `19 02`, the
//!   others' through `uds::module_dtcs`; a fenced key module is not asked, ICA-101), the immobilizer-related codes (B2799;
//!   `IMMOBILIZER_CODES`) and any read-only immobilizer status the caller lists, which is limited to the identity
//!   reads (the status reads do not consult the fence, as the codes reads do: they are `uds::IDENTITY` DIDs only) Icarus already makes, and whether a verified whole backup of this ECM is in ICA-156's vault (else a warning).
//! - **The replacement** (`check_replacement`): its label number must be in the same hardware family (`ecm-families.toml`,
//!   with the bulletins each grouping rests on; an inference from the reflash bulletins until bench identity reads confirm
//!   it, which is ICA-157's "same-part" and is not built), a bench baseline (ICA-193) must exist for it, and its calibration
//!   IDs are checked against Toyota's published IDs (`Published`, a list of mine kept outside the repository), to catch a
//!   modified or read-locked donor.
//! - **After** (`diff`): identity and codes read again and set beside the before. A different VIN says "VIN differs: Toyota
//!   VIN write needed", B2799 "B2799: Toyota registration needed", and Toyota's remaining steps are listed.
//! - **Kept outside the repository** (`save`): `~/Documents/Icarus/Swaps/<label>/` (mode 0700, files 0600; inside a git
//!   working tree it is refused). The VIN is kept whole there, as in the backup vault, since a difference of serial numbers
//!   is what the diff must see; every line shown masks it. Nothing here goes to `icarus mcp` or any assistant.

use crate::j1979::{self, DtcKind};
use crate::link::{Bus, Link, Reach, StandIn};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The maker's codes that belong to the engine immobilizer system (Toyota's B2799). Held as data: a code added here is
/// shown apart and, after a swap, needs Toyota's registration.
pub const IMMOBILIZER_CODES: &[&str] = &["B2799"];

/// What the engine computer's own addresses are: the request IDs a swap read may go to besides the modules named.
pub const ECM_IDS: [u32; 3] = [0x7E0, 0x7E1, 0x701];

/// The families file (`data/ecm-families.toml`).
const FAMILIES_TOML: &str = include_str!("../data/ecm-families.toml");

/// Toyota's remaining steps after the new ECM is installed. Icarus performs none of them.
pub const TOYOTA_STEPS: [&str; 3] = [
    "write the VIN into the new ECM with Techstream",
    "register the ECU communication ID, per Toyota's TIS procedure",
    "clear B2799 (after the registration), with Techstream",
];

/// Said under every checklist: what stays Toyota's.
pub const NOT_ICARUS: &str = "Icarus performs none of these steps, and key and pairing registration stay Toyota's \
     (Techstream, TIS): it never writes the VIN, registers an ID or keys, clears B2799, or touches immobilizer data.";

// ---------------------------------------------------------------------------------------------------------------------
// The reads' guard.

/// The link a swap check speaks through: every request is put to the floor, the allow-list and the addresses allowed
/// before it reaches the link under it, and a refused one is never sent. It owns the link under it (`new`) or borrows
/// one (`over`, ICA-258: the window's worker keeps its adapter and lends it for a task's reads), the same guard either way.
pub struct ReadLink<L = Box<dyn Link>> {
    inner: L,
    ids: Vec<u32>,
    sent: Vec<(Option<u32>, Vec<u8>)>,
}

/// Whether `data` is a request the swap check and the recovery advisor may send: ICA-193's reads (`bench::allowed`) and
/// `19 02 mask`, both through the floor.
pub fn allowed(data: &[u8]) -> bool {
    let listed = crate::bench::allowed(data) || matches!(data, [0x19, 0x02, _]);
    listed && crate::uds::check_read_only(data).is_ok() && !crate::lock::changes_vehicle(data)
}

fn hex(data: &[u8]) -> String {
    data.iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

impl ReadLink<Box<dyn Link>> {
    /// A guarded link that also lets requests go to the request IDs `more` (modules named by the caller).
    pub fn new(inner: Box<dyn Link>, more: &[u32]) -> ReadLink {
        ReadLink::wrap(inner, more)
    }
}

impl<'a> ReadLink<&'a mut (dyn Link + 'a)> {
    /// The same guard over a link that is only borrowed: what it lets through reaches `inner`, and `inner` is the
    /// caller's again when the guard is dropped.
    pub fn over(inner: &'a mut (dyn Link + 'a), more: &[u32]) -> Self {
        ReadLink::wrap(inner, more)
    }
}

impl<L> ReadLink<L> {
    fn wrap(inner: L, more: &[u32]) -> ReadLink<L> {
        ReadLink {
            inner,
            ids: ECM_IDS.iter().chain(more).copied().collect(),
            sent: Vec::new(),
        }
    }

    /// Every request let through so far: (request ID, None for the broadcast; the bytes).
    pub fn sent(&self) -> &[(Option<u32>, Vec<u8>)] {
        &self.sent
    }

    fn pass(&mut self, tx: Option<u32>, data: &[u8]) -> Result<(), crate::elm::ObdError> {
        use crate::elm::ObdError;
        if crate::lock::changes_vehicle(data) {
            return Err(ObdError::ReadOnly(format!(
                "ECM swap check: {} would change the ECM: refused, nothing sent",
                hex(data)
            )));
        }
        if !allowed(data) {
            return Err(ObdError::ReadOnly(format!(
                "ECM swap check: {} is not one of its reads: refused, nothing sent",
                hex(data)
            )));
        }
        if let Some(tx) = tx.filter(|t| !self.ids.contains(t)) {
            return Err(ObdError::ReadOnly(format!(
                "ECM swap check: {tx:03X} is not an address it asks: refused, nothing sent"
            )));
        }
        self.sent.push((tx, data.to_vec()));
        Ok(())
    }
}

use crate::elm::{Answer, ObdError, Protocol};

impl<'a, L> Link for ReadLink<L>
where
    L: std::ops::DerefMut<Target = dyn Link + 'a>,
{
    fn request(&mut self, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        self.pass(None, data)?;
        self.inner.request(data)
    }
    fn request_counted(&mut self, data: &[u8], frames: usize) -> Result<Vec<Answer>, ObdError> {
        self.pass(None, data)?;
        self.inner.request_counted(data, frames)
    }
    fn take_asked_again(&mut self) -> usize {
        self.inner.take_asked_again()
    }
    fn request_to(&mut self, tx: u32, rx: u32, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        self.pass(Some(tx), data)?;
        self.inner.request_to(tx, rx, data)
    }
    fn probe(&mut self, tx: u32, rx: u32, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        self.pass(Some(tx), data)?;
        self.inner.probe(tx, rx, data)
    }
    fn protocol(&self) -> Protocol {
        self.inner.protocol()
    }
    fn adapter(&self) -> String {
        self.inner.adapter()
    }
    fn voltage(&mut self) -> Option<f64> {
        self.inner.voltage()
    }
    fn wired(&self) -> bool {
        self.inner.wired()
    }
    fn stand_in(&self) -> Option<StandIn> {
        self.inner.stand_in()
    }
    fn set_ext(&mut self, ext: Option<u8>) -> Result<(), ObdError> {
        self.inner.set_ext(ext)
    }
    fn reach(&self) -> Reach {
        self.inner.reach()
    }
    /// The main bus only.
    fn set_bus(&mut self, bus: Bus) -> Result<(), ObdError> {
        match bus {
            Bus::Main => self.inner.set_bus(Bus::Main),
            Bus::MsCan | Bus::Can29 => Err(ObdError::ReadOnly(
                "ECM swap check: the main bus only".into(),
            )),
        }
    }
    fn take_dropped(&mut self) -> Vec<String> {
        self.inner.take_dropped()
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Hardware families and Toyota's published calibration IDs.

/// One hardware family: label numbers that are the same hardware, and the bulletins that say so.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Family {
    pub name: String,
    pub parts: Vec<String>,
    pub sources: Vec<String>,
}

#[derive(Deserialize)]
struct FamilyFile {
    family: Vec<Family>,
}

/// The families Icarus holds (`data/ecm-families.toml`).
pub fn families() -> Vec<Family> {
    toml::from_str::<FamilyFile>(FAMILIES_TOML)
        .map(|f| f.family)
        .unwrap_or_default()
}

/// A label number as one form: letters and digits only, upper case, with the dash after the fifth character
/// (`89661 04k50` and `8966104K50` are `89661-04K50`).
pub fn normal_part(s: &str) -> String {
    let c: String = s
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if c.len() > 5 {
        format!("{}-{}", &c[..5], &c[5..])
    } else {
        c
    }
}

/// How a replacement's label number stands against the installed ECM's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fit {
    /// Both are in one family (or are the same number).
    Same {
        family: String,
        sources: Vec<String>,
    },
    /// Both are in the list, in different families.
    Different {
        installed: String,
        replacement: String,
        sources: Vec<String>,
    },
    /// At least one is not in the list: nothing is known of it.
    Unknown(String),
}

impl Fit {
    /// Whether the replacement may be taken as the same hardware (inferred; `Fit::words` says so).
    pub fn matches(&self) -> bool {
        matches!(self, Fit::Same { .. })
    }

    pub fn words(&self) -> String {
        match self {
            Fit::Same { family, sources } if sources.is_empty() => format!(
                "{family}: taken as the same part, but nothing Icarus holds says so; bench identity reads have to \
                 confirm it (ICA-157's same-part; not built)"
            ),
            Fit::Same { family, sources } => format!(
                "same hardware family ({family}), inferred from {} until bench identity reads confirm it (ICA-157's \
                 same-part; not built)",
                sources.join(" and ")
            ),
            Fit::Different {
                installed,
                replacement,
                sources,
            } => format!(
                "NOT a match: the installed ECM is in the {installed} family and the replacement in the {replacement} \
                 family, which are different hardware ({})",
                sources.join(", ")
            ),
            Fit::Unknown(why) => format!("NOT a match: {why}"),
        }
    }
}

/// Whether label number `replacement` is the same hardware as `installed`, by `families`.
pub fn classify(installed: &str, replacement: &str, families: &[Family]) -> Fit {
    let (a, b) = (normal_part(installed), normal_part(replacement));
    let find = |p: &str| families.iter().find(|f| f.parts.iter().any(|x| x == p));
    match (find(&a), find(&b)) {
        (Some(x), Some(y)) if x == y => Fit::Same {
            family: x.name.clone(),
            sources: x.sources.clone(),
        },
        (Some(x), Some(y)) => Fit::Different {
            installed: x.name.clone(),
            replacement: y.name.clone(),
            sources: x.sources.iter().chain(&y.sources).cloned().collect(),
        },
        _ if a == b && !a.is_empty() => Fit::Same {
            family: "identical label numbers, not in the family list".into(),
            sources: vec![],
        },
        (None, _) => Fit::Unknown(format!(
            "the installed ECM's label number {a:?} is in no hardware family Icarus holds"
        )),
        (_, None) => Fit::Unknown(format!(
            "the replacement's label number {b:?} is in no hardware family Icarus holds"
        )),
    }
}

/// Toyota's published calibration IDs for this ECM family, a list of mine (from Toyota's own service information): kept
/// outside the repository at `~/.config/icarus/ecm-calibrations.toml` as `ids = ["...", ...]`. Icarus ships none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Published {
    pub ids: Vec<String>,
}

impl Published {
    pub fn parse(text: &str) -> Result<Published, String> {
        #[derive(Deserialize)]
        struct F {
            #[serde(default)]
            ids: Vec<String>,
        }
        let f: F = toml::from_str(text).map_err(|e| e.to_string())?;
        Ok(Published {
            ids: f.ids.iter().map(|i| i.trim().to_string()).collect(),
        })
    }

    /// The list at `~/.config/icarus/ecm-calibrations.toml`, none when there is no file.
    pub fn load() -> Result<Published, String> {
        let Some(home) = crate::env("HOME") else {
            return Ok(Published::default());
        };
        let p = PathBuf::from(home).join(".config/icarus/ecm-calibrations.toml");
        match std::fs::read_to_string(&p) {
            Ok(t) => Published::parse(&t).map_err(|e| format!("{}: {e}", p.display())),
            Err(_) => Ok(Published::default()),
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// What a swap read keeps.

/// How serious a finding is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Level {
    /// Stop: the swap should not go on until this is settled.
    Block,
    /// A warning to read before going on.
    Warn,
    /// Toyota's step that is needed.
    Todo,
    /// For information.
    Note,
}

impl Level {
    fn word(self) -> &'static str {
        match self {
            Level::Block => "STOP",
            Level::Warn => "WARNING",
            Level::Todo => "TODO (Toyota's)",
            Level::Note => "note",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finding {
    pub level: Level,
    pub text: String,
}

impl Finding {
    fn new(level: Level, text: impl Into<String>) -> Finding {
        Finding {
            level,
            text: text.into(),
        }
    }

    pub fn line(&self) -> String {
        format!("{}: {}", self.level.word(), self.text)
    }
}

/// One calibration an ECM gives: from where, its ID and its verification number.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cal {
    pub from: String,
    pub id: String,
    pub cvn: String,
}

/// One identity or status value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Value {
    pub at: String,
    pub what: String,
    pub value: String,
}

/// A read-only status read the profile lists for a key module: where, and which identifier (`uds::IDENTITY` only).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StatusRead {
    pub tx: u32,
    pub rx: u32,
    pub did: u16,
}

impl StatusRead {
    /// `TX:RX:DID` in hex ("7C0:7C8:F187").
    pub fn parse(s: &str) -> Result<StatusRead, String> {
        let bad = || format!("{s:?} is not TX:RX:DID in hex (7C0:7C8:F187)");
        let p: Vec<&str> = s.split(':').collect();
        let [tx, rx, did] = p.as_slice() else {
            return Err(bad());
        };
        let h = |x: &str| u32::from_str_radix(x.trim(), 16).map_err(|_| bad());
        Ok(StatusRead {
            tx: h(tx)?,
            rx: h(rx)?,
            did: u16::try_from(h(did)?).map_err(|_| bad())?,
        })
    }
}

/// A module whose codes are read (the profile's).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scan {
    pub name: String,
    pub tx: u32,
    pub rx: u32,
    pub ext: Option<u8>,
}

/// The vault's word on the installed ECM's whole backup.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupNote {
    pub label: String,
    pub verified: bool,
    pub why: String,
}

/// What a swap read keeps. The VIN is whole here (a swap's diff must see a serial's difference); `lines` masks it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub stage: String,
    pub label: String,
    pub taken: String,
    pub vin: Option<String>,
    pub names: Vec<String>,
    pub calibrations: Vec<Cal>,
    pub identity: Vec<Value>,
    pub codes: Vec<String>,
    pub immobilizer_codes: Vec<String>,
    pub immobilizer_status: Vec<Value>,
    pub part_label: Option<String>,
    pub photo: Option<String>,
    pub backup: Option<BackupNote>,
    pub notes: Vec<String>,
}

/// What `read` is told.
#[derive(Clone, Debug, Default)]
pub struct Inputs {
    pub stage: String,
    pub label: String,
    pub part_label: Option<String>,
    pub photo: Option<String>,
    /// The vault label of this ECM's backup (before), looked for in `vault`.
    pub backup_label: Option<String>,
    pub vault: PathBuf,
    pub scan: Vec<Scan>,
    pub status: Vec<StatusRead>,
    pub fence: crate::fence::Fence,
}

/// The request IDs `inputs` makes allowed besides the engine computer's.
pub fn extra_ids(inputs: &Inputs) -> Vec<u32> {
    inputs
        .scan
        .iter()
        .map(|s| s.tx)
        .chain(inputs.status.iter().map(|s| s.tx))
        .collect()
}

fn is_immobilizer(code: &str) -> bool {
    IMMOBILIZER_CODES
        .iter()
        .any(|c| c.eq_ignore_ascii_case(code))
}

/// Reads the ECM and the modules named, as `inputs` says. Every request goes through `link`'s guard; one it refuses is
/// noted, not fatal. A VIN is kept whole.
pub fn read(link: &mut ReadLink, inputs: &Inputs) -> Result<Snapshot, String> {
    let e = |x: crate::elm::ObdError| x.to_string();
    let mut s = Snapshot {
        stage: inputs.stage.clone(),
        label: inputs.label.clone(),
        part_label: inputs.part_label.clone().map(|p| normal_part(&p)),
        photo: inputs.photo.clone(),
        ..Snapshot::default()
    };
    s.vin = j1979::vin(link).map_err(e)?;
    for (from, _, names) in j1979::ecu_names(link).map_err(e)? {
        for n in names {
            s.names.push(format!("{from} {n}"));
        }
    }
    let cals = j1979::calibration_ids(link).map_err(e)?;
    let cvns = j1979::cvns(link).map_err(e)?;
    for (from, _, ids) in cals {
        let sums: Vec<String> = cvns
            .iter()
            .find(|(f, _)| *f == from)
            .map(|(_, c)| c.clone())
            .unwrap_or_default();
        for (i, id) in ids.into_iter().enumerate() {
            s.calibrations.push(Cal {
                from: from.clone(),
                id,
                cvn: sums.get(i).cloned().unwrap_or_default(),
            });
        }
    }
    // the engine computer's own identity reads (the VIN masked here; `Snapshot::vin` has it)
    for (tx, rx) in [(0x7E0, 0x7E8), (0x7E1, 0x7E9), (0x701, 0x709)] {
        if tx != 0x7E0 && !crate::uds::present(link, tx, rx).map_err(e)? {
            continue;
        }
        let (values, _) = crate::uds::module_identity_notes(link, tx, rx).map_err(e)?;
        for (what, value) in values {
            s.identity.push(Value {
                at: format!("{tx:03X}"),
                what: what.to_string(),
                value: if crate::uds::is_vin_name(what) {
                    crate::vin::masked(&value)
                } else {
                    value
                },
            });
        }
    }
    // codes: the broadcast ones, the engine computer's own by status, then each module the caller named
    let mut codes: Vec<String> = Vec::new();
    for kind in [DtcKind::Stored, DtcKind::Pending, DtcKind::Permanent] {
        for (from, _, list) in j1979::dtcs(link, kind).map_err(e)? {
            codes.extend(list.into_iter().map(|c| format!("{c} ({from})")));
        }
    }
    let mut modules = vec![Scan {
        name: "engine computer".into(),
        tx: 0x7E0,
        rx: 0x7E8,
        ext: None,
    }];
    modules.extend(inputs.scan.iter().cloned());
    for m in &modules {
        if let Some(why) = inputs.fence.refuses(m.tx, m.rx) {
            s.notes.push(format!("{}: not asked ({why})", m.name));
            continue;
        }
        link.set_ext(m.ext).map_err(e)?;
        let got = crate::uds::module_dtcs(link, m.tx, m.rx);
        link.set_ext(None).map_err(e)?;
        match got {
            Ok(Ok(c)) => codes.extend(
                c.codes
                    .into_iter()
                    .map(|d| format!("{} ({})", d.code, m.name)),
            ),
            Ok(Err(tried)) => s
                .notes
                .push(format!("{}: codes not read ({tried})", m.name)),
            Err(x) => s.notes.push(format!("{}: codes not read ({x})", m.name)),
        }
    }
    codes.sort();
    codes.dedup();
    s.immobilizer_codes = codes
        .iter()
        .filter(|c| is_immobilizer(c.split(' ').next().unwrap_or("")))
        .cloned()
        .collect();
    s.codes = codes;
    // any read-only immobilizer status the profile lists: identity reads only, never a fenced module's anything else
    for st in &inputs.status {
        let name = crate::uds::IDENTITY
            .iter()
            .find(|(d, _)| *d == st.did)
            .map(|(_, n)| *n);
        let Some(name) = name else {
            s.notes.push(format!(
                "status read {:03X} {:04X}: not an identity read, so not asked",
                st.tx, st.did
            ));
            continue;
        };
        let req = [0x22, (st.did >> 8) as u8, st.did as u8];
        match link.request_to(st.tx, st.rx, &req) {
            Ok(a) => {
                if let Some(d) = a
                    .iter()
                    .find(|a| a.data.len() > 3 && a.data[0] == 0x62 && a.data[1..3] == req[1..])
                {
                    let value = crate::uds::shown(&d.data[3..]);
                    s.immobilizer_status.push(Value {
                        at: format!("{:03X}", st.tx),
                        what: name.to_string(),
                        value: if crate::uds::is_vin_name(name) {
                            crate::vin::masked(&value)
                        } else {
                            value
                        },
                    });
                } else {
                    s.notes
                        .push(format!("status read {:03X} {name}: no value given", st.tx));
                }
            }
            Err(x) => s
                .notes
                .push(format!("status read {:03X} {name}: {x}", st.tx)),
        }
    }
    // a verified whole backup of this ECM in the vault, or a warning
    if let Some(label) = &inputs.backup_label {
        let note = match crate::backup::load_in(&inputs.vault, label) {
            Err(why) => BackupNote {
                label: label.clone(),
                verified: false,
                why,
            },
            Ok(b) => {
                let st = b.status();
                BackupNote {
                    label: label.clone(),
                    verified: st.verified,
                    why: st.why.unwrap_or_default(),
                }
            }
        };
        s.backup = Some(note);
    }
    Ok(s)
}

impl Snapshot {
    /// Findings that stand on this one read: the backup, the label number.
    pub fn findings(&self) -> Vec<Finding> {
        let mut f = Vec::new();
        match &self.backup {
            Some(b) if b.verified => f.push(Finding::new(
                Level::Note,
                format!("a verified whole backup of this ECM is kept as {:?}", b.label),
            )),
            Some(b) => f.push(Finding::new(
                Level::Warn,
                format!(
                    "no verified whole backup of this ECM in the vault as {:?} ({}): take and verify one before the \
                     swap (icarus backup)",
                    b.label, b.why
                ),
            )),
            None => f.push(Finding::new(
                Level::Warn,
                "no verified whole backup of this ECM in the vault was named (--backup LABEL): take and verify one \
                 (icarus backup) before the swap",
            )),
        }
        if self.part_label.is_none() {
            f.push(Finding::new(
                Level::Warn,
                "the part number on the ECM's label was not typed in (--part)",
            ));
        }
        if self.vin.is_none() {
            f.push(Finding::new(Level::Warn, "the ECM gave no VIN"));
        }
        if !self.immobilizer_codes.is_empty() {
            f.push(Finding::new(
                Level::Note,
                format!(
                    "immobilizer-related codes now: {}",
                    self.immobilizer_codes.join(", ")
                ),
            ));
        }
        f
    }

    /// What it holds, in words (the VIN masked).
    pub fn lines(&self) -> Vec<String> {
        let mut l = vec![format!("ECM swap, {}: {}", self.stage, self.label)];
        l.push(format!(
            "  VIN: {}",
            self.vin
                .as_deref()
                .map(crate::vin::masked)
                .unwrap_or_else(|| "(none given)".into())
        ));
        for n in &self.names {
            l.push(format!("  ECU name: {n}"));
        }
        for c in &self.calibrations {
            l.push(format!(
                "  calibration {}: ID {}, CVN {}",
                c.from, c.id, c.cvn
            ));
        }
        for v in &self.identity {
            l.push(format!("  identity {} {}: {}", v.at, v.what, v.value));
        }
        l.push(format!(
            "  label part number: {}",
            self.part_label.as_deref().unwrap_or("(not typed in)")
        ));
        l.push(format!(
            "  photo: {}",
            self.photo.as_deref().unwrap_or("(none named)")
        ));
        if self.codes.is_empty() {
            l.push("  codes (every module asked): none".into());
        } else {
            l.push(format!("  codes: {}", self.codes.join(", ")));
        }
        l.push(format!(
            "  immobilizer-related codes: {}",
            if self.immobilizer_codes.is_empty() {
                "none".to_string()
            } else {
                self.immobilizer_codes.join(", ")
            }
        ));
        for v in &self.immobilizer_status {
            l.push(format!(
                "  immobilizer status (read-only) {} {}: {}",
                v.at, v.what, v.value
            ));
        }
        for n in &self.notes {
            l.push(format!("  note: {n}"));
        }
        l
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// The replacement, and the diff after.

/// Calibration IDs checked against Toyota's published list: each one not on it is flagged (a modified or read-locked
/// donor), and with no list at all nothing is checked, which is said.
pub fn check_calibrations<'a>(
    ids: impl IntoIterator<Item = &'a str>,
    published: &Published,
) -> Vec<Finding> {
    let ids: Vec<&str> = ids.into_iter().collect();
    if published.ids.is_empty() {
        return vec![Finding::new(
            Level::Warn,
            "no list of Toyota's published calibration IDs (~/.config/icarus/ecm-calibrations.toml): the calibration IDs \
             were not checked, so a modified or read-locked donor would not show",
        )];
    }
    let mut f = Vec::new();
    for id in ids {
        if !published.ids.iter().any(|p| p.eq_ignore_ascii_case(id)) {
            f.push(Finding::new(
                Level::Block,
                format!(
                    "unknown calibration ID {id:?}: it is not one of Toyota's published IDs, so this ECM may be modified \
                     or read-locked"
                ),
            ));
        }
    }
    if f.is_empty() {
        f.push(Finding::new(
            Level::Note,
            "every calibration ID is one of Toyota's published IDs",
        ));
    }
    f
}

/// The replacement, before it goes in: its label number against the installed ECM's, its bench baseline (None: there is
/// none) and its calibration IDs against Toyota's.
pub fn check_replacement(
    installed_part: Option<&str>,
    replacement_part: Option<&str>,
    baseline: Option<&crate::bench::Baseline>,
    published: &Published,
    families: &[Family],
) -> Vec<Finding> {
    let mut f = Vec::new();
    match (installed_part, replacement_part) {
        (Some(a), Some(b)) => {
            let fit = classify(a, b, families);
            let level = if fit.matches() { Level::Note } else { Level::Block };
            f.push(Finding::new(level, format!("the replacement's label number: {}", fit.words())));
        }
        _ => f.push(Finding::new(
            Level::Block,
            "both label part numbers are needed to tell whether the replacement is the same hardware (--part, \
             --replacement-part)",
        )),
    }
    match baseline {
        None => f.push(Finding::new(
            Level::Block,
            "no bench baseline for the replacement: run icarus bench check on it first (ICA-193)",
        )),
        Some(b) => {
            f.push(Finding::new(
                Level::Note,
                format!(
                    "bench baseline of the replacement taken {} (VIN {})",
                    b.taken,
                    b.vin_masked.as_deref().unwrap_or("none given")
                ),
            ));
            let ids: Vec<&str> = b
                .modules
                .iter()
                .flat_map(|m| m.calibration_ids.iter().map(String::as_str))
                .collect();
            if ids.is_empty() {
                f.push(Finding::new(
                    Level::Block,
                    "the bench baseline holds no calibration IDs: they were not read (a read-locked or silent part?), \
                     so they cannot be checked against Toyota's list",
                ));
            } else {
                f.extend(check_calibrations(ids, published));
            }
        }
    }
    f
}

/// Before and after, side by side: what changed, and what Toyota's steps leave to do.
pub fn diff(before: &Snapshot, after: &Snapshot) -> Vec<Finding> {
    let mut f = Vec::new();
    match (&before.vin, &after.vin) {
        (Some(a), Some(b)) if a != b => f.push(Finding::new(
            Level::Todo,
            format!(
                "VIN differs: Toyota VIN write needed (before {}, now {})",
                crate::vin::masked(a),
                crate::vin::masked(b)
            ),
        )),
        (Some(_), Some(_)) => f.push(Finding::new(Level::Note, "the VIN is the same as before")),
        (_, None) => f.push(Finding::new(
            Level::Warn,
            "the ECM now gives no VIN: Toyota VIN write needed",
        )),
        (None, Some(_)) => f.push(Finding::new(
            Level::Note,
            "no VIN was read before, so it cannot be compared",
        )),
    }
    let same_vin = matches!((&before.vin, &after.vin), (Some(a), Some(b)) if a == b);
    for c in &after.immobilizer_codes {
        let code = c.split(' ').next().unwrap_or(c);
        let was = before
            .immobilizer_codes
            .iter()
            .any(|b| b.split(' ').next().unwrap_or(b) == code);
        if was && same_vin {
            f.push(Finding::new(
                Level::Note,
                format!(
                    "{code}: still stored, as before, with the same VIN (nothing new to register)"
                ),
            ));
            continue;
        }
        f.push(Finding::new(
            Level::Todo,
            format!(
                "{code}: Toyota registration needed (the ECU communication ID registered per TIS, then {code} cleared \
                 with Techstream)"
            ),
        ));
    }
    let ids = |s: &Snapshot| -> Vec<String> {
        s.calibrations
            .iter()
            .map(|c| format!("{} {} {}", c.from, c.id, c.cvn))
            .collect()
    };
    if ids(before) == ids(after) {
        f.push(Finding::new(
            Level::Note,
            "calibration IDs and CVNs are the same as before",
        ));
    } else {
        f.push(Finding::new(
            Level::Note,
            format!(
                "calibrations changed: before {}; now {}",
                ids(before).join(", "),
                ids(after).join(", ")
            ),
        ));
    }
    for c in after.codes.iter().filter(|c| !before.codes.contains(c)) {
        f.push(Finding::new(
            Level::Note,
            format!("code now, not before: {c}"),
        ));
    }
    for c in before.codes.iter().filter(|c| !after.codes.contains(c)) {
        f.push(Finding::new(
            Level::Note,
            format!("code before, gone now: {c}"),
        ));
    }
    f.push(Finding::new(
        Level::Note,
        format!(
            "Toyota's steps, in order: 1. {}; 2. {}; 3. {}",
            TOYOTA_STEPS[0], TOYOTA_STEPS[1], TOYOTA_STEPS[2]
        ),
    ));
    f.push(Finding::new(Level::Note, NOT_ICARUS));
    f
}

// ---------------------------------------------------------------------------------------------------------------------
// Kept outside the repository.

/// Where swap records go: `~/Documents/Icarus/Swaps` (through `crate::env`, so a test's own home in tests).
pub fn library() -> PathBuf {
    crate::env("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("Documents/Icarus/Swaps")
}

/// Writes `text` as a new file `<stem>-<UTC>.<ext>` in `lib/label` (a folder of mode 0700, files 0600, never over
/// another), refused inside a git working tree. The path.
pub fn save_in(
    lib: &Path,
    label: &str,
    stem: &str,
    ext: &str,
    text: &str,
) -> Result<PathBuf, String> {
    use std::io::Write as _;
    use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
    crate::bench::label_ok(label).map_err(|e| e.replace("bench label", "swap label"))?;
    crate::backup::outside_repo(lib, "the swap folder")?;
    let dir = lib.join(label);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?;
    let (stamp, _) = crate::bench::utc_now();
    for n in 1..1000 {
        let name = match n {
            1 => format!("{stem}-{stamp}.{ext}"),
            n => format!("{stem}-{stamp}-{n}.{ext}"),
        };
        let p = dir.join(name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&p)
        {
            Ok(mut f) => {
                return f
                    .write_all(text.as_bytes())
                    .map(|_| p.clone())
                    .map_err(|e| format!("{}: {e}", p.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("{}: {e}", p.display())),
        }
    }
    Err(format!("{}: no free name", dir.display()))
}

/// Keeps a snapshot (`before-<UTC>.toml`, `after-<UTC>.toml`).
pub fn save_snapshot_in(lib: &Path, s: &Snapshot) -> Result<PathBuf, String> {
    let text = toml::to_string_pretty(s).map_err(|e| e.to_string())?;
    save_in(lib, &s.label, &s.stage, "toml", &text)
}

/// Biggest swap record read back (a record is a few kilobytes; a huge or edited file is refused).
const RECORD_MAX: u64 = 1024 * 1024;

/// Sort key of a record name `<stage>-<stamp>[-<n>].toml`: the stamp, then the number (the first of a second is 1).
pub fn record_key(name: &str, stage: &str) -> Option<(String, u32)> {
    let rest = name
        .strip_prefix(stage)?
        .strip_prefix('-')?
        .strip_suffix(".toml")?;
    match rest.rsplit_once('-') {
        Some((stamp, n))
            if n.chars().all(|c| c.is_ascii_digit()) && !n.is_empty() && !stamp.is_empty() =>
        {
            Some((stamp.to_string(), n.parse().ok()?))
        }
        _ => Some((rest.to_string(), 1)),
    }
}

/// The newest snapshot of `stage` kept under `label`.
pub fn newest_in(lib: &Path, label: &str, stage: &str) -> Result<Snapshot, String> {
    use std::io::Read as _;
    crate::bench::label_ok(label).map_err(|e| e.replace("bench label", "swap label"))?;
    let dir = lib.join(label);
    let mut files: Vec<((String, u32), PathBuf)> = std::fs::read_dir(&dir)
        .map_err(|_| format!("no swap records kept as {label:?}"))?
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let key = record_key(p.file_name()?.to_str()?, stage)?;
            Some((key, p))
        })
        .collect();
    files.sort();
    let (_, p) = files.pop().ok_or(format!(
        "no {stage} record kept as {label:?}: run icarus ecu swap {stage} first"
    ))?;
    let mut text = String::new();
    std::fs::File::open(&p)
        .and_then(|f| f.take(RECORD_MAX + 1).read_to_string(&mut text))
        .map_err(|e| format!("{}: {e}", p.display()))?;
    if text.len() as u64 > RECORD_MAX {
        return Err(format!(
            "{}: larger than {} bytes, not read",
            p.display(),
            RECORD_MAX
        ));
    }
    toml::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::Elm;
    use crate::sim::SimCar;

    const PUBLISHED: [&str; 2] = ["BENCH-CAL-MAIN01", "BENCH-CAL-SUB01"];

    /// ICA-258: the guard over a link that is only borrowed refuses what the owning one refuses (nothing reaches the
    /// link under it), lets a read through, and gives the link back to its keeper.
    #[test]
    fn a_guard_over_a_borrowed_link_refuses_changes_and_returns_the_link() {
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        {
            let mut guard = ReadLink::over(&mut elm, &[]);
            let clear = guard.request(&[0x04]);
            assert!(
                matches!(&clear, Err(ObdError::ReadOnly(m)) if m.contains("refused, nothing sent")),
                "{clear:?}"
            );
            assert!(guard.request(&[0x09, 0x02]).is_ok(), "a read goes through");
            let to_other = guard.request_to(0x123, 0x124, &[0x09, 0x02]);
            assert!(
                matches!(to_other, Err(ObdError::ReadOnly(_))),
                "{to_other:?}"
            );
            assert_eq!(guard.sent().len(), 1, "only the read was let through");
        }
        // the keeper has its link again
        assert!(elm.request(&[0x09, 0x02]).is_ok());
    }

    fn link(spec: &str) -> ReadLink {
        let b = crate::simecu::Bench::parse(spec).unwrap();
        ReadLink::new(
            Box::new(Elm::connect(Box::new(SimCar::bench(b))).unwrap()),
            &[],
        )
    }

    fn inputs(stage: &str) -> Inputs {
        Inputs {
            stage: stage.into(),
            label: "swap-test".into(),
            part_label: Some("89661-04K50".into()),
            ..Inputs::default()
        }
    }

    fn published() -> Published {
        Published {
            ids: PUBLISHED.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn texts(f: &[Finding]) -> String {
        f.iter().map(|f| f.line()).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn a_donor_with_another_vin_and_b2799_says_what_toyota_still_has_to_do() {
        let mut truck = link("vin=truck,codes=P0113");
        let before = read(&mut truck, &inputs("before")).unwrap();
        assert_eq!(before.vin.as_deref(), Some(crate::simecu::TRUCK_VIN));
        assert!(before.immobilizer_codes.is_empty(), "{:?}", before.codes);
        let mut donor = link("vin=donor");
        let after = read(&mut donor, &inputs("after")).unwrap();
        assert!(!after.immobilizer_codes.is_empty(), "{:?}", after.codes);
        let said = texts(&diff(&before, &after));
        assert!(
            said.contains("VIN differs: Toyota VIN write needed"),
            "{said}"
        );
        assert!(said.contains("B2799: Toyota registration needed"), "{said}");
        assert!(said.contains("ECU communication ID"), "{said}");
        assert!(
            said.contains("key and pairing registration stay Toyota's"),
            "{said}"
        );
        // the whole VIN is never shown
        assert!(
            !said.contains(crate::simecu::TRUCK_VIN) && !said.contains(crate::simecu::DONOR_VIN)
        );
        let lines = before.lines().join("\n");
        assert!(!lines.contains(crate::simecu::TRUCK_VIN), "{lines}");
        // the same ECM again is the same VIN, with nothing to register
        let mut again = link("vin=truck,codes=P0113");
        let same = read(&mut again, &inputs("after")).unwrap();
        let said = texts(&diff(&before, &same));
        assert!(!said.contains("Toyota VIN write needed"), "{said}");
        assert!(!said.contains("registration needed"), "{said}");
    }

    #[test]
    fn a_6mt_part_number_is_not_a_match_for_an_automatic_and_an_unknown_one_is_not_either() {
        let fam = families();
        assert_eq!(fam.len(), 2, "the families file parses");
        assert!(classify("89661-04K50", "89661-04K55", &fam).matches());
        assert!(classify("89661-04k50", "8966104K53", &fam).matches());
        let six = classify("89661-04K52", "89661-04K61", &fam);
        assert!(!six.matches(), "{six:?}");
        assert!(six.words().contains("NOT a match") && six.words().contains("T-SB-0043-20"));
        let odd = classify("89661-04K52", "89661-99999", &fam);
        assert!(
            !odd.matches() && odd.words().contains("no hardware family"),
            "{odd:?}"
        );
        let said = texts(&check_replacement(
            Some("89661-04K52"),
            Some("89661-04K61"),
            None,
            &published(),
            &fam,
        ));
        assert!(
            said.contains("STOP") && said.contains("NOT a match"),
            "{said}"
        );
        // a match is said to be inferred from the bulletins
        let ok = classify("89661-04K50", "89661-04K51", &fam).words();
        assert!(
            ok.contains("inferred") && ok.contains("T-SB-0077-16") && ok.contains("T-SB-0062-18"),
            "{ok}"
        );
    }

    #[test]
    fn a_replacement_needs_a_bench_baseline_and_published_calibration_ids() {
        let fam = families();
        let none = texts(&check_replacement(
            Some("89661-04K50"),
            Some("89661-04K51"),
            None,
            &published(),
            &fam,
        ));
        assert!(
            none.contains("no bench baseline for the replacement"),
            "{none}"
        );
        // an unknown calibration ID is flagged
        let said = texts(&check_calibrations(
            ["BENCH-CAL-OTHER1", "BENCH-CAL-MAIN01"],
            &published(),
        ));
        assert!(
            said.contains("unknown calibration ID \"BENCH-CAL-OTHER1\""),
            "{said}"
        );
        assert!(!said.contains("\"BENCH-CAL-MAIN01\""), "{said}");
        assert!(
            texts(&check_calibrations(["BENCH-CAL-MAIN01"], &published()))
                .contains("every calibration ID")
        );
        // no list at all says it checked nothing
        let unchecked = texts(&check_calibrations(["X"], &Published::default()));
        assert!(unchecked.contains("were not checked"), "{unchecked}");
        assert_eq!(
            Published::parse("ids = [\" A \", \"B\"]").unwrap().ids,
            ["A", "B"]
        );
    }

    #[test]
    fn a_backup_is_checked_in_the_vault_or_warned_about() {
        let mut l = link("vin=truck");
        let mut i = inputs("before");
        i.vault = crate::backup::library().join("no-such-vault-for-swap-tests");
        i.backup_label = Some("truck-ecm".into());
        let s = read(&mut l, &i).unwrap();
        let said = texts(&s.findings());
        assert!(
            said.contains("WARNING") && said.contains("no verified whole backup"),
            "{said}"
        );
        i.backup_label = None;
        let s = read(&mut link("vin=truck"), &i).unwrap();
        assert!(texts(&s.findings()).contains("--backup LABEL"));
    }

    #[test]
    fn the_swap_check_sends_nothing_outside_the_read_allow_list() {
        let mut l = link("vin=truck");
        let mut i = inputs("before");
        // a key module's status read: only an identity read of it goes out
        i.status = vec![
            StatusRead::parse("7C0:7C8:F187").unwrap(),
            StatusRead::parse("7C0:7C8:F1A0").unwrap(),
        ];
        i.scan = vec![Scan {
            name: "smart key".into(),
            tx: 0x7C0,
            rx: 0x7C8,
            ext: None,
        }];
        let s = read(&mut l, &{
            let mut i = i.clone();
            i.fence = crate::fence::Fence::default();
            i
        })
        .unwrap();
        assert!(
            s.notes
                .iter()
                .any(|n| n.contains("F1A0") && n.contains("not an identity read")),
            "{:?}",
            s.notes
        );
        assert!(!l.sent().is_empty());
        for (tx, data) in l.sent() {
            assert!(allowed(data), "{data:02X?} to {tx:?}");
            assert!(!crate::lock::changes_vehicle(data), "{data:02X?}");
        }
        // every kind of change is refused by the guard with nothing sent
        let before = l.sent().len();
        for req in [
            vec![0x10, 0x02],
            vec![0x11, 0x01],
            vec![0x14, 0xFF, 0xFF, 0xFF],
            vec![0x04],
            vec![0x27, 0x01],
            vec![0x2E, 0xF1, 0x90, 0x00],
            vec![0x31, 0x01, 0xFF, 0x00],
            vec![0x34, 0x00],
            vec![0x3D, 0x00],
            vec![0x22, 0xF1, 0x90, 0x22, 0xFD, 0x00],
        ] {
            assert!(l.request(&req).is_err(), "{req:02X?}");
            assert!(l.request_to(0x7E0, 0x7E8, &req).is_err(), "{req:02X?}");
        }
        // an address not named is not asked
        assert!(l.request_to(0x7C4, 0x7CC, &[0x3E, 0x00]).is_err());
        assert_eq!(l.sent().len(), before);
    }

    #[test]
    fn a_fenced_key_module_is_not_asked_for_codes() {
        let mut l = link("vin=truck");
        let mut i = inputs("before");
        i.scan = vec![Scan {
            name: "immobilizer".into(),
            tx: 0x7C0,
            rx: 0x7C8,
            ext: None,
        }];
        let mut fence = crate::fence::Fence::default();
        fence.push(crate::fence::Fenced {
            tx: 0x7C0,
            rx: 0x7C8,
            ext: None,
            kind: crate::fence::Kind::Immobilizer,
            name: "immobilizer".into(),
        });
        i.fence = fence;
        let s = read(&mut l, &i).unwrap();
        assert!(
            s.notes
                .iter()
                .any(|n| n.contains("not asked") && n.contains("fenced")),
            "{:?}",
            s.notes
        );
        assert!(
            l.sent().iter().all(|(tx, _)| *tx != Some(0x7C0)),
            "{:?}",
            l.sent()
        );
    }

    #[test]
    fn records_are_kept_outside_the_repository_and_read_back() {
        let lib = crate::env("HOME")
            .map(PathBuf::from)
            .unwrap()
            .join("swaps-test-1");
        let _ = std::fs::remove_dir_all(&lib);
        let s = read(&mut link("vin=truck"), &inputs("before")).unwrap();
        let p = save_snapshot_in(&lib, &s).unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(p.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
        assert_eq!(newest_in(&lib, "swap-test", "before").unwrap(), s);
        assert!(newest_in(&lib, "swap-test", "after").is_err());
        assert!(newest_in(&lib, "../x", "before").is_err());
        let _ = std::fs::remove_dir_all(&lib);
    }

    #[test]
    fn a_baseline_with_no_calibration_ids_is_blocked() {
        use crate::bench::{Answers, Baseline, Supply};
        let b = Baseline {
            label: "spare".into(),
            taken: "2026-01-01 00:00:00 UTC".into(),
            adapter: "test".into(),
            answers: Answers {
                boot_pin_unconnected: true,
                harness_checked: true,
                current_limit_amps: 2.0,
                port_empty_bluetooth_off: true,
                out_of_any_vehicle: true,
                label_part_number: "89661-04K50".into(),
                meter_volts: None,
                current_draw_amps: None,
            },
            supply: Supply {
                samples: vec![13.5],
                low: 12.0,
                high: 14.5,
                spread_limit: 0.5,
                pid42: None,
            },
            sub_cpu: vec![],
            vin_masked: None,
            modules: vec![],
            identity: vec![],
            rpm: 0.0,
            speed_mph: 0.0,
            codes: Default::default(),
            monitors: vec![],
            laptop: Default::default(),
        };
        let f = check_replacement(
            Some("89661-04K50"),
            Some("89661-04K50"),
            Some(&b),
            &published(),
            &families(),
        );
        let t = texts(&f);
        assert!(t.contains("no calibration IDs"), "{t}");
        assert!(!t.contains("every calibration ID is one of"), "{t}");
        assert!(f.iter().any(|x| x.level == Level::Block));
    }

    #[test]
    fn identical_unknown_label_numbers_say_so() {
        let fit = classify("12345-ABCDE", "12345 abcde", &[]);
        assert!(fit.matches());
        let w = fit.words();
        assert!(
            w.contains("identical label numbers, not in the family list"),
            "{w}"
        );
        assert!(!w.contains("inferred from  "), "{w}");
    }

    #[test]
    fn a_stored_b2799_with_the_same_vin_is_not_new_work() {
        let mut a = read(&mut link("vin=truck"), &inputs("before")).unwrap();
        a.immobilizer_codes = vec!["B2799 (7E8)".into()];
        let same = diff(&a, &a);
        let t = texts(&same);
        assert!(!t.contains("B2799: Toyota registration needed"), "{t}");
        assert!(t.contains("B2799: still stored"), "{t}");
        let mut other = a.clone();
        other.vin = Some("1MADEUPVIN0000001".into());
        assert!(texts(&diff(&a, &other)).contains("B2799: Toyota registration needed"));
        let mut fresh = a.clone();
        fresh.immobilizer_codes.clear();
        assert!(texts(&diff(&fresh, &a)).contains("B2799: Toyota registration needed"));
    }

    #[test]
    fn the_newest_record_is_the_later_one_also_within_one_second_and_a_huge_file_is_refused() {
        let lib = crate::env("HOME")
            .map(PathBuf::from)
            .unwrap()
            .join("swaps-test-2");
        let _ = std::fs::remove_dir_all(&lib);
        let s = read(&mut link("vin=truck"), &inputs("before")).unwrap();
        let mut first = s.clone();
        first.notes = vec!["first".into()];
        let mut second = s.clone();
        second.notes = vec!["second".into()];
        let text = |x: &Snapshot| toml::to_string_pretty(x).unwrap();
        // the same second: `-2` sorts before `.toml` in a plain sort of names
        let dir = lib.join("swap-test");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("before-20260101T000000Z.toml"), text(&first)).unwrap();
        std::fs::write(dir.join("before-20260101T000000Z-2.toml"), text(&second)).unwrap();
        assert_eq!(
            newest_in(&lib, "swap-test", "before").unwrap().notes,
            vec!["second"]
        );
        // a later second beats both
        std::fs::write(dir.join("before-20260101T000001Z.toml"), text(&first)).unwrap();
        assert_eq!(
            newest_in(&lib, "swap-test", "before").unwrap().notes,
            vec!["first"]
        );
        // a huge file is not read
        std::fs::write(
            dir.join("before-20260101T000002Z.toml"),
            vec![b'#'; 2 * 1024 * 1024],
        )
        .unwrap();
        let e = newest_in(&lib, "swap-test", "before").unwrap_err();
        assert!(e.contains("larger than"), "{e}");
        let _ = std::fs::remove_dir_all(&lib);
    }
}
