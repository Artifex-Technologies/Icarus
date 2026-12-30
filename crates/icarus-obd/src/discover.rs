//! Discovery reads (ICA-125): cheap reads that say what a module has, once it is known what the module is. Four reads,
//! each one a read by its standard. A call here reads one module (or makes the one broadcast): nothing in this file
//! goes through a vehicle's modules by itself.
//!
//! - `09 00`: the service 09 info types each OBD-II module offers (`info_types`; SAE J1979), asked of every module at
//!   once on the functional ID, as Icarus asks all of service 09;
//! - `19 0A`: every trouble code a UDS module can set (ISO 14229-1's reportSupportedDTC);
//! - `22 F180` to `22 F1FF`: the identification block, one identifier a request. As I know ISO 14229-1 (from memory,
//!   not from its text), F180-F19F are the standard's own identification values (software and hardware numbers,
//!   versions, supplier, dates), F1A0-F1EF the vehicle maker's and F1F0-F1FF the supplier's. Four are never asked
//!   (`in_block`): the VIN (F190) and the module's serial number (F18C), which module data's gates keep out too
//!   (`capture::IDENTIFYING`), and the two that hold a repair shop's code or a tester's serial number (F198, F19A;
//!   from memory as well). What the others hold is the maker's to say, so a value can still tell one vehicle from
//!   another: a VIN in a value is masked (`Block::masked`), and the rest is shown to whoever ran the read;
//! - `21 00`, `21 20`, `21 40`...: bit maps of the local identifiers a module has, as I understand Toyota's modules to
//!   keep them (`local_map`), and a few neighbors the maps leave out (`neighbors`). Only on a make whose profile says
//!   its modules keep such maps (`Profile::local_id_maps`).
//!
//! **The allow-list** (`allowed`) is default-deny, and it is the only way out of this module: every request made here
//! goes through `Allowed`, a link that passes a request on only when `allowed` names it and it goes to the module the
//! call was vetted for. A request that is not on the list, or one to another module, cannot be sent from here,
//! whatever a function in here, or one it calls in `uds` or `j1979`, asks. On it:
//!
//! | To | Request | How much of it |
//! | --- | --- | --- |
//! | every OBD-II module | `09 00` | those two bytes: no other info type |
//! | one module | `19 0A` | those two bytes: no other sub-function of 19 |
//! | one module | `21 xx` | one local identifier of one byte |
//! | one module | `22 F1xx`, xx from 80 to FF | one identifier; not F18C, F190, F198 or F19A |
//! | one module, in a sweep (`sweep`, ICA-126) | `22 hhll` | one identifier; not FA00-FAFF, F200-F3FF, F18C, F190, F198 or F19A |
//!
//! Each is a request `lock::changes_vehicle` already counts as a read (services 09, 19, 21 and 22), and `allowed` asks
//! it and `uds::check_read_only` once more, so the list can grow by reads only. Nothing else is on it: no session
//! change (10), no security access (27), no write (2E, 3B), no output control (2F, 30), no routine (31), no memory read
//! (23), no transfer (34-37), and no tester present, which these reads do not need.
//!
//! **Who is asked** (`Vehicle::kept_to_identity`, before anything is sent). A module gets these reads only when it is
//! known what it is, and it is none of the kinds kept to identity:
//! - known: the vehicle's profile (built in, or my file for the make) names its address, or its file in the vehicle's
//!   module-data set gives it a kind. An address nobody has named could be an immobilizer or a smart-key module that no
//!   list knows of, so it is sent nothing here, on every make, and the reason says how to name it;
//! - not an airbag or occupant module, an immobilizer, smart-key or certification module, by module data's gates
//!   (`moddata::Gates`) and the key modules' fence, nor one that calls itself any of those in the identity values just
//!   read from it (`actuator::airbag_name`, `fence::Kind::of`), nor a module of unknown kind where module data's
//!   caution holds (the make's profile names no airbag module, 29-bit CAN). There is no list of modules here;
//! - not a gateway's request ID asked without an address byte: where a profile or the fence has a module behind an ID
//!   by an address byte, a request there without one is no one module's;
//! - where the VIN says one make and another is named by hand, the gates of both hold.
//!
//! What Icarus already reads of every module (its identity, its codes) is not this file's and stays as it was. Then,
//! for each read (`Vehicle::plan`): a chassis or driver-assist module has its identification block and its local
//! identifiers read only by the identifiers its own module-data file lists (`Gates::sweep`, ICA-100), while `19 0A` is
//! one request without an identifier, as the code read Icarus already makes of such a module is; the request ID must be
//! one module's (never 7DF, never an answer ID); and a module is reached as module data reaches one
//! (`moddata::reachable`, and no 29-bit module): 11-bit CAN on the main bus, behind a gateway by its own address byte (`uds::at`); 29-bit
//! IDs, K-line and a second bus are refused with that reason.
//!
//! `09 00` goes to no one module, so no module's gate is asked for it: it is the broadcast every OBD-II read of Icarus
//! already is.
//!
//! **Paced and bounded.** Every read waits on the caller's `moddata::Pacer`: at least its gap (50 ms or more) after
//! the answer before (the first one after whatever the caller read just before, `Pacer::begin`), a busy module slowed
//! down, nothing asked once reading must stop (Ctrl+C, a recording that owns the adapter) or once the module left
//! three reads in a row unanswered (the pacer's rule: no loop on a silent module). One read is one request, and a
//! second when the module refuses in a way that would be kept ("not there", locked, not in this session): a refusal
//! names no identifier and could be a late answer to the read before, so, as module data does, it is asked once more
//! and believed only when it comes again. More go out only where `uds` asks again (a module still working on its
//! answer, 7F 78, or busy, 7F 21: four sends at most, 300 ms apart; a late answer to an earlier read: once more).
//! Those come out of a call's spare (`SPARE`): `Allowed` counts every request it passes and refuses the next once the
//! call's budget is spent. So the most one module is sent:
//!
//! | Read | Identifiers | Requests at most |
//! | --- | --- | --- |
//! | the codes it can set | 1 | 8 (`CODES_MAX`) |
//! | the identification block | 124 | 264 (`BLOCK_MAX`) |
//! | the local identifiers | 8 bit maps and 16 neighbors | 64 (`LOCAL_MAX`) |
//! | `module`, all three | | 336 (`MODULE_MAX`) |
//!
//! **A refusal is a result** (`Got`), kept beside its identifier and never asked around: not there (11, 12, 31);
//! there but locked (33: no security access follows, which the allow-list could not send anyway); refused for now
//! (22 and the rest). A read ends early, with what it has, when the module is still busy after `uds`'s four tries (the
//! reads of that module that would follow are then not started), when it refuses the service itself (11, 7F), or when
//! it refuses three reads in a row the same way for now (`SAME_REFUSALS`: a condition that will not change by asking
//! on).
//!
//! **Nothing is kept here.** Results go back to the caller. What each request did reaches the vehicle's record the way
//! every request to one module does (`Link::take_outcomes`, `record::merge`: an answer's length or a refusal's code),
//! under that record's rules: nothing for a guest's vehicle, a replayed capture or a blank VIN, the simulated
//! vehicle's in Icarus's state folder. The same record spares a later call the reads refused for good.

use crate::elm::{Answer, ObdError, Protocol};
use crate::fence::Fence;
use crate::j1979::{self, PerModule};
use crate::link::{Link, Reach};
use crate::moddata::{self, Gates, Key, Loaded, Outcome, Pacer, Sweep};
use crate::snapshot;
use crate::uds::{self, DataAnswer, ModuleDtc};
use crate::vehicles::{ModuleAddr, Profile};
use icarus_core::moddata::{capture, ModuleDef};
use std::ops::RangeInclusive;

/// The identification block: data identifiers F180 to F1FF.
pub const BLOCK: RangeInclusive<u16> = 0xF180..=0xF1FF;

/// The identifiers of the block that hold a repair shop's code or a tester's serial number, as I know ISO 14229-1's
/// table (from memory, not from its text): F198, the repair shop's code or the tester's serial number, and F19A, the
/// same for a calibration. They say who worked on the vehicle, which is nothing a module's contents are found by, so
/// they are not asked.
const SHOP: [u16; 2] = [0xF198, 0xF19A];

/// The requests a call may send beyond its reads and their confirmations: the times `uds` asks again (a module busy or
/// still working on its answer, a late answer).
pub const SPARE: usize = 16;
/// The most requests the codes a module can set take: `19 0A` and its confirmation, each asked again while the module
/// is busy.
pub const CODES_MAX: usize = 2 * uds::WINDOW_SENDS;
/// The identifiers of the identification block that are read: the block without the four `in_block` leaves out.
pub const BLOCK_READS: usize = 124;
/// The most requests the identification block takes: each identifier and its confirmation, and the spare.
pub const BLOCK_MAX: usize = 2 * BLOCK_READS + SPARE;
/// The bit maps there can be: 00, 20, 40... E0.
pub const MAPS: usize = 8;
/// The most neighbors asked beyond what the bit maps list.
pub const MAX_NEIGHBORS: usize = 16;
/// The most requests the local identifiers take: each map and neighbor and its confirmation, and the spare.
pub const LOCAL_MAX: usize = 2 * (MAPS + MAX_NEIGHBORS) + SPARE;
/// The most requests `module` sends a module: its three reads together.
pub const MODULE_MAX: usize = CODES_MAX + BLOCK_MAX + LOCAL_MAX;
/// How many reads in a row refused the same way for now (conditions not correct, a wrong length...) end a read: the
/// module's reason will not change by asking the next identifier.
pub const SAME_REFUSALS: usize = 3;

/// The pacer's key for the functional request: no module's ID.
const FUNCTIONAL: u32 = 0x7DF;

/// Who a request goes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum To {
    /// Every OBD-II module at once (the functional ID: 7DF, or 18DB33F1 on 29-bit CAN).
    Every,
    /// One module, at its own request ID.
    One,
    /// One module, in an identifier sweep (`sweep`, ICA-126): what `One` allows, and `22` of any identifier but the
    /// ones `never_swept` names.
    Swept,
}

/// The data identifiers a sweep never asks (ICA-126), whatever else it may: FA00-FAFF and F200-F3FF (ranges where I
/// take the maker's own, security-related or programming-related identifiers to live, so none is ever read), the VIN
/// and the serial number (`capture::IDENTIFYING`) and the shop's two (`SHOP`).
pub fn never_swept(did: u16) -> bool {
    (0xFA00..=0xFAFF).contains(&did)
        || (0xF200..=0xF3FF).contains(&did)
        || capture::IDENTIFYING.iter().any(|(d, _)| *d == did)
        || SHOP.contains(&did)
}

/// Whether discovery reads identifier `did` of the identification block: F180 to F1FF without the VIN and the module's
/// serial number (`capture::IDENTIFYING`: F190, F18C) and without the shop's identifiers (`SHOP`: F198, F19A).
fn in_block(did: u16) -> bool {
    BLOCK.contains(&did)
        && !capture::IDENTIFYING.iter().any(|(d, _)| *d == did)
        && !SHOP.contains(&did)
}

fn hex(data: &[u8]) -> String {
    data.iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The allow-list: whether discovery may send `data` to `to`, with the reason when it may not. Default-deny: the four
/// reads at the top of this file, byte for byte, and nothing else. A request on the list must also be one
/// `lock::changes_vehicle` counts as a read and `uds::check_read_only` lets out, so a write put on the list by
/// mistake would still be refused here.
pub fn allowed(to: To, data: &[u8]) -> Result<(), String> {
    let listed = match (to, data) {
        (To::Every, [0x09, 0x00]) | (To::One | To::Swept, [0x19, 0x0A] | [0x21, _]) => true,
        (To::One, [0x22, hi, lo]) => in_block(u16::from_be_bytes([*hi, *lo])),
        (To::Swept, [0x22, hi, lo]) => !never_swept(u16::from_be_bytes([*hi, *lo])),
        _ => false,
    };
    if listed && !crate::lock::changes_vehicle(data) && uds::check_read_only(data).is_ok() {
        return Ok(());
    }
    Err(format!(
        "discovery sends only its own reads (09 00 to every module; 19 0A, 21 and one local identifier, or 22 and one \
         identifier from F180 to F1FF but the VIN, the serial number and the shop's two, to one module), not {} to {}",
        if data.is_empty() {
            "an empty request".into()
        } else {
            hex(data)
        },
        match to {
            To::Every => "every module",
            To::One | To::Swept => "one module",
        }
    ))
}

/// Where a call's requests go: the one destination it was vetted for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dest {
    /// Every OBD-II module at once.
    Every,
    /// One module: its request ID, its answer ID, and its address byte when it is behind a gateway.
    One { tx: u32, rx: u32, ext: Option<u8> },
}

impl Dest {
    fn words(self) -> String {
        match self {
            Dest::Every => "every module".into(),
            Dest::One { tx, rx, ext } => format!(
                "{tx:03X}{} (answering from {rx:03X})",
                ext.map(|a| format!(".{a:02X}")).unwrap_or_default()
            ),
        }
    }
}

/// The only link discovery sends through. It passes a request on when `allowed` names it, it goes to the destination
/// this call was vetted for (the same request ID, answer ID and address byte, or every module) and the call's budget
/// is not spent; it refuses it otherwise, with nothing sent. A probe (`Link::probe`) is tester present, which is not
/// on the list, so it is refused as any other request is; no other bus is switched to, and no address byte but the
/// call's own is set.
struct Allowed<'l> {
    link: &'l mut dyn Link,
    dest: Dest,
    /// The address byte set on the link now, through this one.
    ext: Option<u8>,
    /// The requests this call may still send.
    left: usize,
    /// Why this link itself refused a request, in plain words, until the caller takes it.
    refusal: Option<String>,
    /// An identifier sweep's link (`To::Swept`): `22` of identifiers beyond the identification block is on its list.
    sweeping: bool,
}

impl<'l> Allowed<'l> {
    fn new(link: &'l mut dyn Link, dest: Dest, budget: usize) -> Allowed<'l> {
        Allowed {
            link,
            dest,
            ext: None,
            left: budget,
            refusal: None,
            sweeping: false,
        }
    }

    fn refuse(&mut self, why: String) -> ObdError {
        self.refusal = Some(why.clone());
        ObdError::Adapter(why)
    }

    /// Lets `data` go to `to` (with the address byte set now, for one module), or says why not.
    fn pass(&mut self, to: Dest, data: &[u8]) -> Result<(), ObdError> {
        let kind = match to {
            Dest::Every => To::Every,
            Dest::One { .. } if self.sweeping => To::Swept,
            Dest::One { .. } => To::One,
        };
        if let Err(why) = allowed(kind, data) {
            return Err(self.refuse(why));
        }
        if to != self.dest {
            let why = format!(
                "discovery sends this call's requests to {} only, not to {}",
                self.dest.words(),
                to.words()
            );
            return Err(self.refuse(why));
        }
        if self.left == 0 {
            return Err(self.refuse(
                "the requests this call may send are spent (a module that keeps answering busy, or late)".into(),
            ));
        }
        self.left -= 1;
        Ok(())
    }

    /// An error of this link in words: its own refusal plainly, anything else as the link under it says it.
    fn said(&mut self, e: ObdError) -> String {
        self.refusal.take().unwrap_or_else(|| e.to_string())
    }
}

impl Link for Allowed<'_> {
    fn request(&mut self, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        self.pass(Dest::Every, data)?;
        self.link.request(data)
    }
    fn request_to(&mut self, tx: u32, rx: u32, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        let ext = self.ext;
        self.pass(Dest::One { tx, rx, ext }, data)?;
        self.link.request_to(tx, rx, data)
    }
    fn protocol(&self) -> Protocol {
        self.link.protocol()
    }
    fn adapter(&self) -> String {
        self.link.adapter()
    }
    fn voltage(&mut self) -> Option<f64> {
        self.link.voltage()
    }
    fn set_ext(&mut self, ext: Option<u8>) -> Result<(), ObdError> {
        let own = match self.dest {
            Dest::One { ext, .. } => ext,
            Dest::Every => None,
        };
        if ext.is_some() && ext != own {
            let why = format!(
                "discovery sends this call's requests to {} only, not behind another address byte",
                self.dest.words()
            );
            return Err(self.refuse(why));
        }
        self.link.set_ext(ext)?;
        self.ext = ext;
        Ok(())
    }
}

/// What one read came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Got {
    /// The data after the request's echo.
    Data(Vec<u8>),
    /// `7F <service> <code>`.
    Refused(u8),
    /// No answer.
    Silent,
    /// Not sent, and why (the module refused it earlier in this session).
    NotAsked(String),
    /// The link, or the answer, failed.
    Failed(String),
}

impl From<DataAnswer> for Got {
    fn from(a: DataAnswer) -> Got {
        match a {
            DataAnswer::Data(d) => Got::Data(d),
            DataAnswer::Refused(c) => Got::Refused(c),
            DataAnswer::Silent => Got::Silent,
        }
    }
}

impl Got {
    /// Whether what was asked for is there: yes when it answered, and when the module keeps it behind security access
    /// (33: there, locked); no when the module says it has no such service, sub-function or identifier (11, 12, 31);
    /// not told by anything else (busy, a condition not met, silence).
    pub fn exists(&self) -> Option<bool> {
        match self {
            Got::Data(_) | Got::Refused(0x33) => Some(true),
            Got::Refused(c) if crate::record::lasting(*c) => Some(false),
            _ => None,
        }
    }

    /// In words.
    pub fn words(&self) -> String {
        match self {
            Got::Data(d) => format!(
                "answered, {} byte{}",
                d.len(),
                if d.len() == 1 { "" } else { "s" }
            ),
            Got::Refused(0x33) => {
                "exists, locked (security access denied; Icarus unlocks nothing)".into()
            }
            Got::Refused(c @ (0x21 | 0x78)) => format!(
                "still busy after {} tries (7F {c:02X}: {})",
                uds::WINDOW_SENDS,
                uds::nrc(*c)
            ),
            Got::Refused(c) if crate::record::lasting(*c) => {
                format!("not there (7F {c:02X}: {})", uds::nrc(*c))
            }
            Got::Refused(c) => format!("refused for now (7F {c:02X}: {})", uds::nrc(*c)),
            Got::Silent => "no answer".into(),
            Got::NotAsked(why) => format!("not asked: {why}"),
            Got::Failed(e) => format!("failed: {e}"),
        }
    }

    /// As the pacer counts it.
    fn outcome(&self) -> Outcome {
        match self {
            Got::Data(_) => Outcome::Values(Vec::new()),
            Got::Refused(c) => Outcome::Refused(*c),
            Got::Silent => Outcome::Silent,
            Got::NotAsked(why) => Outcome::Skipped(why.clone()),
            Got::Failed(e) => Outcome::Failed(e.clone()),
        }
    }
}

/// "7C0", "750.40", "18DA30F1".
fn label(m: &ModuleAddr) -> String {
    snapshot::head(m).label()
}

/// What the gates go by on one vehicle.
#[derive(Clone, Copy)]
pub struct Vehicle<'a> {
    pub profiles: &'a [Profile],
    /// The vehicle's make (a profile's id), when it is known: the VIN's, else the one named by hand.
    pub make: Option<&'a str>,
    /// A second make whose gates hold as well: the one named by hand when the VIN says another.
    pub also: Option<&'a str>,
    /// The module-data set chosen for the vehicle (`Loaded::on_vehicle`), when there is one: its file for a module says
    /// what the module is, and what of a chassis or driver-assist module may be read.
    pub set: Option<&'a Loaded>,
    /// The key modules' fence as it stands (`fence::current`).
    pub fence: &'a Fence,
    /// The vehicle's VIN, when it was read: a value of the identification block that holds it is masked.
    pub vin: Option<&'a str>,
}

impl<'a> Vehicle<'a> {
    /// The makes whose gates hold: the vehicle's (None when it is not known, which has gates of its own), and the
    /// second one when it is another.
    fn makes(&self) -> Vec<Option<&'a str>> {
        match self.also {
            Some(a) if !self.make.is_some_and(|m| m.eq_ignore_ascii_case(a)) => {
                vec![self.make, Some(a)]
            }
            _ => vec![self.make],
        }
    }

    fn profile(&self, make: &str) -> Option<&'a Profile> {
        self.profiles
            .iter()
            .find(|p| p.id.eq_ignore_ascii_case(make))
    }

    /// The reason as one make's gates give it, saying which make's when two hold.
    fn by(&self, make: Option<&str>, why: String) -> String {
        match make {
            Some(m) if self.makes().len() > 1 => format!("by the {m} profile's gates: {why}"),
            _ => why,
        }
    }

    /// Why the module at `m` gets none of discovery's reads, if it gets none (the rules at the top of this file under
    /// "Who is asked"). `says` is what the module said of itself in the identity values just read from it (none when
    /// they were not read): a module that calls itself an airbag, occupant or key module is one, whatever the lists
    /// say. Nothing is sent to find out.
    pub fn kept_to_identity(&self, m: &ModuleAddr, says: &[&str]) -> Option<String> {
        for said in says {
            if crate::actuator::airbag_name(said) {
                return Some(format!(
                    "it calls itself {said:?}, which reads as an airbag or occupant module: identity only"
                ));
            }
            if let Some(kind) = crate::fence::Kind::of("", said) {
                return Some(format!(
                    "it calls itself {said:?}, which reads as the {} module: identity only",
                    kind.word()
                ));
            }
        }
        let how = "discovery asks only a module it knows";
        let kind_in_set =
            snapshot::file(self.set, m).is_some_and(|d| !d.module.kind.trim().is_empty());
        let set = match self.set {
            Some(s) => format!("the module-data set {:?} gives it no kind", s.set.name),
            None => "it has no file in a module-data set of this vehicle's".to_string(),
        };
        if self.make.is_none() && !kind_in_set {
            // with no make nothing says what the module is: an airbag or key module by its address or its name is
            // said as that, anything else by what would settle it
            let mut gates = Gates::for_make(self.profiles, None);
            gates.fence_also(self.fence);
            return Some(
                gates
                    .identity_only(&snapshot::head(m))
                    .unwrap_or_else(|| {
                        format!(
                            "what {} is, is not known: this vehicle's make is not known (--make NAME names it), and \
                             {set}; {how}",
                            label(m)
                        )
                    }),
            );
        }
        for make in self.makes() {
            if let Some(why) = snapshot::refused(self.profiles, make, m, self.set, self.fence) {
                return Some(self.by(make, why));
            }
        }
        if m.ext.is_none() {
            // by either of its IDs, and whatever sits behind it: a request without an address byte is heard by every
            // module behind a gateway
            let fenced = self.fence.on_id(m.tx).or_else(|| self.fence.on_id(m.rx()));
            if let Some(f) = fenced {
                return Some(format!("{} is fenced: identity only", f.describe()));
            }
            let behind = self.profiles.iter().find_map(|p| {
                p.modules
                    .iter()
                    .find(|a| a.tx == m.tx && a.ext.is_some())
                    .map(|a| (p, a))
            });
            if let Some((p, a)) = behind {
                return Some(format!(
                    "{:03X} is a gateway's request ID: the {} profile has {} behind it ({}), so a request without an \
                     address byte is no one module's (name the module by its address byte, as in {})",
                    m.tx,
                    p.id,
                    a.name,
                    label(a),
                    label(a)
                ));
            }
        }
        if kind_in_set {
            return None;
        }
        self.makes().into_iter().flatten().find_map(|mk| {
            let named = self.profile(mk).is_some_and(|p| {
                p.modules
                    .iter()
                    .any(|a| a.tx == m.tx && a.ext == m.ext)
            });
            (!named).then(|| {
                crate::folders::words(&format!(
                    "what {at} is, is not known: the {mk} profile names no module at {at}, and {set}; {how} (name it \
                     as a [[module]] in the {mk} file under ~/.config/icarus/vehicles, or give its file in the \
                     module-data set a kind, once you know what it is)",
                    at = label(m)
                ))
            })
        })
    }

    /// What discovery may read of the module at `m` through a link that reaches `reach`, or why nothing: for a sweep
    /// of `service` identifiers in `range`, every one or only those the module's own file lists (`Gates::sweep`); for
    /// a read without an identifier (`sweep` None), `Sweep::Whole`. Under the gates of each make that holds. Nothing
    /// is sent to find out.
    fn plan(
        &self,
        reach: Reach,
        m: &ModuleAddr,
        says: &[&str],
        sweep: Option<(u8, RangeInclusive<u16>)>,
    ) -> Result<Sweep, String> {
        if let Some(why) = self.kept_to_identity(m, says) {
            return Err(why);
        }
        let bare = ModuleDef {
            format: 1,
            file: String::new(),
            module: snapshot::head(m),
            requests: Vec::new(),
        };
        let file = snapshot::file(self.set, m);
        if let (Some(s), Some(f)) = (self.set, file) {
            if f.module.rx() != m.rx() {
                return Err(format!(
                    "the module-data set {:?} has {} answering from {:03X}, not {:03X}",
                    s.set.name,
                    bare.module.label(),
                    f.module.rx(),
                    m.rx()
                ));
            }
        }
        // as the caller, the set's file and each profile describe it: on the main bus, an ID width the link carries
        let entries = self.makes().into_iter().flatten().filter_map(|mk| {
            self.profile(mk)?
                .modules
                .iter()
                .find(|a| a.tx == m.tx && a.ext == m.ext)
        });
        for described in std::iter::once(m).chain(entries) {
            // module data reads one of these (ICA-304); a sweep of unknown identifiers does not go to it yet
            if described.is_29bit() {
                return Err("not reachable yet: 29-bit CAN IDs".into());
            }
            moddata::reachable(&ModuleDef {
                format: 1,
                file: String::new(),
                module: snapshot::head(described),
                requests: Vec::new(),
            })?;
            if let Some(why) = described.unreachable(reach) {
                return Err(why.into());
            }
        }
        if let Some(f) = file {
            moddata::reachable(f)?;
        }
        let judged = file.unwrap_or(&bare);
        let mut out = Sweep::Whole;
        for make in self.makes() {
            let mut gates = match self.set {
                Some(s) => Gates::for_vehicle(self.profiles, &s.modules, &s.set.make, make),
                None => Gates::for_vehicle(
                    self.profiles,
                    std::slice::from_ref(&bare),
                    make.unwrap_or(""),
                    make,
                ),
            };
            gates.fence_also(self.fence);
            let one = match &sweep {
                Some((service, range)) => gates.sweep(judged, *service, range.clone()),
                None => gates.module_refused(judged).map_or(Ok(Sweep::Whole), Err),
            };
            out = out.stricter(one.map_err(|why| self.by(make, why))?);
        }
        Ok(out)
    }

    /// Why the bit maps of local identifiers are not walked on this vehicle, if they are not: its make is not known, or
    /// a make that holds for it has no `local_id_maps` in its profile. Four bytes at local identifier 00 are a map only
    /// where the make keeps such maps.
    fn no_maps(&self) -> Option<String> {
        self.makes().into_iter().find_map(|make| {
            let Some(mk) = make else {
                return Some(
                    "this vehicle's make is not known (--make NAME names it), so neither is whether its modules keep \
                     bit maps of their local identifiers"
                        .to_string(),
                );
            };
            (!self.profile(mk).is_some_and(|p| p.local_id_maps)).then(|| {
                format!(
                    "the {mk} profile does not say this make's modules keep bit maps of their local identifiers \
                     (local_id_maps = true in the make's file, where they do)"
                )
            })
        })
    }
}

/// "780: its identification block (22 F180-F1FF) is not read (airbag module: identity only); nothing was sent to it".
fn kept_off(m: &ModuleAddr, what: &str, why: &str) -> String {
    format!("{}: {what} ({why}); nothing was sent to it", label(m))
}

/// The same when the reads of this module ended before this one: nothing was sent for it.
fn not_started(m: &ModuleAddr, what: &str, why: &str) -> String {
    format!("{}: {what} ({why}); nothing was sent for it", label(m))
}

/// One of the reads a module is asked.
#[derive(Clone, Copy)]
enum Ask {
    /// `19 0A`.
    Codes,
    /// `21 xx` or `22 xxxx`: the service and the identifier.
    Ident(u8, u16),
}

/// One read's requests to one module: paced, counted, and ended for good by what `ended` says.
struct Call<'a> {
    link: Allowed<'a>,
    pacer: &'a mut Pacer,
    tx: u32,
    rx: u32,
    ext: Option<u8>,
    /// "7C0", "750.40": the module in this call's own words.
    label: String,
    /// The refusal for now the reads before this one ended on, and how many in a row.
    same: (u8, usize),
    /// Why nothing more is asked in this call, once that is so.
    ended: Option<String>,
    /// Why nothing more is asked of this module by the reads that follow this one, once that is so: it is still busy,
    /// it stopped answering, reading must stop, or the link failed.
    halt: &'a mut Option<String>,
    /// How many reads in a row refused the same way for now end the call (`SAME_REFUSALS`; a sweep's own, longer one).
    same_limit: usize,
    /// A sweep's rule (ICA-126): a refusal that would be kept is asked once more only after a silence, as `fetch_request`
    /// does; ICA-125's own reads ask it always.
    after_silence_only: bool,
}

impl<'a> Call<'a> {
    fn new(
        link: &'a mut dyn Link,
        pacer: &'a mut Pacer,
        m: &ModuleAddr,
        budget: usize,
        halt: &'a mut Option<String>,
    ) -> Self {
        let dest = Dest::One {
            tx: m.tx,
            rx: m.rx(),
            ext: m.ext,
        };
        Call {
            link: Allowed::new(link, dest, budget),
            pacer,
            tx: m.tx,
            rx: m.rx(),
            ext: m.ext,
            label: label(m),
            same: (0, 0),
            ended: None,
            halt,
            same_limit: SAME_REFUSALS,
            after_silence_only: false,
        }
    }

    /// This call as an identifier sweep's (`sweep`, ICA-126): its link also passes `22` of the identifiers `never_swept`
    /// leaves in, and it ends only after `same_limit` reads in a row refused the same way for now.
    fn sweeping(mut self, same_limit: usize) -> Self {
        self.link.sweeping = true;
        self.same_limit = same_limit;
        self.after_silence_only = true;
        self
    }

    /// Ends this call, and the reads of this module that would follow it.
    fn halt(&mut self, why: String) {
        *self.halt = Some(why.clone());
        self.ended = Some(why);
    }

    /// One read, paced: what it came to, or None when the call had ended before it (nothing was sent for it). A read
    /// can end the call itself, which the next one finds.
    ///
    /// A refusal that would be kept (for the session by the pacer, as "not there" in the vehicle's record) is asked
    /// once more, after the gap, and believed only when the module refuses again: it names no identifier, so it could
    /// be a late answer to the read before (module data's rule, `moddata::fetch_request`).
    fn read(&mut self, ask: Ask) -> Option<Got> {
        self.read_confirming(ask, false)
    }

    /// `read`; with `confirming`, the request confirms a refusal that would be kept which an earlier read got (`known`),
    /// so it is sent once and what it brings is believed.
    fn read_confirming(&mut self, ask: Ask, confirming: bool) -> Option<Got> {
        if !self.going() {
            return None;
        }
        let k = self.key(ask);
        if let Err(o) = self.pacer.before(k, None) {
            return Some(Got::NotAsked(match o {
                Outcome::Skipped(why) => why,
                other => other.describe(),
            }));
        }
        let mut got = self.send(ask);
        if !confirming
            && matches!(got, Got::Refused(c) if moddata::lasting_refusal(c))
            && (!self.after_silence_only || self.pacer.after_no_answer((self.tx, self.ext)))
        {
            self.pacer.again(k);
            got = self.send(ask);
        }
        self.pacer.after(k, &got.outcome());
        Some(self.judge(k.1, got))
    }

    /// What a read of this module just before the call (its identity read) brought for `ask`, taken as this call's
    /// answer with nothing sent: counted by the pacer as a read's answer (three silences in a row end the module's
    /// reads) and judged as one (`judge`). A refusal that would be kept is believed only when the module refuses
    /// again, as in `read`: one request confirms it. None when the call has ended.
    fn known(&mut self, ask: Ask, got: Got) -> Option<Got> {
        if matches!(got, Got::Refused(c) if moddata::lasting_refusal(c)) {
            return self.read_confirming(ask, true);
        }
        if !self.going() {
            return None;
        }
        let k = self.key(ask);
        self.pacer.after(k, &got.outcome());
        Some(self.judge(k.1, got))
    }

    /// The pacer's key for `ask` of this call's module.
    fn key(&self, ask: Ask) -> Key {
        let place = (self.tx, self.ext);
        match ask {
            Ask::Codes => (place, 0x19, 0x0A),
            Ask::Ident(service, ident) => (place, service, ident),
        }
    }

    /// Whether the call goes on: not ended, reading not to stop, and the module not gone silent (which ends the call
    /// and the module's reads after it).
    fn going(&mut self) -> bool {
        if self.ended.is_some() {
            return false;
        }
        let stop = self.pacer.stopped().or_else(|| {
            self.pacer.gone((self.tx, self.ext)).map(|_| {
                format!(
                    "{} left three reads in a row unanswered (ignition off?)",
                    self.label
                )
            })
        });
        if let Some(why) = stop {
            self.halt(why);
            return false;
        }
        true
    }

    /// What `got`, the answer to a read of `service`, does to the call: a busy module, a failed link, a refusal of the
    /// service itself or the same refusal for now `SAME_REFUSALS` times in a row ends it.
    fn judge(&mut self, service: u8, got: Got) -> Got {
        let for_now = match got {
            Got::Refused(c) if !moddata::lasting_refusal(c) && !matches!(c, 0x21 | 0x78) => Some(c),
            _ => None,
        };
        self.same = match for_now {
            Some(c) if self.same.0 == c => (c, self.same.1 + 1),
            Some(c) => (c, 1),
            None => (0, 0),
        };
        match &got {
            // this link's own refusal (the budget) ends the call; a failure of the link under it, the module's reads
            Got::Failed(e) => match self.link.refusal.take() {
                Some(own) => self.ended = Some(own),
                None => self.halt(e.clone()),
            },
            Got::Refused(0x21 | 0x78) => self.halt(format!("{} was {}", self.label, got.words())),
            Got::Refused(c @ (0x11 | 0x7F)) => {
                self.ended = Some(format!(
                    "{} refuses service {service:02X} altogether ({})",
                    self.label,
                    uds::nrc(*c)
                ))
            }
            Got::Refused(c) if self.same.1 >= self.same_limit => {
                self.ended = Some(format!(
                    "{} refused {} reads in a row the same way (7F {c:02X}: {})",
                    self.label,
                    self.same_limit,
                    uds::nrc(*c)
                ))
            }
            _ => {}
        }
        got
    }

    /// The request itself, through the allow-list and with the module's address byte when it is behind a gateway.
    fn send(&mut self, ask: Ask) -> Got {
        let (tx, rx, nap) = (self.tx, self.rx, self.pacer.nap());
        let asked = uds::at(&mut self.link, self.ext, |l| match ask {
            Ask::Codes => uds::supported_dtcs(l, tx, rx, &mut |d| nap(d)),
            Ask::Ident(service, ident) => {
                uds::read_data_with(l, tx, rx, service, ident, &mut |d| nap(d))
            }
        });
        match asked {
            Ok(a) => Got::from(a),
            Err(e) => {
                let own = self.link.refusal.clone();
                Got::Failed(own.unwrap_or_else(|| e.to_string()))
            }
        }
    }
}

/// The service 09 info types each OBD-II module offers (`09 00`; `j1979::info_type_name` names them), read once, paced,
/// through the allow-list. No module's gate is asked: it goes to every module at once, as all of service 09 does.
pub fn info_types(link: &mut dyn Link, pacer: &mut Pacer) -> Result<PerModule<Vec<u8>>, String> {
    let k: Key = ((FUNCTIONAL, None), 0x09, 0x00);
    if let Some(why) = pacer.stopped() {
        return Err(why);
    }
    pacer.begin();
    pacer.before(k, None).map_err(|o| o.describe())?;
    let mut link = Allowed::new(link, Dest::Every, 1);
    let read = j1979::info_types(&mut link);
    pacer.after(
        k,
        &match &read {
            Ok(types) if types.is_empty() => Outcome::Silent,
            Ok(_) => Outcome::Values(Vec::new()),
            Err(e) => Outcome::Failed(e.to_string()),
        },
    );
    read.map_err(|e| link.said(e))
}

/// What `19 0A` came to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Codes {
    pub got: Got,
    /// The status bits the module supports and every code it can set, when it answered in `59 0A`'s layout
    /// (`uds::parse_supported_dtcs`).
    pub supported: Option<(u8, Vec<ModuleDtc>)>,
}

impl Codes {
    /// As lines of text.
    pub fn lines(&self) -> Vec<String> {
        match &self.supported {
            Some((availability, codes)) => {
                let list: Vec<String> = codes
                    .iter()
                    .map(|c| match c.failure_type {
                        Some(f) => format!("{}-{f:02X}", c.code),
                        None => c.code.clone(),
                    })
                    .collect();
                let mut out = vec![format!(
                    "{} (19 0A; status bits it supports: {availability:02X})",
                    list.len()
                )];
                if !list.is_empty() {
                    out.push(list.join(" "));
                }
                out
            }
            None if matches!(self.got, Got::Data(_)) => {
                vec!["19 0A: an answer Icarus could not read".into()]
            }
            None => vec![format!("19 0A: {}", self.got.words())],
        }
    }
}

/// Every trouble code the UDS module at `m` can set (`19 0A`): one read, paced; `CODES_MAX` requests at most. Err when
/// the gates refuse the module, or the reads of this module have ended (`halt`), with nothing sent.
fn codes_it_can_set(
    link: &mut dyn Link,
    pacer: &mut Pacer,
    v: &Vehicle,
    (m, says): (&ModuleAddr, &[&str]),
    halt: &mut Option<String>,
) -> Result<Codes, String> {
    let what = "the codes it can set (19 0A) are not read";
    v.plan(link.reach(), m, says, None)
        .map_err(|why| kept_off(m, what, &why))?;
    if let Some(why) = halt.as_deref() {
        return Err(not_started(m, what, why));
    }
    let mut call = Call::new(link, pacer, m, CODES_MAX, halt);
    let got = match call.read(Ask::Codes) {
        Some(got) => got,
        None => Got::NotAsked(call.ended.unwrap_or_default()),
    };
    let supported = match &got {
        Got::Data(d) => uds::parse_supported_dtcs(d),
        _ => None,
    };
    Ok(Codes { got, supported })
}

/// The identification block as read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Block {
    /// Each identifier asked and what it did, in order. A VIN in a value is masked (`masked`).
    pub asked: Vec<(u16, Got)>,
    /// The identifiers whose value held a VIN, which is masked in `asked` (each byte `*`): the vehicle's own VIN, or
    /// any run of 17 or more VIN characters (`capture::mask_vin_runs`, the rule a session's recording masks by).
    pub masked: Vec<u16>,
    /// Only the identifiers the module's own file lists were asked: a chassis or driver-assist module.
    pub listed_only: bool,
    /// Why the read ended with identifiers still to ask, when it did.
    pub ended: Option<String>,
}

impl Block {
    /// As lines of text: how many answered, each identifier that is there with its value (text where it is printable,
    /// hex otherwise), each that is neither there nor plainly absent with what it did, and the absent ones counted.
    pub fn lines(&self) -> Vec<String> {
        let answered = self
            .asked
            .iter()
            .filter(|(_, g)| matches!(g, Got::Data(_)))
            .count();
        let mut out = vec![format!(
            "22 F180-F1FF: {answered} of {} asked answered{}",
            self.asked.len(),
            if self.listed_only {
                " (only the identifiers its module-data file lists: a chassis or driver-assist module)"
            } else {
                ""
            }
        )];
        let mut absent = 0;
        for (did, got) in &self.asked {
            match got {
                Got::Data(d) => out.push(format!(
                    "{did:04X}  {}  ({}{})",
                    uds::shown(d),
                    got.words(),
                    if self.masked.contains(did) {
                        "; a VIN in it is masked"
                    } else {
                        ""
                    }
                )),
                g if g.exists() == Some(false) => absent += 1,
                other => out.push(format!("{did:04X}  {}", other.words())),
            }
        }
        if absent > 0 {
            out.push(format!("{absent} not there"));
        }
        out.extend(
            self.ended
                .iter()
                .map(|why| format!("ended early: {why}; the rest was not asked")),
        );
        out
    }
}

/// Masks a VIN in a value read from a module: every run of 17 or more VIN characters (`capture::mask_vin_runs`), and
/// the vehicle's own VIN wherever the value holds it. True when something was masked.
fn mask_vin(data: &mut [u8], vin: Option<&str>) -> bool {
    let mut hit = capture::mask_vin_runs(data);
    let vin = vin
        .map(|v| v.trim().as_bytes())
        .filter(|v| v.len() == 17 && v.iter().all(u8::is_ascii_alphanumeric));
    if let Some(vin) = vin {
        let mut at = 0;
        while at + vin.len() <= data.len() {
            if data[at..at + vin.len()].eq_ignore_ascii_case(vin) {
                data[at..at + vin.len()].fill(b'*');
                hit = true;
                at += vin.len();
            } else {
                at += 1;
            }
        }
    }
    hit
}

/// The identification block of the module at `m` (`22 F180` to `22 F1FF` without the four `in_block` leaves out): each
/// identifier asked in order, paced; `BLOCK_MAX` requests at most. A chassis or driver-assist module is asked only the
/// identifiers its own file lists. Err when the gates refuse, or the reads of this module have ended (`halt`), with
/// nothing sent.
///
/// An identifier the identity read just asked (`known`: F187 and its like) is not asked again (ICA-230): what that read
/// brought stands for it. A refusal that would be kept takes one more request to confirm it, as the block's own reads
/// ask a second time (`Call::known`).
fn identification(
    link: &mut dyn Link,
    pacer: &mut Pacer,
    v: &Vehicle,
    (m, says): (&ModuleAddr, &[&str]),
    known: &[(u16, DataAnswer)],
    halt: &mut Option<String>,
) -> Result<Block, String> {
    let what = "its identification block (22 F180-F1FF) is not read";
    let sweep = v
        .plan(link.reach(), m, says, Some((0x22, BLOCK)))
        .map_err(|why| kept_off(m, what, &why))?;
    if let Some(why) = halt.as_deref() {
        return Err(not_started(m, what, why));
    }
    let mut out = Block {
        listed_only: matches!(sweep, Sweep::Listed(_)),
        ..Block::default()
    };
    let ids: Vec<u16> = match sweep {
        Sweep::Whole => BLOCK.collect(),
        Sweep::Listed(ids) => ids,
    };
    let ids: Vec<u16> = ids.into_iter().filter(|d| in_block(*d)).collect();
    let mut call = Call::new(link, pacer, m, BLOCK_MAX, halt);
    for did in &ids {
        let got = match known.iter().find(|(d, _)| d == did) {
            Some((_, a)) => call.known(Ask::Ident(0x22, *did), Got::from(a.clone())),
            None => call.read(Ask::Ident(0x22, *did)),
        };
        let Some(mut got) = got else {
            break;
        };
        if let Got::Data(d) = &mut got {
            if mask_vin(d, v.vin) {
                out.masked.push(*did);
            }
        }
        out.asked.push((*did, got));
    }
    out.ended = call.ended.filter(|_| out.asked.len() < ids.len());
    Ok(out)
}

/// The local identifiers a bit map lists, and whether it says a further map follows: the map at `base` (00, 20, 40...
/// E0) is the four bytes after `61 <base>`.
///
/// The numbering, as I understand Toyota's modules to keep these maps (I have opened no document of Toyota's for it,
/// and Icarus has not checked it on a vehicle): it is the numbering of OBD-II's PID maps (`j1979::bitmap`). The top
/// bit of the first byte is the identifier after the map's own, each bit after it the next identifier, and the lowest
/// bit of the fourth byte is the map's own plus 20 (hex, as every identifier here), which is the next map and not a
/// value. So the map at `base` covers base+01 to base+1F and says whether the map at base+20 is there.
///
/// A made-up answer worked by hand: `61 00 04 10 00 01` to `21 00`. 04 is 0000 0100: the sixth bit from the top of
/// the first byte, identifier 06. 10 is 0001 0000 in the second byte, whose bits are identifiers 09 to 10 from the
/// top: the fourth, 0C. 01 in the fourth byte is its lowest bit, 20: a further map follows. The map lists 06 and 0C.
/// The map at E0 has no identifier for its lowest bit (FF is the bit above it), so that bit says nothing.
pub fn local_map(base: u8, map: &[u8; 4]) -> (Vec<u8>, bool) {
    let next = base.checked_add(0x20);
    let mut ids = j1979::bitmap(base, map);
    // the last bit of the map at E0 wraps around to 00: no identifier
    ids.retain(|id| *id > base);
    let more = next.is_some_and(|n| ids.contains(&n));
    ids.retain(|id| Some(*id) != next);
    (ids, more)
}

/// The neighbors of the identifiers the bit maps list: for each listed one, the identifier just before it and the one
/// just after it, where no map lists it and it is not a map itself (a multiple of 20), in rising order, each once.
///
/// Why these: the maps are a module's own account of itself and need not be a whole one, and makers number related
/// values in runs, so an identifier a map leaves out is likeliest at a run's edge or in a gap of one. They are the only
/// identifiers asked that no map names, and at most `MAX_NEIGHBORS` of them are. A map itself is never guessed: one is
/// asked only when the map before lists it.
pub fn neighbors(listed: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = listed
        .iter()
        .flat_map(|id| [id.checked_sub(1), id.checked_add(1)])
        .flatten()
        .filter(|n| n % 0x20 != 0 && !listed.contains(n))
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// One bit-map identifier as read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapRead {
    /// 00, 20, 40...
    pub base: u8,
    pub got: Got,
}

impl MapRead {
    /// The four bytes, when it answered with a bit map.
    pub fn map(&self) -> Option<[u8; 4]> {
        match &self.got {
            Got::Data(d) => <[u8; 4]>::try_from(d.as_slice()).ok(),
            _ => None,
        }
    }
}

/// A module's local identifiers as its bit maps list them, and the neighbors asked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LocalIds {
    /// The bit-map identifiers asked, in order: 00, then each one the map before lists. The last is where the walk
    /// ended.
    pub maps: Vec<MapRead>,
    /// The local identifiers the maps list, in order.
    pub listed: Vec<u8>,
    /// The neighbors asked (`neighbors`), each with what it did.
    pub neighbors: Vec<(u8, Got)>,
    /// The neighbors not asked: past `MAX_NEIGHBORS`, or after the call ended.
    pub not_asked: usize,
    /// Why not even `21 00` was asked, when it was not.
    pub not_walked: Option<String>,
    /// Why the call ended with a map or a neighbor still to ask, when it did.
    pub ended: Option<String>,
}

impl LocalIds {
    /// As lines of text: the maps that answered with their own bytes (so what was made of them can be checked), what
    /// they list, and each neighbor asked; or what happened when no map was read.
    pub fn lines(&self) -> Vec<String> {
        let ids = |v: &mut dyn Iterator<Item = u8>| {
            v.map(|id| format!("{id:02X}"))
                .collect::<Vec<_>>()
                .join(" ")
        };
        let not_a_map = |m: &MapRead| match &m.got {
            Got::Data(d) => format!("{}, not a bit map of four: {}", m.got.words(), hex(d)),
            other => other.words(),
        };
        let mut out = Vec::new();
        let maps: Vec<&MapRead> = self.maps.iter().filter(|m| m.map().is_some()).collect();
        match self.maps.first() {
            None => out.push(format!(
                "21 00 was not asked: {}",
                self.not_walked
                    .as_deref()
                    .unwrap_or("the read ended before it")
            )),
            Some(first) if maps.is_empty() => out.push(format!(
                "no bit map of local identifiers at 21 00: {}",
                not_a_map(first)
            )),
            Some(_) => {
                out.push(format!(
                    "bit maps at 21 {}",
                    ids(&mut maps.iter().map(|m| m.base))
                ));
                out.push(format!(
                    "their bytes: {}",
                    maps.iter()
                        .filter_map(|m| m.map())
                        .map(|b| b.iter().map(|x| format!("{x:02X}")).collect::<String>())
                        .collect::<Vec<_>>()
                        .join(" ")
                ));
                out.push(format!(
                    "listed: {}",
                    if self.listed.is_empty() {
                        "none".to_string()
                    } else {
                        ids(&mut self.listed.iter().copied())
                    }
                ));
                // a map the one before lists that did not answer as one
                if let Some(last) = self.maps.last().filter(|m| m.map().is_none()) {
                    out.push(format!(
                        "21 {:02X}, which the map before lists: {}",
                        last.base,
                        not_a_map(last)
                    ));
                }
            }
        }
        let mut absent = Vec::new();
        for (id, got) in &self.neighbors {
            if got.exists() == Some(false) {
                absent.push(*id);
            } else {
                out.push(format!("no map lists {id:02X}: {}", got.words()));
            }
        }
        if !absent.is_empty() {
            out.push(format!(
                "neighbors asked and not there: {}",
                ids(&mut absent.into_iter())
            ));
        }
        if self.not_asked > 0 {
            out.push(format!(
                "{} more neighbor{} not asked ({MAX_NEIGHBORS} at most)",
                self.not_asked,
                if self.not_asked == 1 { "" } else { "s" }
            ));
        }
        out.extend(
            self.ended
                .iter()
                .map(|why| format!("ended early: {why}; the rest was not asked")),
        );
        out
    }
}

/// The local identifiers of the module at `m`, by its bit maps, paced; `LOCAL_MAX` requests at most. Only on a make
/// whose profile says its modules keep these maps (`Vehicle::no_maps`).
///
/// The walk asks `21 00` and then each map the one before lists (20, 40... E0, eight at most): an answer of four bytes
/// is a map (`local_map`). A map no map lists is not asked, and the first that is refused, silent, or not four bytes
/// ends the walk. Then the neighbors of what the maps list (`neighbors`) are asked, the first `MAX_NEIGHBORS`: the only
/// identifiers asked that no map names. A module with no map at 00 is asked nothing more.
///
/// A chassis or driver-assist module is asked only the identifiers its own file lists, maps and neighbors alike. Err
/// when the gates refuse, the make keeps no such maps, or the reads of this module have ended (`halt`), with nothing
/// sent.
fn local_ids(
    link: &mut dyn Link,
    pacer: &mut Pacer,
    v: &Vehicle,
    (m, says): (&ModuleAddr, &[&str]),
    halt: &mut Option<String>,
) -> Result<LocalIds, String> {
    let what = "its local identifiers (21) are not read";
    let sweep = v
        .plan(link.reach(), m, says, Some((0x21, 0x00..=0xFF)))
        .map_err(|why| kept_off(m, what, &why))?;
    if let Some(why) = v.no_maps() {
        return Err(kept_off(m, what, &why));
    }
    if let Some(why) = halt.as_deref() {
        return Err(not_started(m, what, why));
    }
    let may = |id: u8| match &sweep {
        Sweep::Whole => true,
        Sweep::Listed(ids) => ids.contains(&u16::from(id)),
    };
    let mut call = Call::new(link, pacer, m, LOCAL_MAX, halt);
    let mut out = LocalIds::default();
    // whether the call ended with a map still to ask
    let mut cut = false;
    let mut base = Some(0u8);
    while let Some(b) = base {
        if !may(b) {
            if b == 0 {
                out.not_walked = Some(
                    "its module-data file does not list 21 00, and a chassis or driver-assist module is asked only \
                     what its file lists"
                        .into(),
                );
            }
            break;
        }
        let Some(got) = call.read(Ask::Ident(0x21, u16::from(b))) else {
            cut = true;
            break;
        };
        let read = MapRead { base: b, got };
        let map = read.map();
        out.maps.push(read);
        let Some(map) = map else { break };
        let (ids, more) = local_map(b, &map);
        out.listed.extend(ids);
        base = b.checked_add(0x20).filter(|_| more);
    }
    let mut candidates = neighbors(&out.listed);
    candidates.retain(|id| may(*id));
    for id in candidates.iter().take(MAX_NEIGHBORS) {
        let Some(got) = call.read(Ask::Ident(0x21, u16::from(*id))) else {
            break;
        };
        out.neighbors.push((*id, got));
    }
    out.not_asked = candidates.len() - out.neighbors.len();
    if out.maps.is_empty() && cut {
        out.not_walked = call.ended;
    } else {
        out.ended = call.ended.filter(|_| cut || out.not_asked > 0);
    }
    Ok(out)
}

/// One module's discovery reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Module {
    /// Each read, or why it was not made (nothing sent for it): the gates kept it off this module, the make keeps no
    /// maps, or an earlier read ended this module's reads.
    pub codes: Result<Codes, String>,
    pub identification: Result<Block, String>,
    pub local: Result<LocalIds, String>,
}

/// The three reads of one module, in turn: the codes it can set, its identification block, its local identifiers;
/// `MODULE_MAX` requests at most. `identity` is what the identity read just made of the module brought for each
/// identifier it asked (`uds::Scanned::answers`; none when it was not read): what the module said of itself there (a
/// part number, a system name; never the VIN) goes to the gates, and none of those identifiers is asked again by the
/// identification block (ICA-230).
///
/// Err when the module gets none of them (`Vehicle::kept_to_identity`), with nothing sent. A read that ends on a module
/// still busy, silent, or on a failed link is the last one started: the reads after it say why they were not made.
pub fn module(
    link: &mut dyn Link,
    pacer: &mut Pacer,
    v: &Vehicle,
    m: &ModuleAddr,
    identity: &[(u16, DataAnswer)],
) -> Result<Module, String> {
    let said: Vec<String> = identity
        .iter()
        .filter(|(did, _)| *did != 0xF190)
        .filter_map(|(_, a)| match a {
            DataAnswer::Data(d) => Some(uds::shown(d)),
            _ => None,
        })
        .collect();
    let says: Vec<&str> = said.iter().map(String::as_str).collect();
    let says = says.as_slice();
    if let Some(why) = v.kept_to_identity(m, says) {
        return Err(kept_off(m, "none of the discovery reads is made", &why));
    }
    pacer.begin();
    let mut halt = None;
    Ok(Module {
        codes: codes_it_can_set(link, pacer, v, (m, says), &mut halt),
        identification: identification(link, pacer, v, (m, says), identity, &mut halt),
        local: local_ids(link, pacer, v, (m, says), &mut halt),
    })
}

pub mod sweep;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::Elm;
    use crate::sim::recording::Recorder;
    use crate::sim::SimCar;
    use std::cell::Cell;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    thread_local! {
        /// The counted time: only the pacer's own waits move it.
        static CLOCK: Cell<Duration> = const { Cell::new(Duration::ZERO) };
    }
    fn fake_now() -> Instant {
        static BASE: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        *BASE.get_or_init(Instant::now) + CLOCK.with(|c| c.get())
    }
    fn fake_sleep(d: Duration) {
        CLOCK.with(|c| c.set(c.get() + d));
    }
    fn never() -> Option<String> {
        None
    }
    fn pacer() -> Pacer {
        Pacer::new(fake_now, fake_sleep, never)
    }

    /// The simulated vehicle behind a recorded adapter: the link, and everything sent to the adapter (cleared after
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
            same_as: None,
        }
    }

    /// A module behind the simulated Toyota's gateway at 750.
    fn behind_gateway(ext: u8, name: &str) -> ModuleAddr {
        ModuleAddr {
            rx: Some(0x758),
            ext: Some(ext),
            ..addr(0x750, name)
        }
    }

    fn on<'a>(profiles: &'a [Profile], make: Option<&'a str>, fence: &'a Fence) -> Vehicle<'a> {
        Vehicle {
            profiles,
            make,
            also: None,
            set: None,
            fence,
            vin: None,
        }
    }

    /// A module-data set of `make` with one module file, the text after its `[module]` line, as used on a vehicle of
    /// that make: how a test makes a module known that no profile names.
    fn set_of(make: &str, module: &str, profiles: &[Profile]) -> Loaded {
        let files = vec![
            (
                "set.toml".to_string(),
                format!(
                    "format = 1\nname = \"test\"\nmake = \"{make}\"\n\n[source]\nfrom = \"hand\"\n"
                ),
            ),
            (
                "module.toml".to_string(),
                format!("format = 1\n\n[module]\n{module}\n"),
            ),
        ];
        moddata::load_files(&files, "test", profiles)
            .unwrap()
            .on_vehicle(profiles, Some(make))
    }

    // each read alone, as `module` makes it: no identity values, and no read of this module ended before
    fn codes(
        link: &mut dyn Link,
        p: &mut Pacer,
        v: &Vehicle,
        m: &ModuleAddr,
    ) -> Result<Codes, String> {
        codes_it_can_set(link, p, v, (m, &[]), &mut None)
    }
    fn block(
        link: &mut dyn Link,
        p: &mut Pacer,
        v: &Vehicle,
        m: &ModuleAddr,
    ) -> Result<Block, String> {
        identification(link, p, v, (m, &[]), &[], &mut None)
    }
    fn local(
        link: &mut dyn Link,
        p: &mut Pacer,
        v: &Vehicle,
        m: &ModuleAddr,
    ) -> Result<LocalIds, String> {
        local_ids(link, p, v, (m, &[]), &mut None)
    }

    /// A made-up module: it answers what `script` says, one entry a request (None: no answer), and after the script
    /// every request by `then` (how many requests it has had, this one counted, and the request). It keeps what it was
    /// sent.
    struct Scripted {
        script: VecDeque<Option<Vec<u8>>>,
        then: fn(usize, &[u8]) -> Vec<u8>,
        sent: Vec<Vec<u8>>,
    }
    impl Scripted {
        fn new(script: &[Option<&[u8]>], then: fn(usize, &[u8]) -> Vec<u8>) -> Scripted {
            Scripted {
                script: script.iter().map(|a| a.map(<[u8]>::to_vec)).collect(),
                then,
                sent: Vec::new(),
            }
        }
        /// How many of the requests it was sent began with `start`.
        fn count(&self, start: &[u8]) -> usize {
            self.sent.iter().filter(|r| r.starts_with(start)).count()
        }
    }
    impl Link for Scripted {
        fn request(&mut self, _: &[u8]) -> Result<Vec<Answer>, ObdError> {
            Err(ObdError::NoData)
        }
        fn request_to(&mut self, _: u32, rx: u32, d: &[u8]) -> Result<Vec<Answer>, ObdError> {
            self.sent.push(d.to_vec());
            let data = match self.script.pop_front() {
                Some(None) => return Err(ObdError::NoData),
                Some(Some(data)) => data,
                None => (self.then)(self.sent.len(), d),
            };
            Ok(vec![Answer {
                from: format!("{rx:03X}"),
                data,
            }])
        }
        fn protocol(&self) -> Protocol {
            Protocol::Can11At500
        }
        fn adapter(&self) -> String {
            "a scripted module".into()
        }
        fn voltage(&mut self) -> Option<f64> {
            None
        }
    }

    /// "Not there", whatever is asked.
    fn absent(_: usize, d: &[u8]) -> Vec<u8> {
        vec![0x7F, d[0], 0x31]
    }

    /// The numbering of a bit map, on an answer made up and worked by hand: `61 00 04 10 00 01` to `21 00` lists 06
    /// and 0C and says a map at 20 follows.
    #[test]
    fn a_bit_map_is_numbered_from_the_top_bit_of_its_first_byte() {
        assert_eq!(
            local_map(0x00, &[0x04, 0x10, 0x00, 0x01]),
            (vec![0x06, 0x0C], true)
        );
        // the same bits in the map at 20 are 20 further on; without the lowest bit no map follows
        assert_eq!(
            local_map(0x20, &[0x04, 0x10, 0x00, 0x00]),
            (vec![0x26, 0x2C], false)
        );
        // a map's first and last identifiers: the top bit, and the bit above the lowest
        assert_eq!(
            local_map(0x00, &[0x80, 0x00, 0x00, 0x02]),
            (vec![0x01, 0x1F], false)
        );
        // every bit: the 31 identifiers after the map's own, and the next map
        let (ids, more) = local_map(0x40, &[0xFF; 4]);
        assert_eq!(ids, (0x41..=0x5F).collect::<Vec<u8>>());
        assert!(more);
        // the map at E0 ends at FF: its lowest bit has no identifier and says nothing
        assert_eq!(
            local_map(0xE0, &[0x80, 0x00, 0x00, 0x03]),
            (vec![0xE1, 0xFF], false)
        );
    }

    /// The neighbors asked beyond the maps: one before and one after each listed identifier, never a listed one, never
    /// a map's own identifier, never outside 01-FF.
    #[test]
    fn the_neighbors_of_what_the_maps_list() {
        assert_eq!(neighbors(&[0x06, 0x07, 0x09]), [0x05, 0x08, 0x0A]);
        assert_eq!(
            neighbors(&[0x01, 0x1F, 0x21, 0xFF]),
            [0x02, 0x1E, 0x22, 0xFE],
            "not 00, not the map at 20, nothing past FF"
        );
        assert!(neighbors(&[]).is_empty());
        // a full map leaves none in its range
        let full: Vec<u8> = (0x01..=0x1F).collect();
        assert!(neighbors(&full).is_empty());
    }

    /// ICA-125's done: the simulated engine's maps are walked as a chain, 00 to C0, each one asked because the map
    /// before lists it; E0, which C0 does not list, is not asked. The neighbors of the listed identifiers are asked:
    /// one answers though no map lists it, one is there but locked, and no security access is tried. A refusal is
    /// asked once more before it is kept.
    #[test]
    fn the_simulated_engines_maps_are_walked_and_their_neighbors_asked() {
        let (mut elm, sent) = recorded(SimCar::new());
        let (profiles, fence) = (crate::vehicles::builtin(), Fence::default());
        let v = on(&profiles, Some("toyota"), &fence);
        let mut p = pacer();
        let got = local(&mut elm, &mut p, &v, &addr(0x7E0, "engine (ECM)")).unwrap();
        let asked = requests(&sent);
        assert_eq!(
            asked,
            [
                "2100", "2120", "2140", "2160", "2180", "21A0", "21C0", "2102", "2102", "2104",
                "2106", "2106", "2124", "2124", "2126", "2126", "21A6", "21A6", "21A8", "21A8",
                "21C1", "21C1", "21C3", "21C3"
            ]
        );
        assert!(asked.len() <= LOCAL_MAX);
        assert_eq!(got.listed, [0x03, 0x05, 0x25, 0xA7, 0xC2]);
        assert_eq!(got.maps.len(), 7);
        assert!(got.maps.iter().all(|m| m.map().is_some()));
        assert_eq!(got.maps[0].map(), Some([0x28, 0x00, 0x00, 0x01]));
        let by_id = |id: u8| &got.neighbors.iter().find(|n| n.0 == id).unwrap().1;
        assert_eq!(by_id(0x04), &Got::Data(vec![0x0A, 0x0B, 0x0C]));
        assert_eq!(by_id(0x26), &Got::Refused(0x33));
        assert_eq!(by_id(0x26).exists(), Some(true), "there, locked");
        assert_eq!(by_id(0x02).exists(), Some(false));
        assert_eq!((got.not_asked, got.ended.as_deref()), (0, None));
        assert_eq!(
            got.lines(),
            [
                "bit maps at 21 00 20 40 60 80 A0 C0",
                "their bytes: 28000001 08000001 00000001 00000001 00000001 02000001 40000000",
                "listed: 03 05 25 A7 C2",
                "no map lists 04: answered, 3 bytes",
                "no map lists 26: exists, locked (security access denied; Icarus unlocks nothing)",
                "neighbors asked and not there: 02 06 24 A6 A8 C1 C3",
            ]
        );
        // a module without service 21 is asked the one map (and once more, before that is believed), nothing else
        let cluster = local(&mut elm, &mut p, &v, &addr(0x7C0, "instrument cluster")).unwrap();
        assert_eq!(requests(&sent), ["2100", "2100"]);
        assert_eq!(cluster.maps[0].got, Got::Refused(0x11));
        assert_eq!(
            cluster.lines(),
            ["no bit map of local identifiers at 21 00: not there (7F 11: service not supported)"]
        );
    }

    /// No map is guessed: one is asked only when the map before lists it, and a map that is listed but does not answer
    /// as one ends the walk and is said. Only the neighbors of what a map lists are asked beyond that.
    #[test]
    fn a_map_is_asked_only_when_the_map_before_lists_it() {
        let (profiles, fence) = (crate::vehicles::builtin(), Fence::default());
        let v = on(&profiles, Some("toyota"), &fence);
        let engine = addr(0x7E0, "engine (ECM)");
        // the map at 00 lists 02 and no further map: 20 is never asked, though this module would answer anything
        let mut plain = Scripted::new(&[Some(&[0x61, 0x00, 0x40, 0x00, 0x00, 0x00])], absent);
        let got = local(&mut plain, &mut pacer(), &v, &engine).unwrap();
        assert_eq!(
            plain.sent,
            [
                [0x21, 0x00],
                [0x21, 0x01],
                [0x21, 0x01],
                [0x21, 0x03],
                [0x21, 0x03]
            ]
        );
        assert_eq!((got.maps.len(), &got.listed[..]), (1, &[0x02][..]));
        // the map at 00 lists nothing but the map at 20, which is not there
        let mut broken = Scripted::new(&[Some(&[0x61, 0x00, 0x00, 0x00, 0x00, 0x01])], absent);
        let got = local(&mut broken, &mut pacer(), &v, &engine).unwrap();
        assert_eq!(broken.sent, [[0x21, 0x00], [0x21, 0x20], [0x21, 0x20]]);
        assert_eq!(
            got.lines(),
            [
                "bit maps at 21 00",
                "their bytes: 00000001",
                "listed: none",
                "21 20, which the map before lists: not there (7F 31: request out of range (this identifier does not \
                 exist here))",
            ]
        );
        // four bytes are a map; anything else at 00 is not, and nothing more is asked
        let mut other = Scripted::new(&[Some(&[0x61, 0x00, 0x12, 0x34, 0x56])], absent);
        let got = local(&mut other, &mut pacer(), &v, &engine).unwrap();
        assert_eq!(other.sent, [[0x21, 0x00]]);
        assert_eq!(
            got.lines(),
            ["no bit map of local identifiers at 21 00: answered, 3 bytes, not a bit map of four: 12 34 56"]
        );
    }

    /// The maps are walked only on a make whose profile says its modules keep them (Toyota's does): on another make,
    /// or with the make not known, the local identifiers are not read, the reason says why, and nothing is sent for
    /// them; the codes and the block are read as on any make.
    #[test]
    fn the_maps_are_walked_only_where_the_makes_profile_says_so() {
        let (profiles, fence) = (crate::vehicles::builtin(), Fence::default());
        assert!(
            profiles
                .iter()
                .find(|p| p.id == "toyota")
                .unwrap()
                .local_id_maps
        );
        assert!(profiles.iter().filter(|p| p.local_id_maps).count() == 1);
        let (mut elm, sent) = recorded(SimCar::ford(false));
        let ford = on(&profiles, Some("ford"), &fence);
        let got = module(
            &mut elm,
            &mut pacer(),
            &ford,
            &addr(0x7E0, "PCM (engine)"),
            &[],
        )
        .unwrap();
        assert!(got.codes.is_ok() && got.identification.is_ok());
        let why = got.local.unwrap_err();
        assert!(
            why.contains("the ford profile does not say this make's modules keep bit maps")
                && why.ends_with("nothing was sent to it"),
            "{why}"
        );
        assert!(!requests(&sent).iter().any(|r| r.starts_with("21")));
        // a user file can say so for its make
        let mine =
            crate::vehicles::parse("kart", "a test", "name = \"Kart\"\nlocal_id_maps = true\n")
                .unwrap();
        assert!(mine.local_id_maps);
        assert!(on(std::slice::from_ref(&mine), Some("kart"), &fence)
            .no_maps()
            .is_none());
        // a make not known: said, pointing at --make
        let unknown = on(&profiles, None, &fence).no_maps().unwrap();
        assert!(unknown.contains("--make NAME"), "{unknown}");
    }

    /// ICA-125's done: `09 00` decodes against the simulated vehicle, asked once of every module at once.
    #[test]
    fn the_info_types_each_module_offers() {
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        elm.take_sent();
        let got = info_types(&mut elm, &mut pacer()).unwrap();
        let offered: Vec<(&str, &[u8])> = got.iter().map(|m| (m.0.as_str(), &m.2[..])).collect();
        assert_eq!(
            offered,
            [
                ("7E8", &[0x02, 0x04, 0x06, 0x08, 0x0A][..]),
                ("7E9", &[0x04, 0x0A][..])
            ]
        );
        let sent: Vec<(u32, Vec<u8>)> = elm.take_sent().into_iter().map(|s| (s.1, s.2)).collect();
        assert_eq!(
            sent,
            [(0x7DF, vec![0x09, 0x00])],
            "once, on the functional ID"
        );
        // a vehicle whose engine alone answers
        let mut alone = Elm::connect(Box::new(SimCar::new().engine_only())).unwrap();
        assert_eq!(info_types(&mut alone, &mut pacer()).unwrap().len(), 1);
    }

    /// ICA-125's done: `19 0A` decodes against the simulated modules: the status bits a module supports and every
    /// code it can set. A module still working on its answer is asked again; a module without the sub-function, or
    /// without the service, has that kept as its answer once it has said so twice. The modules behind one gateway are
    /// told apart: one's refusal is not the other's.
    #[test]
    fn the_codes_a_module_can_set() {
        let (mut elm, sent) = recorded(SimCar::new());
        let (profiles, fence) = (crate::vehicles::builtin(), Fence::default());
        // the tire pressure module behind the gateway is no profile's: the vehicle's set says what it is
        let set = set_of(
            "toyota",
            "name = \"tire pressure\"\ntx = 0x750\nrx = 0x758\next = 0x2A\ntester = 0x2A\nkind = \"tpms\"",
            &profiles,
        );
        let v = Vehicle {
            set: Some(&set),
            ..on(&profiles, Some("toyota"), &fence)
        };
        let mut p = pacer();
        let engine = codes(&mut elm, &mut p, &v, &addr(0x7E0, "engine (ECM)")).unwrap();
        assert_eq!(requests(&sent), ["190A"]);
        let (availability, can_set) = engine.supported.clone().unwrap();
        assert_eq!(availability, 0xFF);
        let listed: Vec<(&str, u8)> = can_set
            .iter()
            .map(|c| (c.code.as_str(), c.status))
            .collect();
        assert_eq!(listed, [("P0171", 0x09), ("U0100", 0x50), ("U0121", 0x50)]);
        assert_eq!(
            engine.lines(),
            [
                "3 (19 0A; status bits it supports: FF)",
                "P0171-00 U0100-00 U0121-00"
            ]
        );
        // the cluster answers its first code request "response pending" (7F 19 78): asked once more, then read
        let cluster = codes(&mut elm, &mut p, &v, &addr(0x7C0, "instrument cluster")).unwrap();
        assert_eq!(requests(&sent), ["190A", "190A"]);
        assert_eq!(cluster.supported.unwrap().1.len(), 2);
        // the main body module behind the gateway has no 19 0A; the air conditioning (KWP2000) no service 19: each
        // says so twice before it is kept
        let body = codes(&mut elm, &mut p, &v, &behind_gateway(0x40, "main body")).unwrap();
        assert_eq!(requests(&sent), ["190A", "190A"]);
        assert_eq!(body.got, Got::Refused(0x12));
        assert_eq!(body.got.exists(), Some(false));
        assert_eq!(
            body.lines(),
            ["19 0A: not there (7F 12: sub-function not supported)"]
        );
        let ac = codes(&mut elm, &mut p, &v, &addr(0x7C4, "air conditioning")).unwrap();
        assert_eq!(ac.got, Got::Refused(0x11));
        assert_eq!(requests(&sent), ["190A", "190A"]);
        // the tire pressure module shares the gateway's request ID with the main body module: what that one refused
        // for the session is not held against this one, which is asked and answers
        let tires = codes(&mut elm, &mut p, &v, &behind_gateway(0x2A, "tire pressure")).unwrap();
        assert_eq!(requests(&sent), ["190A"]);
        assert_eq!(tires.supported.unwrap().1.len(), 2);
        // and asked again in the same session, the main body module's own refusal stands: it is not sent again
        let again = codes(&mut elm, &mut p, &v, &behind_gateway(0x40, "main body")).unwrap();
        assert!(
            matches!(&again.got, Got::NotAsked(why) if why.contains("refused this session")),
            "{:?}",
            again.got
        );
        assert!(requests(&sent).is_empty());
    }

    /// ICA-230: `icarus obd module 7C0 --discover` as the command makes it, the module's identity and codes read
    /// (`uds::read_module`), then discovery handed what that read brought: an identification identifier the identity
    /// read got an answer for is asked once in the session, one it refused as not there twice (the identity read, and
    /// the one request that confirms the refusal, as the block's own reads ask twice), and the block shows each.
    #[test]
    fn the_identity_read_is_not_asked_again_by_the_block() {
        let (mut elm, sent) = recorded(SimCar::new());
        let (profiles, fence) = (crate::vehicles::builtin(), Fence::default());
        let v = on(&profiles, Some("toyota"), &fence);
        let cluster = addr(0x7C0, "instrument cluster");
        let read = uds::read_module(&mut elm, &cluster).unwrap();
        let got = module(&mut elm, &mut pacer(), &v, &cluster, &read.answers).unwrap();
        let asked = requests(&sent);
        for (did, answer) in &read.answers {
            let n = asked
                .iter()
                .filter(|r| **r == format!("22{did:04X}"))
                .count();
            let want = match answer {
                DataAnswer::Refused(c) if *did != 0xF190 && moddata::lasting_refusal(*c) => 2,
                _ => 1,
            };
            assert_eq!(n, want, "22 {did:04X} asked {n} times: {asked:?}");
        }
        assert_eq!(read.answers.len(), uds::IDENTITY.len());
        let block = got.identification.unwrap();
        assert_eq!(block.asked.len(), BLOCK_READS, "the whole block is shown");
        let of = |did: u16| &block.asked.iter().find(|a| a.0 == did).unwrap().1;
        assert_eq!(of(0xF187), &Got::Data(b"83800-ICARUS".to_vec()));
        assert_eq!(of(0xF189), &Got::Refused(0x31), "confirmed");
        // an identifier the identity read does not ask is still asked by the block, a refusal twice
        assert_eq!(asked.iter().filter(|r| *r == "22F180").count(), 2);
    }

    /// ICA-230 review: what the identity read brought counts with the pacer as a read's answer would: three
    /// identifiers it heard nothing for, in a row, end the module's reads as three silent reads do, and nothing more is
    /// sent to it. (Made up: the cluster answers the block, but the identity read is handed silence for F187-F189.)
    #[test]
    fn silence_in_the_identity_read_counts_as_a_reads() {
        let (mut elm, sent) = recorded(SimCar::new());
        let (profiles, fence) = (crate::vehicles::builtin(), Fence::default());
        let v = on(&profiles, Some("toyota"), &fence);
        let cluster = addr(0x7C0, "instrument cluster");
        let silent = [
            (0xF187, DataAnswer::Silent),
            (0xF188, DataAnswer::Silent),
            (0xF189, DataAnswer::Silent),
        ];
        let got = module(&mut elm, &mut pacer(), &v, &cluster, &silent).unwrap();
        let block = got.identification.unwrap();
        let asked = requests(&sent);
        assert!(
            block
                .ended
                .as_deref()
                .is_some_and(|w| w.contains("three reads in a row unanswered")),
            "{block:?}"
        );
        assert_eq!(block.asked.last().map(|a| a.0), Some(0xF189));
        assert!(
            !asked
                .iter()
                .any(|r| r.as_str() > "22F189" && r.starts_with("22F1")),
            "nothing after: {asked:?}"
        );
        assert!(got.local.is_err(), "nor the module's reads after it");
    }

    /// The identification block of the simulated cluster: each identifier from F180 to F1FF in order, without the VIN
    /// (F190), the serial number (F18C) and the shop's two (F198, F19A); a refusal asked once more before it is kept;
    /// what answers, what is locked (kept as "exists, locked", with no security access after it) and what is not
    /// there. A value that holds the vehicle's VIN, or anything shaped like one, is masked.
    #[test]
    fn the_identification_block_is_read_without_what_names_the_vehicle() {
        let (mut elm, sent) = recorded(SimCar::new());
        let (profiles, fence) = (crate::vehicles::builtin(), Fence::default());
        let v = Vehicle {
            vin: Some(crate::sim::VIN),
            ..on(&profiles, Some("toyota"), &fence)
        };
        let mut p = pacer();
        let cluster = addr(0x7C0, "instrument cluster");
        let got = block(&mut elm, &mut p, &v, &cluster).unwrap();
        let asked = requests(&sent);
        let answers = [0xF187, 0xF188, 0xF195, 0xF1A0];
        let want: Vec<String> = BLOCK
            .filter(|d| ![0xF18C, 0xF190, 0xF198, 0xF19A].contains(d))
            .flat_map(|d| vec![format!("22{d:04X}"); if answers.contains(&d) { 1 } else { 2 }])
            .collect();
        assert_eq!(asked, want);
        assert_eq!(got.asked.len(), BLOCK_READS);
        assert!(asked.len() <= BLOCK_MAX);
        assert!(!asked.iter().any(|r| r.starts_with("27")));
        assert_eq!(
            got.lines(),
            [
                "22 F180-F1FF: 4 of 124 asked answered",
                "F187  83800-ICARUS  (answered, 12 bytes)",
                "F188  ICARUS-SW-0001  (answered, 14 bytes)",
                "F195  02 07  (answered, 2 bytes)",
                "F1A0  *****************  (answered, 17 bytes; a VIN in it is masked)",
                "F1A2  exists, locked (security access denied; Icarus unlocks nothing)",
                "119 not there",
            ]
        );
        let locked = &got.asked.iter().find(|a| a.0 == 0xF1A2).unwrap().1;
        assert_eq!(locked, &Got::Refused(0x33));
        assert_eq!(locked.exists(), Some(true));
        assert_eq!(got.masked, [0xF1A0]);
        assert_eq!((got.listed_only, got.ended.as_deref()), (false, None));
        assert!(!format!("{got:?}").contains(crate::sim::VIN));
        // a VIN-shaped value is masked whether or not the vehicle's VIN is known (made up: 17 characters a VIN may hold)
        let shaped = "5TFSMULATED000001";
        let (mut elm, _) = recorded(SimCar::new().with_vin(shaped));
        let got = block(
            &mut elm,
            &mut pacer(),
            &on(&profiles, Some("toyota"), &fence),
            &cluster,
        )
        .unwrap();
        assert_eq!(got.masked, [0xF1A0]);
        assert!(!format!("{got:?}").contains(shaped));
        // the engine at 7E0 gives its VIN at F190 when asked: it is not asked
        let (mut elm, sent) = recorded(SimCar::new());
        let engine = block(&mut elm, &mut pacer(), &v, &addr(0x7E0, "engine (ECM)")).unwrap();
        assert!(!requests(&sent).iter().any(|r| r == "22F190"));
        assert!(engine.masked.is_empty() && !format!("{engine:?}").contains(crate::sim::VIN));
    }

    /// A session's recording masks what the block's result masks: a VIN-shaped value read by a maker's identifier is on
    /// the tape as asterisks, the read itself as it was.
    #[test]
    fn a_recorded_session_masks_a_vin_in_a_block_value() {
        let shaped = "5TFSMULATED000001";
        let tape = crate::replay::Tape::new();
        let sim = Elm::connect(Box::new(SimCar::new().with_vin(shaped))).unwrap();
        let mut recorder = crate::replay::Recorder::new(Box::new(sim), tape.clone()).unwrap();
        let (profiles, fence) = (crate::vehicles::builtin(), Fence::default());
        let v = on(&profiles, Some("toyota"), &fence);
        let got = block(
            &mut recorder,
            &mut pacer(),
            &v,
            &addr(0x7C0, "instrument cluster"),
        )
        .unwrap();
        assert_eq!(got.masked, [0xF1A0]);
        let text = tape.text();
        assert!(text.contains(">22F1A0\n"), "{text}");
        assert!(text.contains("62 F1 A0 2A 2A 2A"), "{text}");
        // "5TF" in hex, as the answer's first frame would hold it
        assert!(!text.contains("35 54 46"), "{text}");
    }

    /// A module behind the gateway is asked with its address byte, as module data asks one, and the next request to
    /// another module goes with normal addressing again.
    #[test]
    fn a_module_behind_the_gateway_is_asked_with_its_address_byte() {
        let (mut elm, sent) = recorded(SimCar::new());
        let (profiles, fence) = (crate::vehicles::builtin(), Fence::default());
        let v = on(&profiles, Some("toyota"), &fence);
        let got = block(
            &mut elm,
            &mut pacer(),
            &v,
            &behind_gateway(0x40, "main body"),
        )
        .unwrap();
        let log: Vec<String> = std::mem::take(&mut *sent.lock().unwrap());
        assert_eq!(
            log.iter().filter(|l| l.starts_with("ATCEA")).count(),
            1,
            "{log:?}"
        );
        assert!(log.iter().any(|l| l == "ATCEA40\r"), "{log:?}");
        // the adapter goes back to normal addressing before the next request to a module in front of the gateway
        assert!(uds::module_dtcs(&mut elm, 0x7E0, 0x7E8).unwrap().is_ok());
        assert_eq!(
            sent.lock().unwrap().first().map(String::as_str),
            Some("ATCEA\r")
        );
        assert_eq!(
            got.lines()[..3],
            [
                "22 F180-F1FF: 2 of 124 asked answered",
                "F187  89221-ICARUS  (answered, 12 bytes)",
                "F188  ICARUS-SW-0001  (answered, 14 bytes)",
            ]
        );
    }

    /// What the allow-list must never pass, to every module or to one: the services ICA-125 names (10, 27, 2E, 2F, 31,
    /// 3B, 23, 34 to 37, A8) in the forms a tool sends them, the hand-backs the Read-Only switch lets through (10 01,
    /// 2F .. 00), every other write, and the reads that are not discovery's own.
    const NEVER: &[&[u8]] = &[
        &[0x10, 0x01],
        &[0x10, 0x03],
        &[0x10, 0x02],
        &[0x27, 0x01],
        &[0x27, 0x02, 0x12, 0x34],
        &[0x2E, 0xF1, 0x87, 0x00],
        &[0x2F, 0xF1, 0x80, 0x03, 0x01],
        &[0x2F, 0xF1, 0x80, 0x00],
        &[0x31, 0x01, 0xFF, 0x00],
        &[0x31, 0x03, 0xFF, 0x00],
        &[0x3B, 0x20, 0x01],
        &[0x23, 0x14, 0x00, 0x00, 0x00, 0x00, 0x10],
        &[0x34, 0x00, 0x44, 0x00, 0x01, 0x00, 0x00],
        &[0x35, 0x00, 0x44, 0x00, 0x01, 0x00, 0x00],
        &[0x36, 0x01, 0x00],
        &[0x37],
        &[0xA8],
        &[0xA8, 0x00],
        &[0x04],
        &[0x11, 0x01],
        &[0x14, 0xFF, 0xFF, 0xFF],
        &[0x28, 0x03, 0x01],
        &[0x30, 0x10, 0x07, 0x01],
        &[0x30, 0x10, 0x00],
        &[0x3D, 0x14, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00],
        &[0x3E, 0x00],
        &[0x85, 0x02],
        &[0x01, 0x00],
        &[0x03],
        &[0x09, 0x02],
        &[0x09, 0x20],
        &[0x09, 0x00, 0x00],
        &[0x19],
        &[0x19, 0x02, 0xFF],
        &[0x19, 0x03],
        &[0x19, 0x0A, 0xFF],
        &[0x1A, 0x90],
        &[0x21],
        &[0x21, 0x00, 0x00],
        &[0x22, 0xF1],
        &[0x22, 0xF1, 0x90],
        &[0x22, 0xF1, 0x8C],
        &[0x22, 0xF1, 0x98],
        &[0x22, 0xF1, 0x9A],
        &[0x22, 0xF1, 0x7F],
        &[0x22, 0xF2, 0x00],
        &[0x22, 0xDE, 0x00],
        &[0x22, 0xF1, 0x87, 0xF1, 0x88],
        &[],
    ];

    /// ICA-125's done: discovery's allow-list refuses 10, 27, 2E, 2F, 31, 3B, 23, 34-37 and A8, and everything else
    /// that is not one of its four reads, each to the right kind of destination only.
    #[test]
    fn the_allow_list_refuses_everything_but_its_own_reads() {
        for req in NEVER {
            for to in [To::Every, To::One] {
                let why = allowed(to, req).unwrap_err();
                assert!(why.starts_with("discovery sends only"), "{req:02X?}: {why}");
            }
        }
        // each read to its own destination, and not to the other
        assert_eq!(allowed(To::Every, &[0x09, 0x00]), Ok(()));
        assert!(allowed(To::One, &[0x09, 0x00]).is_err());
        for req in [
            &[0x19, 0x0A][..],
            &[0x21, 0x00],
            &[0x21, 0xFF],
            &[0x22, 0xF1, 0x80],
            &[0x22, 0xF1, 0x87],
            &[0x22, 0xF1, 0xFF],
        ] {
            assert_eq!(allowed(To::One, req), Ok(()), "{req:02X?}");
            assert!(allowed(To::Every, req).is_err(), "{req:02X?}");
        }
        // every request of up to three bytes whose identifier bytes could matter, and a longer one: whatever passes
        // is one of the four reads, a read to the Read-Only switch and to `uds`'s read-only list
        let (mut to_every, mut to_one) = (0, 0);
        for sid in 0..=0xFFu8 {
            let mut shapes: Vec<Vec<u8>> = vec![vec![sid], vec![sid, 0xF1, 0x87, 0x00]];
            shapes.extend((0..=0xFFu8).map(|b| vec![sid, b]));
            for hi in [0x00, 0xDE, 0xF0, 0xF1, 0xF2, 0xFF] {
                shapes.extend((0..=0xFFu8).map(|lo| vec![sid, hi, lo]));
            }
            for req in shapes {
                for to in [To::Every, To::One] {
                    if allowed(to, &req).is_ok() {
                        assert!(!crate::lock::changes_vehicle(&req), "{req:02X?}");
                        assert!(uds::check_read_only(&req).is_ok(), "{req:02X?}");
                        assert!(matches!(sid, 0x09 | 0x19 | 0x21 | 0x22), "{req:02X?}");
                        match to {
                            To::Every => to_every += 1,
                            To::One | To::Swept => to_one += 1,
                        }
                    }
                }
            }
        }
        assert_eq!(to_every, 1, "09 00");
        assert_eq!(
            to_one,
            1 + 256 + BLOCK_READS,
            "19 0A, 21 xx, 22 F180-F1FF but four"
        );
        assert_eq!(BLOCK.filter(|d| in_block(*d)).count(), BLOCK_READS);
    }

    /// The list is the only way out: a request that is not on it does not reach the adapter through discovery's link,
    /// to every module or to one, as a probe or on another bus, and costs the call nothing. The vehicle would take
    /// each of these writes (ignition on, engine off, no Read-Only switch).
    #[test]
    fn a_request_off_the_list_never_reaches_the_adapter() {
        crate::lock::switch_for_test(&[]);
        let (mut elm, sent) = recorded(SimCar::engine_off());
        let engine = Dest::One {
            tx: 0x7E0,
            rx: 0x7E8,
            ext: None,
        };
        let mut link = Allowed::new(&mut elm, engine, 5);
        for req in NEVER {
            let e = link.request(req).unwrap_err();
            assert!(
                link.said(e).starts_with("discovery sends only"),
                "{req:02X?}"
            );
            let e = link.request_to(0x7E0, 0x7E8, req).unwrap_err();
            assert!(
                link.said(e).starts_with("discovery sends only"),
                "{req:02X?}"
            );
        }
        // a sweep's probe is tester present, which is not on the list; and no other bus
        assert!(link.probe(0x7E0, 0x7E8, &[0x3E, 0x00]).is_err());
        assert!(link.set_bus(crate::link::Bus::MsCan).is_err());
        assert_eq!(link.left, 5, "nothing was counted as sent");
        assert!(
            sent.lock().unwrap().is_empty(),
            "nothing reached the adapter, not even a header: {:?}",
            sent.lock().unwrap()
        );
        // what is on the list goes, and the budget ends it: the request after the last is refused unsent
        for id in [0x00, 0x20, 0x40, 0x60, 0x80] {
            link.request_to(0x7E0, 0x7E8, &[0x21, id]).unwrap();
        }
        let e = link.request_to(0x7E0, 0x7E8, &[0x21, 0xA0]).unwrap_err();
        assert!(link.said(e).contains("spent"));
        assert_eq!(requests(&sent), ["2100", "2120", "2140", "2160", "2180"]);
    }

    /// A call's link sends to the one destination it was vetted for: a request the list allows is still refused, with
    /// nothing sent, to another module, to another answer ID, to every module from a module's call, to a module from
    /// the broadcast's, and behind any address byte but the call's own.
    #[test]
    fn a_calls_link_sends_only_to_the_module_it_was_vetted_for() {
        let (mut elm, sent) = recorded(SimCar::new());
        let mut link = Allowed::new(
            &mut elm,
            Dest::One {
                tx: 0x7E0,
                rx: 0x7E8,
                ext: None,
            },
            9,
        );
        for (tx, rx) in [(0x7C0, 0x7C8), (0x7E0, 0x7E9), (0x780, 0x788)] {
            let e = link.request_to(tx, rx, &[0x21, 0x00]).unwrap_err();
            let why = link.said(e);
            assert!(why.contains("to 7E0 (answering from 7E8) only"), "{why}");
        }
        assert!(link.request(&[0x09, 0x00]).is_err());
        assert!(
            link.set_ext(Some(0x40)).is_err(),
            "no address byte is its own"
        );
        assert_eq!(link.left, 9);
        // the broadcast's link asks no one module
        let mut every = Allowed::new(&mut elm, Dest::Every, 9);
        assert!(every.request_to(0x7E0, 0x7E8, &[0x21, 0x00]).is_err());
        assert!(every.set_ext(Some(0x40)).is_err());
        // a module behind the gateway: only with its own address byte set, never another, never none
        let body = Dest::One {
            tx: 0x750,
            rx: 0x758,
            ext: Some(0x40),
        };
        let mut link = Allowed::new(&mut elm, body, 9);
        assert!(link.request_to(0x750, 0x758, &[0x19, 0x0A]).is_err());
        assert!(link.set_ext(Some(0x2A)).is_err());
        assert!(link.request_to(0x750, 0x758, &[0x19, 0x0A]).is_err());
        assert!(
            sent.lock().unwrap().is_empty(),
            "nothing reached the adapter: {:?}",
            sent.lock().unwrap()
        );
        link.set_ext(Some(0x40)).unwrap();
        link.request_to(0x750, 0x758, &[0x19, 0x0A]).unwrap();
        link.set_ext(None).unwrap();
        assert!(link.request_to(0x750, 0x758, &[0x19, 0x0A]).is_err());
        assert_eq!(requests(&sent), ["190A"]);
    }

    /// Nothing of a module that gets identity only is asked, and nothing reaches the adapter for it: `module` and
    /// every one of its reads refuse first, with a reason that has `word` in it.
    fn sent_nothing(car: SimCar, v: &Vehicle, m: &ModuleAddr, says: &[&str], word: &str) {
        let (mut elm, sent) = recorded(car);
        let mut p = pacer();
        // what the module said of itself in its identity read, as that read brings it to `module`
        let identity: Vec<(u16, DataAnswer)> = (0xF187..)
            .zip(says)
            .map(|(did, s)| (did, DataAnswer::Data(s.as_bytes().to_vec())))
            .collect();
        let why = module(&mut elm, &mut p, v, m, &identity).unwrap_err();
        assert!(
            why.contains(word) && why.ends_with("nothing was sent to it"),
            "{m:?}: {why}"
        );
        for refused in [
            codes_it_can_set(&mut elm, &mut p, v, (m, says), &mut None).map(|_| ()),
            identification(&mut elm, &mut p, v, (m, says), &[], &mut None).map(|_| ()),
            local_ids(&mut elm, &mut p, v, (m, says), &mut None).map(|_| ()),
        ] {
            let why = refused.unwrap_err();
            assert!(
                why.contains(word) && why.ends_with("nothing was sent to it"),
                "{m:?}: {why}"
            );
        }
        assert!(
            sent.lock().unwrap().is_empty(),
            "{m:?}: nothing reached the adapter: {:?}",
            sent.lock().unwrap()
        );
        assert_eq!(p.sent, 0, "{m:?}: the pacer was not even asked");
    }

    /// The airbag module, the occupant module, a module of each key kind and a module of unknown kind where it could
    /// be the airbag module get none of discovery's reads: refused by module data's gates and the fence before
    /// anything is sent, by address whatever the module is called.
    #[test]
    fn airbag_occupant_key_and_unknown_modules_are_sent_nothing() {
        let profiles = crate::vehicles::builtin();
        let open = Fence::default();
        let toyota = on(&profiles, Some("toyota"), &open);
        sent_nothing(
            SimCar::new(),
            &toyota,
            &addr(0x780, "airbags (SRS)"),
            &[],
            "airbag module: identity only",
        );
        sent_nothing(
            SimCar::new(),
            &toyota,
            &addr(0x780, "module"),
            &[],
            "airbag module",
        );
        // the occupant classification module, as the Toyota profile names 781
        sent_nothing(
            SimCar::new(),
            &toyota,
            &addr(0x781, "module"),
            &[],
            "airbag module",
        );
        // an airbag module on 29-bit CAN, by its address
        sent_nothing(
            SimCar::honda(),
            &on(&profiles, Some("honda"), &open),
            &addr(0x18DA_53F1, "module"),
            &[],
            "airbag module",
        );
        // each kind of key module: by the fence (an address a file gives the kind), and by its own entry's kind
        for kind in crate::fence::Kind::ALL {
            let fence = crate::fence::one_for_test(0x7C0, kind);
            let word = format!("{} module: identity only", kind.word());
            sent_nothing(
                SimCar::new(),
                &on(&profiles, Some("toyota"), &fence),
                &addr(0x7C0, "instrument cluster"),
                &[],
                &word,
            );
            let own = ModuleAddr {
                kind: kind.word().into(),
                ..addr(0x7C0, "instrument cluster")
            };
            sent_nothing(SimCar::new(), &toyota, &own, &[], &word);
        }
        // of unknown kind: GM's profile names no airbag module; a 29-bit module; and with the make not known, any
        // module (the reason points at --make), the airbag module still said as what it is
        sent_nothing(
            SimCar::gm(),
            &on(&profiles, Some("gm"), &open),
            &addr(0x241, "found by a sweep"),
            &[],
            "could be the airbag module",
        );
        sent_nothing(
            SimCar::new(),
            &on(&profiles, None, &open),
            &addr(0x7C0, "module"),
            &[],
            "this vehicle's make is not known (--make NAME names it)",
        );
        sent_nothing(
            SimCar::new(),
            &on(&profiles, None, &open),
            &addr(0x780, "module"),
            &[],
            "airbag module: identity only",
        );
        sent_nothing(
            SimCar::honda(),
            &on(&profiles, Some("honda"), &open),
            &addr(0x18DA_A0F1, "found by a sweep"),
            &[],
            "could be the airbag module",
        );
    }

    /// A module at an address nothing names is sent nothing on any make, the ones whose profile names an airbag module
    /// included: it could be a key module no list knows of. Once the vehicle's profile names the address, or its
    /// module-data set gives the module a kind, it is asked.
    #[test]
    fn a_module_nothing_names_is_sent_nothing_on_any_make() {
        let profiles = crate::vehicles::builtin();
        let open = Fence::default();
        for (car, make, tx) in [
            (SimCar::new(), "toyota", 0x7A0),
            (SimCar::ford(false), "ford", 0x740),
            (SimCar::gm(), "gm", 0x7E4),
        ] {
            sent_nothing(
                car,
                &on(&profiles, Some(make), &open),
                &addr(tx, "module"),
                &[],
                &format!("what {tx:03X} is, is not known"),
            );
        }
        let toyota = on(&profiles, Some("toyota"), &open);
        let why = toyota
            .kept_to_identity(&addr(0x7A0, "module"), &[])
            .unwrap();
        assert!(
            why.contains("the toyota profile names no module at 7A0")
                && why.contains("[[module]]")
                && why.contains("a kind"),
            "{why}"
        );
        // the caller calling it a body module does not make it known
        let called = ModuleAddr {
            kind: "body".into(),
            ..addr(0x7A0, "a body module")
        };
        assert!(toyota.kept_to_identity(&called, &[]).is_some());
        // with the make not known and no set, the reason points at --make
        let unknown = on(&profiles, None, &open)
            .kept_to_identity(&called, &[])
            .unwrap();
        assert!(unknown.contains("--make NAME"), "{unknown}");
        // named by the profile, or given a kind by the vehicle's set: asked
        assert_eq!(toyota.kept_to_identity(&addr(0x7C0, "module"), &[]), None);
        let set = set_of(
            "toyota",
            "name = \"a body module\"\ntx = 0x7A0\nkind = \"body\"",
            &profiles,
        );
        let with_set = Vehicle {
            set: Some(&set),
            ..toyota
        };
        assert_eq!(with_set.kept_to_identity(&addr(0x7A0, "module"), &[]), None);
        // a file that gives no kind leaves it unknown
        let bare = set_of("toyota", "name = \"something\"\ntx = 0x7A0", &profiles);
        let with_bare = Vehicle {
            set: Some(&bare),
            ..toyota
        };
        assert!(with_bare
            .kept_to_identity(&addr(0x7A0, "module"), &[])
            .unwrap()
            .contains("gives it no kind"));
    }

    /// A module that calls itself an airbag, occupant, immobilizer, smart-key or certification unit in the identity
    /// values just read from it is sent nothing more, whatever the lists say of its address; a part number and a
    /// software number keep nothing off.
    #[test]
    fn a_module_that_calls_itself_a_fenced_kind_is_sent_nothing_more() {
        let profiles = crate::vehicles::builtin();
        let open = Fence::default();
        let toyota = on(&profiles, Some("toyota"), &open);
        let cluster = addr(0x7C0, "instrument cluster");
        for (says, word) in [
            ("SRS airbag sensor assembly", "an airbag or occupant module"),
            ("Occupant detection ECU", "an airbag or occupant module"),
            ("Immobiliser ECU", "the immobilizer module"),
            ("Smart Key ECU", "the smart-key module"),
            ("Certification ECU", "the certification module"),
        ] {
            sent_nothing(
                SimCar::new(),
                &toyota,
                &cluster,
                &["83800-ICARUS", says],
                &format!("it calls itself {says:?}, which reads as {word}"),
            );
        }
        assert_eq!(
            toyota.kept_to_identity(
                &cluster,
                &["83800-ICARUS", "ICARUS-SW-0001", "combination meter"]
            ),
            None
        );
    }

    /// A request ID that modules sit behind with an address byte is no one module's without one: discovery refuses it
    /// where the fence has a key module behind it and where a profile has any module behind it, and a key module is
    /// refused by its answer ID as by its request ID. The module behind the gateway that is not fenced is still asked,
    /// by its own address byte.
    #[test]
    fn a_gateways_request_id_is_not_asked_without_an_address_byte() {
        let builtin = crate::vehicles::builtin();
        let keyed = crate::vehicles::parse(
            "t",
            "a test",
            "name = \"t\"\n[[module]]\ntx = 0x750\nrx = 0x758\next = 0x5C\nname = \"behind the gateway\"\n\
             kind = \"certification\"\n",
        )
        .unwrap();
        let fence = Fence::of(&[keyed]);
        let v = on(&builtin, Some("toyota"), &fence);
        sent_nothing(
            SimCar::new(),
            &v,
            &addr(0x750, "module"),
            &[],
            "750.5C (the certification module) is fenced",
        );
        sent_nothing(
            SimCar::new(),
            &v,
            &behind_gateway(0x5C, "module"),
            &[],
            "certification module: identity only",
        );
        assert_eq!(
            v.kept_to_identity(&behind_gateway(0x40, "main body"), &[]),
            None,
            "its neighbor behind the same gateway is not the key module"
        );
        // with no key module known there: still a gateway's ID, by the profile's module behind it
        let open = Fence::default();
        sent_nothing(
            SimCar::new(),
            &on(&builtin, Some("toyota"), &open),
            &addr(0x750, "module"),
            &[],
            "750 is a gateway's request ID",
        );
        // a key module asked by its answer ID
        let cluster = crate::fence::one_for_test(0x7C0, crate::fence::Kind::Immobilizer);
        sent_nothing(
            SimCar::new(),
            &on(&builtin, Some("toyota"), &cluster),
            &addr(0x7C8, "module"),
            &[],
            "7C0 (the immobilizer module) is fenced",
        );
    }

    /// Where the VIN says one make and another is named by hand, the gates of both hold: a module one profile names
    /// and the other does not is sent nothing, the caution of either keeps a module of unknown kind off, and the maps
    /// are walked only where both makes keep them.
    #[test]
    fn the_gates_of_both_makes_hold_when_two_are_named() {
        let profiles = crate::vehicles::builtin();
        let open = Fence::default();
        let both = |make, also| Vehicle {
            also: Some(also),
            ..on(&profiles, Some(make), &open)
        };
        // the cluster is Toyota's 7C0; Ford's profile names nothing there
        sent_nothing(
            SimCar::new(),
            &both("toyota", "ford"),
            &addr(0x7C0, "instrument cluster"),
            &[],
            "the ford profile names no module at 7C0",
        );
        // GM's caution holds on a GM whatever make is named beside it
        sent_nothing(
            SimCar::gm(),
            &both("gm", "toyota"),
            &addr(0x241, "found by a sweep"),
            &[],
            "by the gm profile's gates",
        );
        // the Toyota's ABS stays a chassis module with Ford named beside it (Ford's profile names nothing at 7B0)
        sent_nothing(
            SimCar::new(),
            &both("toyota", "ford"),
            &addr(0x7B0, "module"),
            &[],
            "the ford profile names no module at 7B0",
        );
        // the engine, which both name: read, but its maps are not walked, since Ford's profile does not keep them
        let (mut elm, sent) = recorded(SimCar::new());
        let got = module(
            &mut elm,
            &mut pacer(),
            &both("toyota", "ford"),
            &addr(0x7E0, "engine (ECM)"),
            &[],
        )
        .unwrap();
        assert!(got.codes.is_ok() && got.identification.is_ok());
        assert!(got
            .local
            .unwrap_err()
            .contains("the ford profile does not say"));
        assert!(!requests(&sent).iter().any(|r| r.starts_with("21")));
        // the same make named twice is one make
        assert_eq!(both("toyota", "Toyota").makes(), [Some("toyota")]);
    }

    /// A module Icarus cannot reach as module data reaches one is refused by each read with the reason and nothing
    /// sent: 29-bit IDs, a second bus, an 11-bit ID on a 29-bit vehicle.
    #[test]
    fn a_module_out_of_reach_is_sent_nothing() {
        let profiles = crate::vehicles::builtin();
        let fence = Fence::default();
        let gauges = set_of(
            "honda",
            "name = \"gauges\"\ntx = 0x18DA60F1\nrx = 0x18DAF160\nids = \"can29\"\nkind = \"body\"",
            &profiles,
        );
        let cluster = set_of(
            "honda",
            "name = \"a body module\"\ntx = 0x7C0\nkind = \"body\"",
            &profiles,
        );
        let cases: [(SimCar, &str, Option<&Loaded>, ModuleAddr, &str); 3] = [
            (
                SimCar::honda(),
                "honda",
                Some(&gauges),
                addr(0x18DA_60F1, "gauges"),
                "not reachable yet: 29-bit CAN IDs",
            ),
            (
                SimCar::ford(true),
                "ford",
                None,
                ModuleAddr {
                    bus: Some("ms-can".into()),
                    ..addr(0x726, "BCM (body)")
                },
                "not reachable yet: on a second CAN bus",
            ),
            (
                SimCar::honda(),
                "honda",
                Some(&cluster),
                addr(0x7C0, "a body module"),
                "this vehicle's CAN carries 29-bit IDs",
            ),
        ];
        for (car, make, set, m, word) in cases {
            let (mut elm, sent) = recorded(car);
            let v = Vehicle {
                set,
                ..on(&profiles, Some(make), &fence)
            };
            let mut p = pacer();
            let got = module(&mut elm, &mut p, &v, &m, &[]).unwrap();
            for why in [
                got.codes.unwrap_err(),
                got.identification.unwrap_err(),
                got.local.unwrap_err(),
            ] {
                assert!(
                    why.contains(word) && why.ends_with("nothing was sent to it"),
                    "{m:?}: {why}"
                );
            }
            assert!(sent.lock().unwrap().is_empty(), "{m:?}");
        }
    }

    /// ICA-100 on this path: a chassis module (the ABS, by the Toyota profile's name for 7B0) has neither sweep run
    /// on it, only the one code request; and a module its own file calls a chassis module is swept by exactly the
    /// identifiers that file lists.
    #[test]
    fn a_chassis_module_is_swept_only_by_what_its_file_lists() {
        let (profiles, fence) = (crate::vehicles::builtin(), Fence::default());
        let (mut elm, sent) = recorded(SimCar::new());
        let mut p = pacer();
        let v = on(&profiles, Some("toyota"), &fence);
        let abs = module(&mut elm, &mut p, &v, &addr(0x7B0, "module"), &[]).unwrap();
        assert_eq!(abs.codes.unwrap().got, Got::Refused(0x11), "KWP2000 only");
        let block_why = abs.identification.unwrap_err();
        let local_why = abs.local.unwrap_err();
        assert!(
            block_why.contains("none of 22 F180-F1FF is listed"),
            "{block_why}"
        );
        assert!(
            local_why.contains("none of 21 00-FF is listed"),
            "{local_why}"
        );
        for why in [block_why, local_why] {
            assert!(
                why.contains("chassis and driver-assist")
                    && why.ends_with("nothing was sent to it"),
                "{why}"
            );
        }
        assert_eq!(requests(&sent), ["190A", "190A"]);
        // the cluster's address in a set whose file calls it the ABS, listing three of the block, one outside it, one
        // the block leaves out, and no map
        let set = set_of(
            "toyota",
            "name = \"ABS\"\ntx = 0x7C0\n\n\
             [[request]]\nservice = 0x22\nident = 0xF187\n\n\
             [[request]]\nservice = 0x22\nident = 0xF195\n\n\
             [[request]]\nservice = 0x22\nident = 0xF198\n\n\
             [[request]]\nservice = 0x22\nident = 0xF1A2\n\n\
             [[request]]\nservice = 0x22\nident = 0xDE00\n\n\
             [[request]]\nservice = 0x21\nident = 0x25",
            &profiles,
        );
        assert!(set.refused.is_empty(), "{:?}", set.refused);
        let v = Vehicle {
            set: Some(&set),
            ..v
        };
        let m = addr(0x7C0, "module");
        let got = block(&mut elm, &mut p, &v, &m).unwrap();
        assert_eq!(
            requests(&sent),
            ["22F187", "22F195", "22F1A2", "22F1A2"],
            "what its file lists of the block, and not the shop's F198"
        );
        assert!(got.listed_only);
        assert_eq!(
            got.lines()[0],
            "22 F180-F1FF: 2 of 3 asked answered (only the identifiers its module-data file lists: a chassis or \
             driver-assist module)"
        );
        // its file lists a local identifier but not the map at 00: no map is asked, and that is what is said
        let walk = local(&mut elm, &mut p, &v, &m).unwrap();
        assert!(requests(&sent).is_empty());
        assert_eq!(
            walk.lines(),
            [
                "21 00 was not asked: its module-data file does not list 21 00, and a chassis or driver-assist module \
                 is asked only what its file lists"
            ]
        );
        // a file that has the module answering elsewhere is not taken for it
        let elsewhere = ModuleAddr {
            rx: Some(0x7C9),
            ..addr(0x7C0, "module")
        };
        let why = block(&mut elm, &mut p, &v, &elsewhere).unwrap_err();
        assert!(why.contains("answering from 7C8, not 7C9"), "{why}");
        assert!(requests(&sent).is_empty());
    }

    /// A link that notes the counted time of every request it passes on.
    struct Timed<'a>(&'a mut dyn Link, Vec<Instant>);
    impl Link for Timed<'_> {
        fn request(&mut self, d: &[u8]) -> Result<Vec<Answer>, ObdError> {
            self.1.push(fake_now());
            self.0.request(d)
        }
        fn request_to(&mut self, tx: u32, rx: u32, d: &[u8]) -> Result<Vec<Answer>, ObdError> {
            self.1.push(fake_now());
            self.0.request_to(tx, rx, d)
        }
        fn protocol(&self) -> Protocol {
            self.0.protocol()
        }
        fn adapter(&self) -> String {
            self.0.adapter()
        }
        fn voltage(&mut self) -> Option<f64> {
            self.0.voltage()
        }
        fn set_ext(&mut self, ext: Option<u8>) -> Result<(), ObdError> {
            self.0.set_ext(ext)
        }
    }

    /// Every request discovery sends is at least the pacer's least gap after the one before, a pending answer's second
    /// asking and a refusal's confirmation included, and the first one that long after the call began (whatever the
    /// caller read just before it). By the pacer's own counted clock: no wall clock is read.
    #[test]
    fn every_request_waits_the_pacers_gap() {
        let (profiles, fence) = (crate::vehicles::builtin(), Fence::default());
        let v = on(&profiles, Some("toyota"), &fence);
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        // a fresh pacer for each call, as a command makes one after reading a module's identity by other means
        for tx in [0x7C0, 0x7E0] {
            let mut link = Timed(&mut elm, Vec::new());
            let mut p = pacer();
            let began = fake_now();
            let got = module(&mut link, &mut p, &v, &addr(tx, "module"), &[]).unwrap();
            assert!(got.codes.is_ok() && got.identification.is_ok() && got.local.is_ok());
            let times = link.1;
            assert!(times.len() > BLOCK_READS && times.len() <= MODULE_MAX);
            assert!(times[0] - began >= moddata::MIN_GAP, "{tx:03X}: the first");
            for (i, w) in times.windows(2).enumerate() {
                assert!(
                    w[1] - w[0] >= moddata::MIN_GAP,
                    "{tx:03X}: requests {i} and {} were {:?} apart",
                    i + 1,
                    w[1] - w[0]
                );
            }
            // the pacer counted every request but the one sent again within a read: the cluster's pending answer
            let within = usize::from(tx == 0x7C0);
            assert_eq!(times.len(), p.sent as usize + within, "{tx:03X}");
        }
        let mut link = Timed(&mut elm, Vec::new());
        let began = fake_now();
        info_types(&mut link, &mut pacer()).unwrap();
        assert!(link.1[0] - began >= moddata::MIN_GAP, "09 00");
    }

    /// No loop on a silent module: three reads in a row without an answer end the module's reads (the pacer's rule),
    /// with what was asked kept, and the reads that would follow are not started.
    #[test]
    fn a_silent_module_is_left_after_three_unanswered_reads() {
        let (profiles, fence) = (crate::vehicles::builtin(), Fence::default());
        // a module the vehicle's set names where the simulated vehicle has none
        let set = set_of(
            "toyota",
            "name = \"a body module\"\ntx = 0x7A0\nkind = \"body\"",
            &profiles,
        );
        let v = Vehicle {
            set: Some(&set),
            ..on(&profiles, Some("toyota"), &fence)
        };
        let (mut elm, sent) = recorded(SimCar::new());
        let mut p = pacer();
        let nobody = addr(0x7A0, "nothing answers here");
        let got = module(&mut elm, &mut p, &v, &nobody, &[]).unwrap();
        assert_eq!(requests(&sent), ["190A", "22F180", "22F181"]);
        assert_eq!(got.codes.unwrap().got, Got::Silent);
        let read = got.identification.unwrap();
        assert_eq!(read.asked, [(0xF180, Got::Silent), (0xF181, Got::Silent)]);
        let left = "7A0 left three reads in a row unanswered (ignition off?)";
        assert_eq!(read.ended.as_deref(), Some(left));
        assert_eq!(
            got.local.unwrap_err(),
            format!(
                "7A0: its local identifiers (21) are not read ({left}); nothing was sent for it"
            )
        );
        // and the rest of the session sends it nothing
        let again = codes(&mut elm, &mut p, &v, &nobody).unwrap();
        assert_eq!(again.got, Got::NotAsked(left.into()));
        let walk = local(&mut elm, &mut p, &v, &nobody).unwrap();
        assert_eq!(walk.lines(), [format!("21 00 was not asked: {left}")]);
        assert!(requests(&sent).is_empty(), "nothing more was sent to it");
    }

    /// "Busy" is a result, not something to ask around: a module that still answers busy after `uds`'s four tries has
    /// that kept for the identifier, the read ends, and the reads of that module that would follow are not started.
    #[test]
    fn a_module_still_busy_ends_its_reads_with_that_kept() {
        let (profiles, fence) = (crate::vehicles::builtin(), Fence::default());
        let v = on(&profiles, Some("toyota"), &fence);
        let (mut elm, sent) = recorded(SimCar::new().busy_module(0x7C0));
        let got = module(
            &mut elm,
            &mut pacer(),
            &v,
            &addr(0x7C0, "instrument cluster"),
            &[],
        )
        .unwrap();
        // its codes (the first answer pending), then four tries at the first identifier, and nothing after
        assert_eq!(
            requests(&sent),
            ["190A", "190A", "22F180", "22F180", "22F180", "22F180"]
        );
        assert!(got.codes.unwrap().supported.is_some());
        let read = got.identification.unwrap();
        assert_eq!(read.asked, [(0xF180, Got::Refused(0x21))]);
        assert_eq!(read.asked[0].1.exists(), None, "busy says nothing of it");
        let busy = "7C0 was still busy after 4 tries (7F 21: busy, repeat the request)";
        assert_eq!(
            read.lines(),
            [
                "22 F180-F1FF: 0 of 1 asked answered".to_string(),
                "F180  still busy after 4 tries (7F 21: busy, repeat the request)".to_string(),
                format!("ended early: {busy}; the rest was not asked"),
            ]
        );
        assert_eq!(
            got.local.unwrap_err(),
            format!(
                "7C0: its local identifiers (21) are not read ({busy}); nothing was sent for it"
            )
        );
    }

    /// A module that refuses read after read the same way for now (conditions not correct) is not asked all of the
    /// block: three in a row end the read. Its other reads are still made, since the reason was that service's.
    #[test]
    fn the_same_refusal_three_reads_in_a_row_ends_a_read() {
        let (profiles, fence) = (crate::vehicles::builtin(), Fence::default());
        let v = on(&profiles, Some("toyota"), &fence);
        let mut refusing = Scripted::new(&[], |_, d| vec![0x7F, d[0], 0x22]);
        let got = module(
            &mut refusing,
            &mut pacer(),
            &v,
            &addr(0x7C0, "instrument cluster"),
            &[],
        )
        .unwrap();
        assert_eq!(refusing.count(&[0x19]), 1);
        assert_eq!(refusing.count(&[0x22]), SAME_REFUSALS);
        assert_eq!(refusing.count(&[0x21]), 1);
        let read = got.identification.unwrap();
        assert_eq!(read.asked.len(), SAME_REFUSALS);
        assert!(read.asked.iter().all(|a| a.1 == Got::Refused(0x22)));
        let why = read.ended.unwrap();
        assert!(
            why.starts_with("7C0 refused 3 reads in a row the same way (7F 22:"),
            "{why}"
        );
        // a different reason in between starts the count again
        let mut mixed = Scripted::new(
            &[
                Some(&[0x7F, 0x22, 0x22]),
                Some(&[0x7F, 0x22, 0x22]),
                Some(&[0x7F, 0x22, 0x13]),
                Some(&[0x7F, 0x22, 0x22]),
                Some(&[0x7F, 0x22, 0x22]),
            ],
            |_, d| vec![d[0] + 0x40, d[1], d[2], 0x01],
        );
        let read = block(
            &mut mixed,
            &mut pacer(),
            &v,
            &addr(0x7C0, "instrument cluster"),
        )
        .unwrap();
        assert_eq!((read.asked.len(), read.ended), (BLOCK_READS, None));
    }

    /// A refusal names no identifier, so before it is kept (for the session, and as "not there" in the vehicle's
    /// record) it is asked once more, paced: a late refusal of the read before is then not held against this one,
    /// and one that comes again is believed.
    #[test]
    fn a_refusal_is_asked_once_more_before_it_is_kept() {
        let (profiles, fence) = (crate::vehicles::builtin(), Fence::default());
        let v = on(&profiles, Some("toyota"), &fence);
        let mut late = Scripted::new(
            // F180: a refusal, then its value when asked again. F181: refused twice
            &[
                Some(&[0x7F, 0x22, 0x31]),
                Some(&[0x62, 0xF1, 0x80, 0xAA]),
                Some(&[0x7F, 0x22, 0x31]),
                Some(&[0x7F, 0x22, 0x31]),
            ],
            |_, d| vec![d[0] + 0x40, d[1], d[2], 0x01],
        );
        let mut p = pacer();
        let read = block(&mut late, &mut p, &v, &addr(0x7C0, "instrument cluster")).unwrap();
        assert_eq!(
            read.asked[..3],
            [
                (0xF180, Got::Data(vec![0xAA])),
                (0xF181, Got::Refused(0x31)),
                (0xF182, Got::Data(vec![0x01]))
            ]
        );
        assert_eq!(late.sent.len(), BLOCK_READS + 2, "two reads asked twice");
        assert_eq!(p.sent as usize, BLOCK_READS + 2, "each paced as a request");
        assert_eq!(read.ended, None);
    }

    /// A module at its worst within the rules: every first asking answered "response pending", every map listing two
    /// identifiers and the next map, everything else not there. Each read stops at its own bound, the request after
    /// it refused unsent, and the three together stay under `MODULE_MAX`.
    fn worst(n: usize, d: &[u8]) -> Vec<u8> {
        if n % 2 == 1 {
            return vec![0x7F, d[0], 0x78];
        }
        match d {
            [0x21, base] if base % 0x20 == 0 => vec![0x61, *base, 0x48, 0x00, 0x00, 0x01],
            [0x19, 0x0A] => vec![0x7F, 0x19, 0x12],
            _ => vec![0x7F, d[0], 0x31],
        }
    }

    /// The most a call sends holds whatever the module does: the codes, the block, the local identifiers and all
    /// three together.
    #[test]
    fn a_call_never_sends_more_than_its_budget() {
        assert_eq!(
            (CODES_MAX, BLOCK_MAX, LOCAL_MAX, MODULE_MAX),
            (8, 264, 64, 336)
        );
        let (profiles, fence) = (crate::vehicles::builtin(), Fence::default());
        let v = on(&profiles, Some("toyota"), &fence);
        let cluster = addr(0x7C0, "instrument cluster");
        // the codes at their most: pending three times and a refusal, and the same again to confirm it
        let slow: [Option<&[u8]>; 8] = [
            Some(&[0x7F, 0x19, 0x78]),
            Some(&[0x7F, 0x19, 0x78]),
            Some(&[0x7F, 0x19, 0x78]),
            Some(&[0x7F, 0x19, 0x12]),
            Some(&[0x7F, 0x19, 0x78]),
            Some(&[0x7F, 0x19, 0x78]),
            Some(&[0x7F, 0x19, 0x78]),
            Some(&[0x7F, 0x19, 0x12]),
        ];
        let mut link = Scripted::new(&slow, absent);
        let got = codes(&mut link, &mut pacer(), &v, &cluster).unwrap();
        assert_eq!((link.sent.len(), got.got), (CODES_MAX, Got::Refused(0x12)));
        // the whole module at its worst
        let mut link = Scripted::new(&[], worst);
        let got = module(&mut link, &mut pacer(), &v, &cluster, &[]).unwrap();
        assert_eq!(
            link.count(&[0x19]),
            4,
            "pending, refused, and the same again"
        );
        assert_eq!(link.count(&[0x22]), BLOCK_MAX, "and not one more");
        assert_eq!(link.count(&[0x21]), LOCAL_MAX, "and not one more");
        assert!(link.sent.len() <= MODULE_MAX);
        let read = got.identification.unwrap();
        // four requests an identifier (pending and refused, twice), then the budget
        assert_eq!(read.asked.len(), BLOCK_MAX / 4 + 1);
        assert!(read
            .ended
            .unwrap()
            .contains("the requests this call may send are spent"));
        let walk = got.local.unwrap();
        assert_eq!(walk.maps.len(), MAPS, "every map lists the next");
        assert_eq!(walk.listed.len(), 2 * MAPS);
        // two requests a map, four a neighbor, then the budget
        assert_eq!(walk.neighbors.len(), (LOCAL_MAX - 2 * MAPS) / 4 + 1);
        assert!(walk.neighbors.len() <= MAX_NEIGHBORS);
        assert!(walk.not_asked > 0);
        assert!(walk
            .ended
            .unwrap()
            .contains("the requests this call may send are spent"));
        // with the module answering at once, no more than sixteen neighbors are asked
        let mut link = Scripted::new(&[], |_, d| match d {
            [0x21, base] if base % 0x20 == 0 => vec![0x61, *base, 0x48, 0x00, 0x00, 0x01],
            _ => vec![d[0] + 0x40, d[1], 0x00],
        });
        let walk = local(&mut link, &mut pacer(), &v, &cluster).unwrap();
        assert_eq!((walk.neighbors.len(), walk.not_asked), (MAX_NEIGHBORS, 16));
        assert_eq!(link.sent.len(), MAPS + MAX_NEIGHBORS);
    }

    /// The session's Read-Only floor, a guest session and the vehicle's own Read-Only switch change nothing about
    /// these reads, since none of them could change the vehicle: they go as before, and the switch is not even asked
    /// (no VIN read).
    #[test]
    fn a_read_only_guest_session_reads_the_same() {
        let (profiles, fence) = (crate::vehicles::builtin(), Fence::default());
        let v = on(&profiles, Some("toyota"), &fence);
        let m = addr(0x7E0, "engine (ECM)");
        let plain = {
            let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
            module(&mut elm, &mut pacer(), &v, &m, &[]).unwrap()
        };
        crate::lock::switch_for_test(&[crate::sim::VIN]);
        crate::lock::hold_session_read_only();
        crate::guest::switch(true);
        assert!(crate::lock::session_read_only() && crate::guest::on());
        let (mut elm, sent) = recorded(SimCar::new());
        let mut p = pacer();
        assert_eq!(info_types(&mut elm, &mut p).unwrap().len(), 2);
        assert_eq!(module(&mut elm, &mut p, &v, &m, &[]).unwrap(), plain);
        let asked = requests(&sent);
        assert!(asked.len() > BLOCK_READS);
        assert!(!asked.iter().any(|r| r == "0902"), "the VIN was not read");
        crate::guest::switch(false);
        crate::lock::switch_for_test(&[]);
    }

    /// The reads go through any link the same way: a Linux CAN interface (and so the Mongoose) and a J2534 device (and
    /// so the OpenPort) give what the ELM327 gives, the cluster's pending answer included.
    #[test]
    fn every_kind_of_link_reads_the_same() {
        use crate::canlink::{CanLink, SimBus};
        use crate::passthru::{PassThruLink, SimPassThru};
        let (profiles, fence) = (crate::vehicles::builtin(), Fence::default());
        let v = on(&profiles, Some("toyota"), &fence);
        let read = |link: &mut dyn Link| {
            let mut p = pacer();
            let types = info_types(link, &mut p).unwrap();
            let modules: Vec<Module> = [(0x7E0, "engine (ECM)"), (0x7C0, "instrument cluster")]
                .into_iter()
                .map(|(tx, name)| module(link, &mut p, &v, &addr(tx, name), &[]).unwrap())
                .collect();
            (types, modules)
        };
        let elm = read(&mut Elm::connect(Box::new(SimCar::new())).unwrap());
        assert_eq!(elm.1[0].local.as_ref().unwrap().listed.len(), 5);
        assert!(elm.1[1].codes.as_ref().unwrap().supported.is_some());
        let can = read(&mut CanLink::connect(SimBus::new(SimCar::new()), "vcan0").unwrap());
        assert_eq!(can, elm);
        let j2534 = read(&mut PassThruLink::connect(SimPassThru::new(SimCar::new())).unwrap());
        assert_eq!(j2534, elm);
    }

    /// Every refusal code ICA-125 names is a result with its own words: not there (11, 12, 31), there but locked (33),
    /// still busy (21, and 78 pending), and anything else refused for now.
    #[test]
    fn what_a_refusal_says_of_what_was_asked() {
        for code in [0x11, 0x12, 0x31] {
            let got = Got::Refused(code);
            assert_eq!(got.exists(), Some(false), "{code:02X}");
            assert!(got.words().starts_with("not there (7F"), "{}", got.words());
        }
        assert_eq!(Got::Refused(0x33).exists(), Some(true));
        assert!(Got::Refused(0x33).words().starts_with("exists, locked"));
        for code in [0x21, 0x78] {
            assert_eq!(Got::Refused(code).exists(), None);
            assert!(Got::Refused(code)
                .words()
                .starts_with("still busy after 4 tries"));
        }
        for code in [0x22, 0x7E, 0x7F, 0x13] {
            assert_eq!(Got::Refused(code).exists(), None);
            assert!(Got::Refused(code).words().starts_with("refused for now"));
        }
        assert_eq!(Got::Data(vec![1]).words(), "answered, 1 byte");
        assert_eq!(Got::Data(vec![]).exists(), Some(true));
        assert_eq!(
            (Got::Silent.exists(), Got::Silent.words()),
            (None, "no answer".into())
        );
    }
}
