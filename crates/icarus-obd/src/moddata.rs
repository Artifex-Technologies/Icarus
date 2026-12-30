//! Module data on a vehicle: each module's own live values (a dealer tool's data list), read with read-only requests from
//! definition sets (`icarus_core::moddata`: the format, the importers and the decoder).
//!
//! Where sets come from:
//! - built in (`crates/icarus-obd/data`): only sets Icarus may ship, `source.from = "Icarus"`. Today the simulated vehicle's,
//!   applied only to its VIN.
//! - the user's library, `~/.config/icarus/data/<set>/`: every import (`icarus import obdb`) and hand-written sets. A user
//!   set with a built-in set's name replaces it.
//! - per vehicle, `<vehicle folder>/Definitions/module-data.toml`: which set the vehicle uses and what each request did on it
//!   (answered, refused, too short), and the values the owner checked.
//!
//! **The gates**, checked when a set is loaded and again before every request (a hand-edited file cannot get past them):
//! 1. services 21, 22 and 1A only, built by Icarus from the identifier, and `uds::check_read_only` on the bytes; 1A is kept
//!    for identity (a later build), so no data request uses it yet; never 22 F190 (the VIN) or 22 F18C (a module's serial
//!    number), identity that tells one vehicle from every other (`capture::IDENTIFYING`);
//! 2. the request ID is one module's (`vehicles::request_id_refused`: never 7DF, never 7E8-7EF or another answer ID the
//!    profiles know), not the answer ID of any module in the set, and not its own answer ID;
//! 3. airbag and occupant modules (`actuator::is_airbag`, a source's "airbag" type, or an address any vehicle profile
//!    names as its airbag module): identity only, no data requests; and where the vehicle's make (or the set's, when they
//!    differ: the stricter holds; `Gates::for_vehicle`) has no profile naming its airbag module (GM, Honda, Nissan,
//!    Stellantis, BMW... today; Honda's names only a 29-bit one, which leaves its 11-bit modules under this caution), or
//!    is not known, a module whose kind is not known (no `kind`, not in the profile) gets none either: it could be the
//!    airbag module; and on 29-bit CAN or K-line a module whose kind is not known gets none on any make, since the airbag
//!    list (`actuator::is_airbag_at`: 11- and 29-bit CAN IDs, K-line and DoIP addresses) knows few such addresses
//!    (`Gates::unknown_kind`, ICA-108; clearing asks the same, `clear::refused_on`, ICA-200);
//!    immobilizer, smart-key and certification modules (`fence`: by their file's kind or name, or an address any vehicle
//!    profile or another set's file gives one of those kinds; 29-bit IDs too): identity only, as the airbag module;
//!    one request ID is one module: a second module file on the same ID without an address byte, answering from another
//!    ID, gets no data requests (the modules behind one gateway share its ID and are told apart by their address bytes);
//!    several files on one module (the same request ID, address byte and answer ID) are its variants (ICA-184), and
//!    only the one picked for the vehicle gets data requests (`Loaded::pick_with`): the one I choose now, else the file
//!    whose identity fingerprint the module's identity read matches (22 F187-F197 without the VIN, asked only of a
//!    module these gates let data requests reach), else the one kept for the vehicle (`[[variant]]` in its
//!    `module-data-variants.toml`) where the identity allows it; with none of these, none of them;
//!    a sweep (reads of identifiers no file lists: the as-built block, discovery's reads in `discover`) passes
//!    `Gates::sweep` besides
//!    (ICA-100): chassis and driver-assist modules (ABS and stability control, brakes, steering, radar, cameras, cruise,
//!    lane and parking assistance; by their kind, their name, or the vehicle profile's name for their address) get
//!    identity only, unless their own module file lists identifiers of the sweep, which are then the only ones read. A
//!    module file's own requests are listed by definition, so module data reads them as before;
//! 4. reachable: 11-bit CAN, or 29-bit CAN at an address shaped like one module's (`one_wide_module`, ICA-304), on the main
//!    bus; a 29-bit module of an 11-bit vehicle through the adapter's switch and back, as a scan does (`on_bus`);
//! 5. no request that needs a diagnostic session is sent here; since ICA-189, `sessionread` reads those that need the
//!    extended session (10 03), and only those, inside it, for a vehicle with session reads switched on, behind its own
//!    checks and allow-list (never the programming session, never on a Read-Only vehicle or in a guest session);
//! 6. the request's model years include the vehicle's;
//! 7. paced (`Pacer`): at least 50 ms between requests (counted from the end of the last one, and between the resends of
//!    one request too: `uds::read_data` waits through the pacer's clock), each no more often than its `every`, a busy
//!    module slowed down; a refused request (not there, security, a session Icarus does not open: asked once more first,
//!    since a refusal names no identifier and could be a late one to an earlier request), one that keeps failing or a
//!    silent module dropped for the session.
//!
//! A refused or skipped request is always listed with its reason, never left out silently.

use crate::elm::ObdError;
use crate::link::Link;
use crate::uds::{self, DataAnswer};
use crate::vehicles::Profile;
use icarus_core::moddata::{
    self as md, capture, units, Ids, ModuleDef, RequestDef, SetInfo, Shown, ValueDef,
};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub use icarus_core::moddata::{Imported, ModuleHead};

/// A set as loaded: its modules with every refused request taken out (and listed in `refused`).
#[derive(Clone, Debug)]
pub struct Loaded {
    pub set: SetInfo,
    pub modules: Vec<ModuleDef>,
    /// (what, why) for every request the gates refused, and every file that could not be read.
    pub refused: Vec<(String, String)>,
    /// "built in", or the set's folder.
    pub source: String,
    pub gates: Gates,
    /// Every file of a module that has several in the set (its variants, ICA-184), as read: in `modules` they get no
    /// data requests until one is picked for the vehicle (`pick_variants`).
    pub variants: Vec<ModuleDef>,
}

impl Loaded {
    /// The module at request ID `tx` (without an address byte): of a module with several files, the one picked.
    pub fn module(&self, tx: u32) -> Option<&ModuleDef> {
        let at = |m: &&ModuleDef| m.module.tx == tx && m.module.ext.is_none();
        self.modules
            .iter()
            .filter(at)
            .find(|m| !m.requests.is_empty())
            .or_else(|| self.modules.iter().find(at))
    }

    /// Picks, for each module with several files in the set (variants, ICA-184), the one this vehicle's module is, in this
    /// order: a file chosen for this run (`explicit`: a choice I made now, `obd data --variant` or the Modules page); the
    /// one file whose identity fingerprint (`[module] identity`) the module's identity read matches; the file kept for the
    /// vehicle (`kept`, its state), where the identity matched none of the files or the kept one is among those it
    /// matched. The others keep no data requests. A module none of that picks is returned to be asked about, and none of
    /// its files is read. Only a module the gates would let data requests reach is asked who it is, by `identity` (on a
    /// vehicle, `variant_identity`: the identity read every scan makes, without the VIN): never one any file calls an
    /// airbag or key module, one of unknown kind under the caution, a second module on one request ID, or one not
    /// reachable. A read that fails leaves that module to be asked about, and the others are picked all the same.
    pub fn pick_with(
        &mut self,
        identity: &mut dyn FnMut(&ModuleDef) -> Result<Option<IdentityValues>, ObdError>,
        explicit: &dyn Fn(Place) -> Option<String>,
        kept: &dyn Fn(Place) -> Option<(String, bool)>,
    ) -> Picked {
        let mut places: Vec<Place> = Vec::new();
        for m in &self.variants {
            if !places.contains(&place(m)) {
                places.push(place(m));
            }
        }
        let mut out = Picked::default();
        for at in places {
            let files: Vec<&ModuleDef> = self.variants.iter().filter(|m| place(m) == at).collect();
            if files.iter().all(|m| m.requests.is_empty()) || self.whole_refused(at) {
                continue;
            }
            let among = |c: Option<String>| c.filter(|c| files.iter().any(|m| m.file == *c));
            let label = files[0].module.label();
            let n = files.len();
            let explicit = among(explicit(at));
            let (kept, over) = match kept(at) {
                Some((c, over)) => (among(Some(c)), over),
                None => (None, false),
            };
            let (pick, how) = if let (None, Some(c), true) = (&explicit, &kept, over) {
                // a choice I kept against what the identity said: it holds until I choose again
                (
                    c.clone(),
                    "chosen for this vehicle over its identity".to_string(),
                )
            } else {
                let read = identity(files[0]);
                let matched: Vec<&str> = files
                    .iter()
                    .filter(|m| {
                        read.as_ref().is_ok_and(|r| {
                            r.as_ref()
                                .is_some_and(|r| m.module.identity.iter().any(|f| f.matches(r)))
                        })
                    })
                    .map(|m| m.file.as_str())
                    .collect();
                let kept = kept.filter(|c| matched.len() < 2 || matched.contains(&c.as_str()));
                match (matched.as_slice(), kept) {
                    // a choice made now wins; against the one file the identity matches, it is said and kept as such
                    ([one], _) if explicit.as_deref().is_some_and(|c| c != *one) => {
                        out.overridden.push(at);
                        let c = explicit.clone().unwrap_or_default();
                        (
                            c,
                            format!("as chosen, over its identity, which matches {one}"),
                        )
                    }
                    _ if explicit.is_some() => (
                        explicit.clone().unwrap_or_default(),
                        "as chosen".to_string(),
                    ),
                    ([one], _) => (one.to_string(), "its identity matches it".to_string()),
                    (_, Some(c)) => (c, "as chosen for this vehicle".to_string()),
                    (many, None) => {
                        out.asks.push(VariantAsk {
                            place: at,
                            label,
                            name: files[0].module.name.clone(),
                            files: files
                                .iter()
                                .map(|m| {
                                    let prints: Vec<String> =
                                        m.module.identity.iter().map(|f| f.words()).collect();
                                    (m.file.clone(), prints.join("; "))
                                })
                                .collect(),
                            why: match (&read, many.len()) {
                                (Err(e), _) => format!("its identity could not be read ({e})"),
                                (Ok(None), _) => "its identity could not be read".into(),
                                (Ok(Some(_)), 0) => "its identity matches none of them".into(),
                                (Ok(Some(_)), k) => format!("its identity matches {k} of them"),
                            },
                        });
                        continue;
                    }
                }
            };
            out.notes.push(format!(
                "{label}: {pick} of its {n} files (variants), {how}"
            ));
            self.gates.picks.insert(at, pick);
            for m in self.modules.iter_mut().filter(|m| place(m) == at) {
                if let Some(f) = files.iter().find(|f| f.file == m.file) {
                    m.requests = f.requests.clone();
                }
            }
            let prefix = format!("{label} ");
            self.refused
                .retain(|(what, why)| !(why == UNPICKED && what.starts_with(&prefix)));
        }
        let refused = gate(&mut self.modules, &self.gates);
        self.refused.extend(refused);
        out
    }

    /// Whether the gates would let no data request reach the module at `at` with any of its files in place: what one
    /// file says of another on its request ID (an airbag or key module, a second module: `whole_refusals`), what its own
    /// files say (`Gates::module_refused`), or a module not reachable.
    fn whole_refused(&self, at: Place) -> bool {
        let mut trial = self.modules.clone();
        for m in trial.iter_mut().filter(|m| place(m) == at) {
            if let Some(f) = self.variants.iter().find(|f| f.file == m.file) {
                m.requests = f.requests.clone();
            }
        }
        let wholes = whole_refusals(&trial, &self.gates);
        trial.iter().zip(&wholes).any(|(m, w)| {
            place(m) == at
                && (w.is_some() || self.gates.module_refused(m).is_some() || reachable(m).is_err())
        })
    }

    /// `pick_with` on the vehicle on `link`: each module asked by its identity read (`variant_identity`), the choices made
    /// for this run (`run`) first, the vehicle's kept ones (`state`) where they count. A stand-in (the simulated vehicle,
    /// a replayed capture) keeps no choice, so its state's are not taken.
    pub fn pick_variants(
        &mut self,
        link: &mut dyn Link,
        state: &State,
        run: &[VariantChoice],
    ) -> Picked {
        let find = |list: &[VariantChoice], at: Place| {
            list.iter()
                .rev()
                .find(|c| (c.module, c.ext) == at)
                .map(|c| (c.file.clone(), c.over_identity))
        };
        let none = State::default();
        let state = if link.stand_in().is_some() {
            &none
        } else {
            state
        };
        self.pick_with(
            &mut |m: &ModuleDef| variant_identity(link, m),
            &|at| find(run, at).map(|c| c.0),
            &|at| find(&state.variants, at),
        )
    }

    /// The set as used on a vehicle of make `vehicle` (None: not known): its gates rebuilt for the vehicle
    /// (`Gates::for_vehicle`), and the requests they refuse taken out and listed in `refused`.
    pub fn on_vehicle(&self, profiles: &[Profile], vehicle: Option<&str>) -> Loaded {
        let mut s = self.clone();
        s.gates = Gates::for_vehicle(profiles, &s.modules, &s.set.make, vehicle);
        s.gates.picks = self.gates.picks.clone();
        // the key modules other sets' files name (`load_all`) stay fenced
        s.gates.fence_also(&self.gates.fence);
        let refused = gate(&mut s.modules, &s.gates);
        s.refused.extend(refused);
        s
    }
}

/// `$XDG_CONFIG_HOME/icarus/data` (or `~/.config/icarus/data`).
pub fn user_dir() -> Option<PathBuf> {
    crate::vehicles::user_dir().and_then(|v| v.parent().map(|p| p.join("data")))
}

/// The built-in sets: (name, files).
fn builtin() -> Vec<(&'static str, &'static [(&'static str, &'static str)])> {
    vec![("sim", crate::sim::data())]
}

/// Why a module may not be sent data requests at all, if it may not: an airbag or occupant module (identity only), or a
/// request ID that is not one module's.
#[derive(Clone, Debug, Default)]
pub struct Gates {
    /// IDs never sent on: 7DF, every answer ID the profiles know, every answer ID in the set.
    skips: BTreeSet<u32>,
    profiles: Vec<Profile>,
    /// Set when the make's profile names no airbag module (or there is no profile for it): why a module of unknown kind
    /// gets no data request.
    caution: Option<String>,
    /// The request IDs the make's profile names without an extended address (a module there is of known kind): 11-bit, and
    /// 29-bit written whole.
    named: BTreeSet<u32>,
    /// The modules behind a gateway the make's profile names: (request ID, address byte).
    named_behind: BTreeSet<(u32, u8)>,
    /// What a public list says of modules behind a gateway (`vehicles::Listed`), for the reason a refusal gives: it opens
    /// nothing.
    listed_behind: BTreeMap<(u32, u8), String>,
    /// An import keeps the reads of a module behind a gateway that nothing names (`gate_imported`): they stay in its file,
    /// refused each time the set is loaded, until its file says what it is (`unnamed_behind_gateway`).
    importing: bool,
    /// Every address a vehicle profile (any make's) names as its airbag or occupant module: (request ID, extended
    /// address), and the answer IDs of those without one; 11- and 29-bit. A module there is the airbag module whatever its
    /// own file says.
    airbag_tx: BTreeSet<(u32, Option<u8>)>,
    airbag_rx: BTreeSet<u32>,
    /// Request IDs of the airbag list that the make's own profile names another module at (`not_airbag`): the set's make
    /// and the vehicle's.
    elsewhere: BTreeSet<u32>,
    /// The make is known (the set's and the vehicle's): a file's reads may go to the OBD-II computers (`obd_computer`).
    make_known: bool,
    /// Addresses (request ID, extended address) the vehicle's profile names as a chassis or driver-assist module (with
    /// the make unknown, every profile's): (the profile's id, the name it gives, what kind of module that is).
    chassis_at: BTreeMap<(u16, Option<u8>), (String, String, &'static str)>,
    /// The key modules (immobilizer, smart-key...) every vehicle profile names (`fence`), and those other sets'
    /// files name (`load_all`) or the caller knows of (`fence_also`).
    fence: crate::fence::Fence,
    /// For each module with several files in the set (variants, ICA-184), the file picked for this vehicle
    /// (`Loaded::pick_variants`): the only one of them that gets data requests.
    picks: BTreeMap<Place, String>,
}

/// What makes a module a chassis or driver-assist one (ICA-100): a word of its kind or name, in upper or lower case, whole
/// or as a part of a word run together (`ParkAssist`, `FrontCamera`). Brakes and stability control (ABS, the makers' names
/// for stability and traction control such as the Toyota profile's VSC and TRC and the Subaru profile's VDC, electric
/// parking brakes, suspension, yaw rate), steering (EPS, the Ford profile's PSCM, the steering angle sensor, the steering
/// column module), and driver assistance (radar, cameras, cruise and adaptive cruise, lane keeping and departure,
/// collision warning and braking, parking aids, blind-spot and cross-traffic warning, around-view cameras), with the
/// abbreviations module names commonly use for them. A word too many only keeps a sweep off a module; it never lets
/// anything be sent, so the list leans to too many.
const CHASSIS: &[(&str, &[&str])] = &[
    (
        "brake or stability control",
        &[
            "abs",
            "atrac",
            "brake",
            "brakes",
            "braking",
            "chassis",
            "dsc",
            "ebcm",
            "ebd",
            "ebs",
            "epb",
            "esc",
            "esp",
            "hdc",
            "kdss",
            "skid",
            "stability",
            "suspension",
            "tcs",
            "traction",
            "trc",
            "vdc",
            "vdim",
            "vsa",
            "vsc",
            "yaw",
        ],
    ),
    (
        "steering",
        &[
            "afs", "ehps", "epas", "eps", "mdps", "pscm", "sas", "sasm", "sccm", "steering",
        ],
    ),
    (
        "driver-assist",
        &[
            "acc",
            "adas",
            "aeb",
            "assist",
            "avm",
            "blind",
            "bsd",
            "bsm",
            "bsw",
            "camera",
            "cmbs",
            "collision",
            "cruise",
            "distronic",
            "drcc",
            "eyesight",
            "fcw",
            "icc",
            "ipma",
            "ipmb",
            "kafas",
            "lane",
            "lda",
            "ldw",
            "lidar",
            "lka",
            "lkas",
            "lta",
            "pam",
            "parking",
            "pcs",
            "pdc",
            "pksb",
            "radar",
            "rcta",
            "scc",
            "sodl",
            "sodr",
            "sonar",
            "spas",
            "ultrasonic",
        ],
    ),
];

/// The words of `text` as `chassis_kind` matches them, lower case: each run of letters and digits whole, and its parts
/// where it changes case or between letters and digits (`ParkAssist`: parkassist, park, assist; `ABSModule`: absmodule,
/// abs, module; `EPS2`: eps2, eps, 2).
fn words_of(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for token in text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
    {
        out.push(token.to_lowercase());
        let c: Vec<char> = token.chars().collect();
        let mut start = 0;
        for i in 1..c.len() {
            let (a, b) = (c[i - 1], c[i]);
            let split = (a.is_lowercase() && b.is_uppercase())
                || (a.is_uppercase()
                    && b.is_uppercase()
                    && c.get(i + 1).is_some_and(|n| n.is_lowercase()))
                || (a.is_ascii_digit() != b.is_ascii_digit());
            if split {
                out.push(c[start..i].iter().collect::<String>().to_lowercase());
                start = i;
            }
        }
        if start > 0 {
            out.push(c[start..].iter().collect::<String>().to_lowercase());
        }
    }
    out
}

/// What kind of chassis or driver-assist module `words` (a module's kind or name) names, if any (`CHASSIS`).
pub fn chassis_kind(words: &str) -> Option<&'static str> {
    let w = words_of(words);
    CHASSIS
        .iter()
        .find(|(_, list)| w.iter().any(|x| list.contains(&x.as_str())))
        .map(|(what, _)| *what)
}

/// The chassis and driver-assist addresses `profiles` name (`Gates::chassis_at`).
fn chassis_named<'p>(
    profiles: impl IntoIterator<Item = &'p Profile>,
) -> BTreeMap<(u16, Option<u8>), (String, String, &'static str)> {
    let mut out = BTreeMap::new();
    for p in profiles {
        for a in &p.modules {
            let (Some(what), Ok(tx)) = (chassis_kind(&a.name), u16::try_from(a.tx)) else {
                continue;
            };
            if tx <= 0x7FF {
                out.entry((tx, a.ext))
                    .or_insert((p.id.clone(), a.name.clone(), what));
            }
        }
    }
    out
}

/// Why the profiles keep a write off a module (`Gates::write_caution`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Caution {
    /// A profile names the address as the airbag or occupant-detection module (or gives it such a name).
    Airbag,
    /// What the module is, is not known where it could be the airbag module: why, in module data's words.
    Unknown(String),
}

/// What a sweep may read on one module (ICA-100): a sweep reads identifiers no module-data file lists (the as-built
/// block's DE00-DEFF, and discovery's identification block and local identifiers, `discover`, ICA-125), so it passes
/// `Gates::sweep` first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Sweep {
    /// Every identifier the sweep asks.
    Whole,
    /// These only, the ones the module's own file lists: a chassis or driver-assist module.
    Listed(Vec<u16>),
}

impl Sweep {
    /// What both this and `other` allow: where the gates of two makes hold for one vehicle (the VIN's and one named by
    /// hand), the sweep is what neither keeps off.
    pub fn stricter(self, other: Sweep) -> Sweep {
        match (self, other) {
            (Sweep::Whole, x) | (x, Sweep::Whole) => x,
            (Sweep::Listed(a), Sweep::Listed(b)) => {
                Sweep::Listed(a.into_iter().filter(|id| b.contains(id)).collect())
            }
        }
    }
}

/// Airbag and occupant modules: identity only. By its kind, its name, or its address on the airbag list
/// (`actuator::is_airbag_at`): a CAN ID (11- or 29-bit, request or answer), or a K-line address.
pub fn is_airbag(m: &ModuleHead) -> bool {
    use crate::actuator::{airbag_address, airbag_name, Address};
    if m.kind.eq_ignore_ascii_case("airbag") || airbag_name(&format!("{} {}", m.name, m.kind)) {
        return true;
    }
    match m.ids {
        Ids::Can11 | Ids::Can29 => {
            airbag_address(Address::Can(m.tx)) || airbag_address(Address::Can(m.rx()))
        }
        Ids::Kline => [Some(m.tx), m.rx]
            .into_iter()
            .flatten()
            .filter_map(|a| u8::try_from(a).ok())
            .any(|a| airbag_address(Address::Kline(a))),
    }
}

/// Whether a profile names a module at an ID of the airbag list that is another module on its make
/// (`actuator::ELSEWHERE_CAN`), by a name and kind that are not an airbag module's.
fn not_airbag(a: &crate::vehicles::ModuleAddr) -> bool {
    use crate::actuator::{airbag_name, ELSEWHERE_CAN};
    a.ext.is_none()
        && ELSEWHERE_CAN.contains(&(a.tx, a.rx()))
        && !airbag_name(&format!("{} {}", a.name, a.kind))
}

impl Gates {
    /// The gates for a set of `make` (a vehicle profile's id; "" when the set names none).
    pub fn new(profiles: &[Profile], modules: &[ModuleDef], make: &str) -> Gates {
        let mut skips = uds::sweep_skips_on(profiles, Some(make));
        skips.extend(
            modules
                .iter()
                .filter(|m| m.module.ids == Ids::Can11)
                .map(|m| m.module.rx()),
        );
        let profile = profiles
            .iter()
            .find(|p| !make.is_empty() && p.id.eq_ignore_ascii_case(make));
        // by its request ID (11- or 29-bit), its answer ID, or its name
        let airbag = |a: &crate::vehicles::ModuleAddr| {
            !not_airbag(a)
                && (crate::actuator::is_airbag(a.tx, &a.name)
                    || crate::actuator::is_airbag(a.rx(), ""))
        };
        let caution = match profile {
            None => Some(if make.is_empty() {
                "the set names no make".to_string()
            } else {
                format!("no vehicle profile is named {make:?}")
            }),
            Some(p) if !p.modules.iter().any(airbag) => {
                Some(format!("the {} profile names no airbag module", p.id))
            }
            // only a 29-bit one (Honda's): an 11-bit module of unknown kind could still be the airbag module of a model
            // on 11-bit CAN
            Some(p) if !p.modules.iter().any(|a| a.tx <= 0x7FF && airbag(a)) => Some(format!(
                "the {} profile names no airbag module on 11-bit CAN",
                p.id
            )),
            Some(p) if p.airbag_elsewhere => Some(format!(
                "the {} profile names the airbag module of some models only",
                p.id
            )),
            Some(_) => None,
        };
        let airbags: Vec<&crate::vehicles::ModuleAddr> = profiles
            .iter()
            .flat_map(|p| &p.modules)
            .filter(|a| airbag(a))
            .collect();
        // the chassis names of the make's profile, or with no profile for it every profile's: which one applies is not known
        let chassis_at = match profile {
            Some(p) => chassis_named([p]),
            None => chassis_named(profiles),
        };
        Gates {
            skips,
            elsewhere: profile
                .map(|p| {
                    p.modules
                        .iter()
                        .filter(|a| not_airbag(a))
                        .map(|a| a.tx)
                        .collect()
                })
                .unwrap_or_default(),
            make_known: profile.is_some(),
            chassis_at,
            fence: crate::fence::Fence::of(profiles),
            profiles: profiles.to_vec(),
            airbag_tx: airbags
                .iter()
                .filter(|a| {
                    // another module's ID on this make, as far as its own profile knows (`SHARED_CAN`)
                    !crate::actuator::SHARED_CAN.contains(&a.tx)
                        || profile.is_none_or(|p| p.modules.iter().any(|m| m == **a))
                })
                .map(|a| (a.tx, a.ext))
                .collect(),
            airbag_rx: airbags
                .iter()
                .filter(|a| a.ext.is_none())
                .map(|a| a.rx())
                .collect(),
            caution,
            named: profile
                .map(|p| {
                    p.modules
                        .iter()
                        .filter(|a| a.ext.is_none())
                        .map(|a| a.tx)
                        .collect()
                })
                .unwrap_or_default(),
            listed_behind: profile
                .iter()
                .flat_map(|p| &p.listed)
                .filter_map(|l| Some(((l.tx, l.ext?), l.says())))
                .collect(),
            named_behind: profile
                .map(|p| {
                    p.modules
                        .iter()
                        .filter_map(|a| a.ext.map(|e| (a.tx, e)))
                        .collect()
                })
                .unwrap_or_default(),
            importing: false,
            picks: BTreeMap::new(),
        }
    }

    /// The gates for a set of `set_make` used on a vehicle of make `vehicle` (a profile's id; None when not known).
    /// The airbag caution follows the vehicle, not only the set: where the two makes differ, the stricter of their gates
    /// holds (a module of unknown kind gets no request where either make's profile names no airbag module, and counts as
    /// known only where both profiles name it); with the vehicle's make not known, a module of unknown kind gets none.
    /// The chassis and driver-assist addresses (`chassis`) are both makes' too, and every profile's with the vehicle's make
    /// not known.
    pub fn for_vehicle(
        profiles: &[Profile],
        modules: &[ModuleDef],
        set_make: &str,
        vehicle: Option<&str>,
    ) -> Gates {
        let mut g = Gates::new(profiles, modules, set_make);
        match vehicle {
            Some(v) if v.eq_ignore_ascii_case(set_make) => {}
            Some(v) => {
                let other = Gates::new(profiles, modules, v);
                if g.caution.is_none() {
                    g.caution = other.caution.map(|why| {
                        format!("the set is for {set_make:?} but this vehicle is {v:?}, and {why}")
                    });
                }
                g.airbag_tx.extend(other.airbag_tx);
                g.skips.extend(other.skips);
                g.make_known &= other.make_known;
                g.elsewhere = g
                    .elsewhere
                    .intersection(&other.elsewhere)
                    .copied()
                    .collect();
                g.named = g.named.intersection(&other.named).copied().collect();
                g.named_behind = g
                    .named_behind
                    .intersection(&other.named_behind)
                    .copied()
                    .collect();
                // the list is of the vehicle's make, whatever make the set is for
                g.listed_behind = other.listed_behind;
                for (k, v) in other.chassis_at {
                    g.chassis_at.entry(k).or_insert(v);
                }
            }
            None => {
                if g.caution.is_none() {
                    g.caution = Some(format!(
                        "this vehicle's make is not known (the set is for {set_make:?}; --make NAME)"
                    ));
                }
                g.airbag_tx = Gates::new(profiles, &[], "").airbag_tx;
                g.make_known = false;
                g.elsewhere.clear();
                g.named.clear();
                g.named_behind.clear();
                g.listed_behind.clear();
                for (k, v) in chassis_named(profiles) {
                    g.chassis_at.entry(k).or_insert(v);
                }
            }
        }
        g
    }

    /// Why `h` counts as a chassis or driver-assist module (ICA-100), if it does: its kind or its name in its own file
    /// (`chassis_kind`), or the name the vehicle's profile gives its address.
    pub fn chassis(&self, h: &ModuleHead) -> Option<String> {
        if let Some(what) = chassis_kind(&h.kind) {
            return Some(format!("a {what} module (its kind is {:?})", h.kind));
        }
        if let Some(what) = chassis_kind(&h.name) {
            return Some(format!("a {what} module (its file names it {:?})", h.name));
        }
        if h.ids != Ids::Can11 {
            return None;
        }
        let tx = u16::try_from(h.tx).ok()?;
        self.chassis_at
            .get(&(tx, h.ext))
            .map(|(p, name, what)| format!("a {what} module (the {p} profile names it {name:?})"))
    }

    /// What a sweep of `service` identifiers in `range` may read on `m` (ICA-100; the module as its module-data file
    /// gives it, or a bare head when it has none), or why it may read nothing:
    /// - the module-data gates first (`module_refused`): never an airbag or occupant module, nor one of unknown kind where
    ///   the make names no airbag module, nor an ID that is not one module's;
    /// - then a chassis or driver-assist module (`chassis`: ABS and stability control, brakes, steering, radar, cameras,
    ///   cruise, lane and parking assistance) gets identity only, unless its own file lists identifiers in the range, which
    ///   are then the only ones read;
    /// - any other module, the whole sweep.
    pub fn sweep(
        &self,
        m: &ModuleDef,
        service: u8,
        range: std::ops::RangeInclusive<u16>,
    ) -> Result<Sweep, String> {
        // an OBD-II computer nothing names takes the reads its file lists, not a sweep
        if let Some(why) = self
            .module_refused(m)
            .or_else(|| self.unknown_kind(&m.module))
        {
            return Err(why);
        }
        let Some(what) = self.chassis(&m.module) else {
            return Ok(Sweep::Whole);
        };
        let mut listed: Vec<u16> = m
            .requests
            .iter()
            .filter(|r| r.service == service && range.contains(&r.ident))
            .map(|r| r.ident)
            .collect();
        listed.sort_unstable();
        listed.dedup();
        if listed.is_empty() {
            // a local identifier (21) is one byte, a data identifier (22) two
            let digits = if service == 0x21 { 2 } else { 4 };
            return Err(format!(
                "{what}: chassis and driver-assist modules get identity only unless their own module-data file lists the \
                 identifiers to read, and none of {service:02X} {:0digits$X}-{:0digits$X} is listed for this one",
                range.start(),
                range.end()
            ));
        }
        Ok(Sweep::Listed(listed))
    }

    /// Whether `h` is an airbag or occupant module: by its own file (`is_airbag`), or at an address a vehicle profile
    /// names as one.
    pub fn is_airbag(&self, h: &ModuleHead) -> bool {
        use crate::actuator::{airbag_name, ELSEWHERE_CAN};
        // on this make another module's ID (Toyota's hybrid computer at 7D2), unless its own file says airbag
        let elsewhere = h.ids == Ids::Can11
            && h.ext.is_none()
            && self.elsewhere.contains(&h.tx)
            && ELSEWHERE_CAN.contains(&(h.tx, h.rx()))
            && !airbag_name(&format!("{} {}", h.name, h.kind));
        if elsewhere {
            return false; // (Hyundai's profile names it an airbag module, as the list does)
        }
        if is_airbag(h) {
            return true;
        }
        if h.ids == Ids::Kline {
            return false; // no profile names a K-line address
        }
        self.airbag_tx.contains(&(h.tx, h.ext))
            || (h.ext.is_none() && self.airbag_rx.contains(&h.rx()))
    }

    /// Why `h` could be the airbag module, if it could: what it is, is not known (no `kind` in its file, and the make's
    /// profile does not name its request ID), and either
    /// - it is on 11-bit CAN and the make's profile names no airbag module, or not every model's (or the make is not known:
    ///   `caution`), so any module could be it. The reads a file lists still go to 7E0-7E7 (`obd_computer`); or
    /// - it is on 29-bit CAN or K-line, whatever the make: the airbag list knows few such addresses (`actuator::SRS_CAN`,
    ///   none on K-line), so the fence cannot tell such a module apart (ICA-108).
    ///
    /// Module data and the sweeps give such a module identity only, and clearing its codes is refused
    /// (`clear::refused_on`).
    ///
    /// A module behind a gateway that nothing names could be a key module instead, on any make: `unnamed_behind_gateway`.
    pub fn unknown_kind(&self, h: &ModuleHead) -> Option<String> {
        if !h.kind.trim().is_empty() {
            return None;
        }
        let named = match h.ids {
            Ids::Can11 => {
                (h.tx <= 0x7FF && self.named.contains(&h.tx))
                    || h.ext
                        .is_some_and(|e| self.named_behind.contains(&(h.tx, e)))
            }
            Ids::Can29 => h.tx > 0x7FF && h.ext.is_none() && self.named.contains(&h.tx),
            Ids::Kline => false,
        };
        if named {
            return self.unnamed_behind_gateway(h);
        }
        let hint = "give it a kind in its file, e.g. kind = \"body\", once you know what it is";
        match h.ids {
            Ids::Can11 => self
                .caution
                .as_ref()
                .map(|why| {
                    format!(
                        "refused: what {:03X} is, is not known, and {why}, so it could be the airbag module ({hint})",
                        h.tx
                    )
                })
                .or_else(|| self.unnamed_behind_gateway(h)),
            Ids::Can29 | Ids::Kline => Some(format!(
                "refused: what {} is, is not known, and the airbag list cannot tell a {} module apart yet, so it could \
                 be the airbag module: identity only ({hint})",
                h.label(),
                if h.ids == Ids::Kline {
                    "K-line"
                } else {
                    "29-bit"
                }
            )),
        }
    }

    /// Why a module behind a gateway gets its identity read and nothing else while nothing says what it is (ICA-269): its
    /// file gives it no kind and only its address for a name (`only_an_address`), and the make's profile names nothing at
    /// its address byte. Toyota keeps its smart key behind the same gateway as the doors and the tire pressures (750), and
    /// the fence knows a key module only by its kind, its name or an address a file gives it, so such a module could be one.
    /// A module on a request ID of its own is read as before.
    fn unnamed_behind_gateway(&self, h: &ModuleHead) -> Option<String> {
        let ext = h.ext?;
        if self.importing
            || !h.kind.trim().is_empty()
            || !only_an_address(&h.name)
            || self.named_behind.contains(&(h.tx, ext))
        {
            return None;
        }
        let listed = self
            .listed_behind
            .get(&(h.tx, ext))
            .map(|l| format!("; {l}, which this vehicle has not confirmed"))
            .unwrap_or_default();
        Some(format!(
            "refused: what {} is, is not known, and a module behind a gateway could be a key module (the smart key, the \
             immobilizer): identity only (give it a kind in its file, e.g. kind = \"body\", once you know what it is{listed})",
            h.label()
        ))
    }

    /// The gates for a vehicle of `make` (a profile's id; None: not known) with no module-data set: what clearing codes
    /// asks (`clear::refused_on`). With the make not known, a module of unknown kind could be the airbag module.
    pub fn for_make(profiles: &[Profile], make: Option<&str>) -> Gates {
        let mut g = Gates::new(profiles, &[], make.unwrap_or(""));
        if make.is_none() {
            g.caution = Some("this vehicle's make is not known".into());
        }
        g
    }

    /// What the profiles say about a write (clearing codes, an actuator test, a setting, a service routine) aimed at the
    /// module at `tx`/`rx` on a vehicle of `make` (a profile's id; None: not known), as module data asks it (ICA-200): the
    /// airbag module, when a profile names that address (or the make's profile gives it an airbag name) whatever the
    /// write calls it; else, where the make's profile names no airbag module on 11-bit CAN (or the make is not known), a
    /// module the make's profile does not name, which could be it (`unknown_kind`). A module the make's profile names
    /// (with its name, or a `kind`) is of known kind. None: the profiles let it through.
    pub fn write_caution(
        profiles: &[Profile],
        make: Option<&str>,
        tx: u32,
        rx: u32,
    ) -> Option<Caution> {
        Gates::write_caution_at(profiles, make, (tx, None), rx)
    }

    /// `write_caution` for a module that may be behind a gateway, at its (request ID, address byte) (ICA-275): there the
    /// make's profile has to name the module at that very byte, since one nothing names could be a key module.
    pub fn write_caution_at(
        profiles: &[Profile],
        make: Option<&str>,
        (tx, ext): (u32, Option<u8>),
        rx: u32,
    ) -> Option<Caution> {
        let profile = make.and_then(|m| profiles.iter().find(|p| p.id.eq_ignore_ascii_case(m)));
        let named = profile.and_then(|p| p.modules.iter().find(|a| a.tx == tx && a.ext == ext));
        let head = ModuleHead {
            name: named.map(|a| a.name.clone()).unwrap_or_default(),
            tx,
            rx: Some(rx),
            ext,
            tester: None,
            ids: if tx > 0x7FF { Ids::Can29 } else { Ids::Can11 },
            bus: None,
            dialect: None,
            kind: named.map(|a| a.kind.clone()).unwrap_or_default(),
            identity: Vec::new(),
            protocol: None,
            header_byte: None,
        };
        let gates = Gates::for_make(profiles, make);
        // (a write keeps off every ID of the airbag list, on every make)
        if is_airbag(&head) || gates.is_airbag(&head) {
            return Some(Caution::Airbag);
        }
        gates.unknown_kind(&head).map(Caution::Unknown)
    }

    /// Adds the key modules of `fence` to the ones the profiles name: another set's files' (`load_all`), or the whole
    /// fence as it stands (`fence::current`, for the as-built sweep).
    pub fn fence_also(&mut self, fence: &crate::fence::Fence) {
        self.fence.extend(fence);
    }

    /// The kind of key module `h` is, if it is one (`fence`): by its own file's kind or name, or at an address a vehicle
    /// profile, or another set's file, gives one of those kinds. Any kind of ID: 29-bit addresses are matched whole.
    pub fn key_module(&self, h: &ModuleHead) -> Option<crate::fence::Kind> {
        crate::fence::Kind::of(&h.kind, &h.name)
            .or_else(|| self.fence.at(h.tx, h.ext, h.rx()).map(|f| f.kind))
    }

    /// Why a module gets its identity read and nothing else, if it does: an airbag or occupant module, or a key module.
    pub fn identity_only(&self, h: &ModuleHead) -> Option<String> {
        if self.is_airbag(h) {
            return Some("airbag module: identity only".into());
        }
        self.key_module(h)
            .map(|k| format!("{} module: identity only", k.word()))
    }

    /// Why a file that is one of several for its module (variants, ICA-184) gets no data request, if it gets none: no
    /// file has been picked for the module yet, or another one was.
    pub fn variant_refused(&self, m: &ModuleDef) -> Option<String> {
        match self.picks.get(&place(m)) {
            Some(f) if *f == m.file => None,
            Some(f) => Some(format!(
                "one of several files for this module (variants): {f} was picked for this vehicle"
            )),
            None => Some(UNPICKED.into()),
        }
    }

    /// Why no data request may go to this module, if none may.
    pub fn module_refused(&self, m: &ModuleDef) -> Option<String> {
        let h = &m.module;
        if let Some(why) = self.identity_only(h) {
            return Some(why);
        }
        if h.ids == Ids::Kline {
            // not reachable yet, which `reachable` says; one the fence cannot classify gets identity only (ICA-108)
            return self.unknown_kind(h);
        }
        if h.ids == Ids::Can29 {
            // one the fence cannot classify gets identity only (ICA-108)
            return self.unknown_kind(h).or_else(|| {
                (!one_wide_module(h) || self.skips.contains(&h.tx)).then(|| {
                    format!(
                        "refused: {} is not a 29-bit address Icarus knows to be one module's",
                        h.label()
                    )
                })
            });
        }
        let (Ok(tx), Ok(rx)) = (u16::try_from(h.tx), u16::try_from(h.rx())) else {
            return Some("not an 11-bit CAN ID".into());
        };
        if let Some(why) = self
            .unknown_kind(h)
            .filter(|_| !(self.make_known && obd_computer(h)))
        {
            return Some(why);
        }
        if tx == rx {
            return Some(format!(
                "refused: {tx:03X} would answer on its own request ID"
            ));
        }
        // Peugeot's and Citroen's engine and gearbox are asked below 700 (6A8, 6A9): where the vehicle's own profile names
        // the module there, and nowhere else (ICA-294)
        let below = h.ext.is_none()
            && (0x600..0x700).contains(&tx)
            && self.named.contains(&h.tx)
            && !self.skips.contains(&h.tx);
        if let Some(why) =
            data_request_id_refused(tx.into(), h.ext, &self.profiles).filter(|_| !below)
        {
            return Some(why);
        }
        if self.skips.contains(&tx.into()) {
            return Some(format!(
                "refused: {tx:03X} is the answer ID of another module in this set"
            ));
        }
        None
    }

    /// Why this request may not be sent, if it may not.
    pub fn request_refused(&self, m: &ModuleDef, r: &RequestDef) -> Option<String> {
        if let Some(why) = self.module_refused(m) {
            return Some(why);
        }
        if !matches!(r.service, 0x21 | 0x22) {
            return Some(if r.service == 0x1A {
                "service 1A is read for a module's identity only (a later build)".into()
            } else {
                format!("service {:02X} is not a data read", r.service)
            });
        }
        if r.service == 0x21 && r.ident > 0xFF {
            return Some("21 takes a one-byte identifier".into());
        }
        if let Some((_, what)) = capture::IDENTIFYING
            .iter()
            .find(|(did, _)| r.service == 0x22 && *did == r.ident)
        {
            return Some(format!(
                "22 {:04X} is {what}: identity, never read as module data (what a set reads may go on to \
                 `icarus mcp`, and so to a model in the cloud)",
                r.ident
            ));
        }
        uds::check_read_only(&r.bytes())
            .err()
            .map(|e| e.to_string())
    }
}

/// Whether a 29-bit module's request and answer IDs are a pair that reaches one module and no more (ICA-304): ISO
/// 15765-4's 18DAxxF1 answered from 18DAF1xx, GM's 14DAxxF1 from 142AF1xx, VW's 17FC00xx from 17FE00xx, Volvo's 1DD0xxxx
/// as `vehicles::wide_rx` has it. A bus's own broadcasts are 29-bit IDs too (J1939's), so any other shape gets no request.
fn one_wide_module(h: &ModuleHead) -> bool {
    let (tx, rx) = (h.tx, h.rx());
    let module = tx >> 8 & 0xFF;
    // F1 is the tester's own address, FE and FF are nobody's and everybody's
    let one = tx & 0xFF == 0xF1 && !matches!(module, 0xF1 | 0xFE | 0xFF);
    h.ext.is_none()
        && match tx >> 16 {
            0x18DA => one && rx == 0x18DA_F100 | module,
            0x14DA => one && rx == 0x142A_F100 | module,
            0x17FC => module == 0 && rx == 0x17FE_0000 | (tx & 0xFF),
            0x1DD0 => rx == crate::vehicles::wide_rx(tx),
            _ => false,
        }
}

/// Runs `f` with the requests to `h` on its bus: a 29-bit module of a vehicle whose OBD-II is on 11-bit CAN through the
/// adapter's switch to 29-bit CAN and back (ICA-64), whatever `f` returned; any other as `uds::at` has it.
fn on_bus<T>(
    link: &mut dyn Link,
    h: &ModuleHead,
    f: impl FnOnce(&mut dyn Link) -> Result<T, ObdError>,
) -> Result<T, ObdError> {
    if h.ids != Ids::Can29 || link.reach().can29 {
        return uds::at(link, h.ext, f);
    }
    let r = link
        .set_bus(crate::link::Bus::Can29)
        .and_then(|()| uds::at(link, h.ext, f));
    let back = link.set_bus(crate::link::Bus::Main);
    let v = r?;
    back?;
    Ok(v)
}

/// Why a module-data read may not go to `tx` (with the module's extended address), if it may not: as any request ID
/// (`vehicles::request_id_refused`: 700-7F7, not 7DF, not an answer ID the profiles know), and besides those BMW's modules
/// on the tester ID 6F1 with their own address first (not DF or EF, which every module hears) and GM's body modules on
/// 240-24F (answered 400 higher), which bus logs bring in (ICA-60). Reads only: this gate lets nothing but 21 and 22 through,
/// and the tests, settings, services and clearing keep 700-7F7 (`actuator::not_one_module`).
pub fn data_request_id_refused(tx: u32, ext: Option<u8>, profiles: &[Profile]) -> Option<String> {
    let bmw = tx == capture::BMW_TESTER && ext.is_some();
    match ext {
        Some(e) if bmw && capture::bmw_every_module(e) => {
            return Some(format!(
                "refused: 6F1.{e:02X} is the address every BMW module hears, not one module"
            ))
        }
        _ if bmw || (0x240..=0x24F).contains(&tx) => {}
        _ => return crate::vehicles::request_id_refused(tx, profiles),
    }
    if uds::sweep_skips(profiles).contains(&tx) {
        return Some(format!(
            "refused: {tx:03X} is a module's answer ID; a request sent there would look like that module's own answer"
        ));
    }
    None
}

/// Whether a module's name says only where the module is, not what it is, as an import names one it knows nothing about:
/// "module (750.B5)", "module", "750.2A" or no name. "ACC" and "EBD", all hexadecimal digits too, are names.
pub(crate) fn only_an_address(name: &str) -> bool {
    let name = name.trim().to_lowercase();
    let at = name
        .strip_prefix("module")
        .unwrap_or(&name)
        .trim_matches(|c: char| c == '(' || c == ')' || c.is_whitespace());
    at.is_empty()
        || (at.chars().any(|c| c.is_ascii_digit())
            && at.chars().all(|c| c.is_ascii_hexdigit() || c == '.'))
}

/// Whether `h` is at one of the request IDs ISO 15765-4 gives to the emissions-related (OBD-II) computers on every make,
/// 7E0-7E7, which the airbag module is not: the reads its file lists go to it with no profile naming it, once the vehicle's make is known (ICA-294). Writes
/// and sweeps ask `Gates::unknown_kind` as for any module.
fn obd_computer(h: &ModuleHead) -> bool {
    h.ids == Ids::Can11 && h.ext.is_none() && (0x7E0..=0x7E7).contains(&h.tx)
}

/// Why Icarus cannot reach this module yet, if it cannot.
pub fn reachable(m: &ModuleDef) -> Result<(), &'static str> {
    let h = &m.module;
    match h.ids {
        Ids::Kline => return Err("not reachable yet: K-line"),
        // whether this link and vehicle carry 29-bit IDs is asked when a request goes out (`fetch_request_in`)
        Ids::Can11 | Ids::Can29 => {}
    }
    // behind a gateway: reached when the answers begin with the byte Icarus expects there: the module's own (Toyota's 750),
    // or on BMW's 6F1 the tester's (F1)
    if h.ext.is_some()
        && h.tester
            .is_some_and(|t| Some(t) != capture::answer_ext(h.tx, h.ext))
    {
        return Err(
            "not reachable yet: a gateway whose answers carry another address byte than the request's",
        );
    }
    if h.bus
        .as_deref()
        .is_some_and(|b| !b.eq_ignore_ascii_case("hs-can"))
    {
        return Err("not reachable yet: on a second CAN bus the adapter has to switch to");
    }
    Ok(())
}

/// Why a variant file gets no data request while none of its module's files is picked (`Gates::variant_refused`).
pub const UNPICKED: &str =
    "one of several files for this module (variants): none is read until its identity, or my choice, picks one";

/// A module as its variant files share it: its kind of ID, request ID, address byte and answer ID.
type VariantKey = (&'static str, u32, Option<u8>, u32);

fn variant_key(m: &ModuleDef) -> VariantKey {
    let h = &m.module;
    (h.ids.word(), h.tx, h.ext, h.rx())
}

/// The modules that have more than one file in `modules`: its variants (ICA-184).
fn variant_files(modules: &[ModuleDef]) -> BTreeSet<VariantKey> {
    let mut seen = BTreeSet::new();
    modules
        .iter()
        .map(variant_key)
        .filter(|k| !seen.insert(*k))
        .collect()
}

/// Takes every refused request out of `modules` (the module stays, for its identity), returning (what, why) for each.
/// One request ID is one module: a second module on the same request ID without an address byte (another answer ID)
/// gets no data requests, since a request on that ID reaches both, and the pacer and a vehicle's state know a module by
/// its request ID and address byte (`Place`). The modules behind one gateway share its request ID and each has its own
/// address byte, so they are not refused here. Several files on one module (the same request ID, address byte and answer
/// ID) are its variants (ICA-184): only the one picked for the vehicle (`Loaded::pick_variants`) keeps its requests.
pub fn gate(modules: &mut [ModuleDef], gates: &Gates) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let wholes = whole_refusals(modules, gates);
    let variants = variant_files(modules);
    for (m, whole) in modules.iter_mut().zip(wholes) {
        let label = m.module.label();
        let reqs = std::mem::take(&mut m.requests);
        // one of several files for this module (ICA-184): read only when it is the one picked
        // (an import keeps them all: which one is read is decided for a vehicle, when the set is loaded)
        let whole = whole.or_else(|| {
            (!gates.importing && variants.contains(&variant_key(m)))
                .then(|| gates.variant_refused(m))
                .flatten()
        });
        for r in reqs {
            match whole.clone().or_else(|| gates.request_refused(m, &r)) {
                Some(why) => out.push((format!("{label} {}", r.label()), why)),
                None => m.requests.push(r),
            }
        }
    }
    out
}

/// Why each module of `modules` (in order) gets no data request for what the files say of each other: a request ID one
/// file calls the airbag module's is the airbag module's in every file, the same for a key module, and a second module
/// on one request ID without an address byte (another answer ID) is refused. Only a file with data requests counts
/// as the first on its request ID; a file with none is given none.
fn whole_refusals(modules: &[ModuleDef], gates: &Gates) -> Vec<Option<String>> {
    let airbag: BTreeSet<(&str, u32)> = modules
        .iter()
        .filter(|m| m.module.ext.is_none() && gates.is_airbag(&m.module))
        .map(|m| (m.module.ids.word(), m.module.tx))
        .collect();
    let keys: HashMap<(&str, u32), crate::fence::Kind> = modules
        .iter()
        .filter(|m| m.module.ext.is_none())
        .filter_map(|m| {
            gates
                .key_module(&m.module)
                .map(|k| ((m.module.ids.word(), m.module.tx), k))
        })
        .collect();
    let mut first: HashMap<(&str, u32), u32> = HashMap::new();
    modules
        .iter()
        .map(|m| {
            let id = (m.module.ids.word(), m.module.tx);
            let ext = m.module.ext;
            if m.requests.is_empty() {
                None
            } else if ext.is_none() && airbag.contains(&id) {
                Some("airbag module: identity only".to_string())
            } else if let Some(k) = keys.get(&id).filter(|_| ext.is_none()) {
                Some(format!("{} module: identity only", k.word()))
            } else if let Some(rx) = first
                .get(&id)
                .filter(|rx| ext.is_none() && **rx != m.module.rx())
            {
                Some(format!(
                    "refused: a second module on request ID {:03X} (answering from {:X}; the first answers from {rx:X}): \
                     one module per request ID",
                    m.module.tx,
                    m.module.rx()
                ))
            } else {
                // (a 29-bit pair of IDs that is no module's is refused for that, and does not keep the right one out)
                if ext.is_none() && (m.module.ids != Ids::Can29 || one_wide_module(&m.module)) {
                    first.entry(id).or_insert(m.module.rx());
                }
                None
            }
        })
        .collect()
}

/// The gates applied to an import before it is written: refused requests move to `left_out`.
pub fn gate_imported(imp: &mut Imported, profiles: &[Profile]) {
    let make = imp.set.as_ref().map(|s| s.make.clone()).unwrap_or_default();
    let mut gates = Gates::new(profiles, &imp.modules, &make);
    gates.importing = true;
    let refused = gate(&mut imp.modules, &gates);
    imp.left_out.extend(refused);
}

/// A set as read from its files: its information, its modules, and (file, why) for each file that could not be read.
pub type SetFiles = (SetInfo, Vec<ModuleDef>, Vec<(String, String)>);

/// A set from its files: (file name, text). `set.toml` must be there; a module file that cannot be read is listed in the
/// third part and left out.
pub fn read_files(files: &[(String, String)], place: &str) -> Result<SetFiles, String> {
    let set_text = files
        .iter()
        .find(|f| f.0 == "set.toml")
        .ok_or_else(|| format!("{place}: no set.toml"))?;
    let set = md::parse_set(&set_text.1).map_err(|e| format!("{place}: {e}"))?;
    let (mut modules, mut problems) = (Vec::new(), Vec::new());
    let mut own = OwnNames::default();
    for (name, text) in files
        .iter()
        .filter(|f| f.0 != "set.toml" && f.0.ends_with(".toml"))
    {
        if name == OWN_NAMES {
            match toml::from_str(text) {
                Ok(o) => own = o,
                Err(e) => problems.push((format!("{place}/{name}"), e.to_string())),
            }
            continue;
        }
        match md::parse_module(text, name) {
            Ok(m) => modules.push(ModuleDef {
                file: name.clone(),
                ..m
            }),
            Err(e) => problems.push((format!("{place}/{name}"), e)),
        }
    }
    own.put_on(&mut modules);
    Ok((set, modules, problems))
}

/// The file in a set's folder that holds the names I gave its values (ICA-270). An imported set's module files are its
/// source's, and importing it again writes them anew: a name kept beside them stays (`write_set`).
pub const OWN_NAMES: &str = "own-names.toml";

/// One value named: the module as its file's label has it ("7E0", "750.2A"), the value's id, its name.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct OwnName {
    module: String,
    value: String,
    name: String,
    /// The day it was named (YYYY-MM-DD).
    on: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct OwnNames {
    #[serde(default, rename = "value")]
    values: Vec<OwnName>,
}

impl OwnNames {
    /// Puts each name on its value, the source's own name kept in the value's note. A name whose value the set no longer
    /// has does nothing.
    fn put_on(&self, modules: &mut [ModuleDef]) {
        for o in &self.values {
            for m in modules
                .iter_mut()
                .filter(|m| m.module.label().eq_ignore_ascii_case(&o.module))
            {
                for v in m.requests.iter_mut().flat_map(|r| &mut r.values) {
                    if v.id.eq_ignore_ascii_case(&o.value) && v.name != o.name {
                        let said = format!("named by hand on {} (was \"{}\")", o.on, v.name);
                        v.note = if v.note.is_empty() {
                            said
                        } else {
                            format!("{}; {said}", v.note)
                        };
                        v.name = o.name.clone();
                    }
                }
            }
        }
    }
}

/// Names the value `id` of `module` (its label) in the set in `dir`, in `OWN_NAMES`: the last name given stands. Returns
/// the file.
pub fn name_own(
    dir: &Path,
    module: &str,
    id: &str,
    name: &str,
    today: &str,
) -> Result<PathBuf, String> {
    crate::guest::writes("a module-data set")?;
    let mut own = OwnNames::read(dir)?;
    own.values
        .retain(|o| !(o.module.eq_ignore_ascii_case(module) && o.value.eq_ignore_ascii_case(id)));
    own.values.push(OwnName {
        module: module.into(),
        value: id.into(),
        name: name.into(),
        on: today.into(),
    });
    own.write(dir)
}

/// Takes the name kept in `OWN_NAMES` for the value `id` of `module` away, if there is one: the value's own file has its
/// name now, and one left beside it would be put over it at every reading.
pub fn forget_own(dir: &Path, module: &str, id: &str) -> Result<(), String> {
    let mut own = OwnNames::read(dir)?;
    let had = own.values.len();
    own.values
        .retain(|o| !(o.module.eq_ignore_ascii_case(module) && o.value.eq_ignore_ascii_case(id)));
    if own.values.len() == had {
        return Ok(());
    }
    crate::guest::writes("a module-data set")?;
    own.write(dir).map(|_| ())
}

impl OwnNames {
    /// The names kept in the set's folder `dir`: none without the file.
    fn read(dir: &Path) -> Result<OwnNames, String> {
        let path = dir.join(OWN_NAMES);
        match std::fs::read_to_string(&path) {
            Ok(t) => toml::from_str(&t).map_err(|x| format!("{}: {x}", path.display())),
            Err(x) if x.kind() == std::io::ErrorKind::NotFound => Ok(OwnNames::default()),
            Err(x) => Err(format!("{}: {x}", path.display())),
        }
    }

    fn write(&self, dir: &Path) -> Result<PathBuf, String> {
        let path = dir.join(OWN_NAMES);
        let e = |x: &dyn std::fmt::Display| format!("{}: {x}", path.display());
        let text = format!(
        "# Icarus: the names I gave this set's values (icarus data name). Importing the set again keeps them.\n\n{}",
        toml::to_string(self).map_err(|x| e(&x))?
        );
        let tmp = dir.join(format!("{OWN_NAMES}.new"));
        std::fs::write(&tmp, text).map_err(|x| e(&x))?;
        std::fs::rename(&tmp, &path).map_err(|x| e(&x))?;
        Ok(path)
    }
}

/// A set's folder read from disk.
pub fn read_dir(dir: &Path) -> Result<SetFiles, String> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .collect();
    paths.sort();
    let mut files = Vec::new();
    for p in paths {
        let name = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string();
        let text = std::fs::read_to_string(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        files.push((name, text));
    }
    read_files(&files, &dir.display().to_string())
}

/// A set from its files (`read_files`), gates applied, as `load_set` loads one: for files that are not in a folder (tests).
pub fn load_files(
    files: &[(String, String)],
    place: &str,
    profiles: &[Profile],
) -> Result<Loaded, String> {
    Ok(loaded(read_files(files, place)?, place.into(), profiles))
}

fn loaded(
    (set, mut modules, mut refused): SetFiles,
    source: String,
    profiles: &[Profile],
) -> Loaded {
    let gates = Gates::new(profiles, &modules, &set.make);
    let several = variant_files(&modules);
    let variants = modules
        .iter()
        .filter(|m| several.contains(&variant_key(m)))
        .cloned()
        .collect();
    refused.extend(gate(&mut modules, &gates));
    Loaded {
        set,
        modules,
        refused,
        source,
        gates,
        variants,
    }
}

/// What a module's identity read gave, by identifier (22 F187...), each value as shown: what its files' identity
/// fingerprints are matched against (ICA-184).
pub type IdentityValues = BTreeMap<u16, String>;

/// A module's identification values, for picking among its files (ICA-184): the identity read every scan makes
/// (`uds::identity_without_vin`: 22 F187 to F197 without the VIN's F190, which no fingerprint names), at its address
/// byte behind a gateway. None when it gave none of them.
pub fn variant_identity(
    link: &mut dyn Link,
    m: &ModuleDef,
) -> Result<Option<IdentityValues>, ObdError> {
    let h = &m.module;
    let answers = on_bus(link, h, |l| uds::identity_without_vin(l, h.tx, h.rx()))?;
    let values: IdentityValues = answers
        .into_iter()
        .filter_map(|(did, a)| match a {
            DataAnswer::Data(b) => Some((did, uds::shown(&b))),
            _ => None,
        })
        .collect();
    Ok((!values.is_empty()).then_some(values))
}

/// What picking among modules' files came to (`Loaded::pick_with`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picked {
    /// Each module whose file was picked, and how.
    pub notes: Vec<String>,
    /// Each module none of whose files could be picked: I pick one.
    pub asks: Vec<VariantAsk>,
    /// Each module whose file I chose now against the one file its identity matches: kept as such
    /// (`State::choose_variant`'s `over`), so it holds over the identity from then on.
    pub overridden: Vec<Place>,
}

/// A module with several files in its set (variants) none of which its identity or an earlier choice picked: none of
/// them is read until I choose one (the window's Modules page, `icarus obd data --variant`), and the choice is kept in
/// the vehicle's state (`State::choose_variant`).
#[derive(Clone, Debug, PartialEq)]
pub struct VariantAsk {
    pub place: Place,
    /// "700", "750.2A".
    pub label: String,
    pub name: String,
    /// Each file, with its identity fingerprints in words ("part 89663-X; soft SW-1"; empty when it has none).
    pub files: Vec<(String, String)>,
    /// Why none was picked.
    pub why: String,
}

impl VariantAsk {
    /// "700 engine (UDS): several files for this module (700.toml: part ...; 700_708.toml) and its identity matches none
    /// of them: none is read until one is chosen".
    pub fn words(&self) -> String {
        let files: Vec<String> = self
            .files
            .iter()
            .map(|(f, p)| {
                if p.is_empty() {
                    f.clone()
                } else {
                    format!("{f}: {p}")
                }
            })
            .collect();
        format!(
            "{} {}: several files for this module ({}) and {}: none is read until one is chosen",
            self.label,
            self.name,
            files.join("; "),
            self.why
        )
    }
}

/// The names of every set: the user's and the built-in ones (a user set replaces a built-in one of its name).
pub fn set_names(user: Option<&Path>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    if let Some(dir) = user {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().join("set.toml").is_file())
            .filter_map(|e| e.file_name().to_str().map(str::to_string))
            .collect();
        names.sort();
        out.extend(names.into_iter().map(|n| {
            let p = dir.join(&n).display().to_string();
            (n, p)
        }));
    }
    for (n, _) in builtin() {
        if !out.iter().any(|(m, _)| m == n) {
            out.push((n.to_string(), "built in".into()));
        }
    }
    out
}

/// One set by name, gates applied: the user's folder first, then the built-in sets.
pub fn load_set(name: &str, user: Option<&Path>, profiles: &[Profile]) -> Result<Loaded, String> {
    md::check_set_name(name)?;
    if let Some(dir) = user
        .map(|u| u.join(name))
        .filter(|d| d.join("set.toml").is_file())
    {
        let read = read_dir(&dir)?;
        if read.0.name != name {
            return Err(format!(
                "{}: set.toml names the set {:?}, but its folder is {name:?}",
                dir.display(),
                read.0.name
            ));
        }
        return Ok(loaded(read, dir.display().to_string(), profiles));
    }
    let (_, files) = builtin()
        .into_iter()
        .find(|(n, _)| *n == name)
        .ok_or_else(|| format!("no module-data set named {name:?} (icarus data lists them)"))?;
    let files: Vec<(String, String)> = files
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
    let read = read_files(&files, "built in")?;
    Ok(loaded(read, "built in".into(), profiles))
}

/// Every set (problems reading one are listed, not fatal). A module one set's file gives a key kind or name is a key
/// module in every set: another set's file on its address gets no data request either.
pub fn load_all(user: Option<&Path>, profiles: &[Profile]) -> (Vec<Loaded>, Vec<String>) {
    let (mut sets, mut problems) = (Vec::new(), Vec::new());
    for (n, _) in set_names(user) {
        match load_set(&n, user, profiles) {
            Ok(s) => sets.push(s),
            Err(e) => problems.push(e),
        }
    }
    share_key_fence(&mut sets);
    (sets, problems)
}

/// The key modules any of `sets` names are key modules in all of them.
pub fn share_key_fence(sets: &mut [Loaded]) {
    let mut keys = crate::fence::Fence::default();
    for s in sets.iter() {
        keys.add_modules(s.modules.iter().map(|m| &m.module));
    }
    if !keys.is_empty() {
        for s in sets.iter_mut() {
            s.gates.fence_also(&keys);
            let refused = gate(&mut s.modules, &s.gates);
            s.refused.extend(refused);
        }
    }
}

/// An importer's result as a set in memory, with the same gates as one written and read back: nothing is kept.
pub fn from_import(
    mut imp: Imported,
    source: String,
    profiles: &[Profile],
) -> Result<Loaded, String> {
    gate_imported(&mut imp, profiles);
    let set = imp
        .set
        .as_ref()
        .ok_or("the import has no set information")?;
    md::check_set(set)?;
    let files: Vec<(String, String)> = md::set_files(set, &imp.modules).into_iter().collect();
    Ok(loaded(read_files(&files, &source)?, source, profiles))
}

/// The sets that fit a vehicle: its profile's make, its model year and its model. Nothing is guessed: a set that names a
/// make, years or models fits only a vehicle whose make, year or model is known and matches (otherwise it is chosen with
/// `--set`). A set that names the model comes before the make-wide ones, which are for a model without a set of its own. The simulated vehicle gets only the built-in "sim" set, and no real vehicle gets it.
pub fn sets_for<'a>(
    sets: &'a [Loaded],
    make: Option<&str>,
    year: Option<u16>,
    model: Option<&str>,
    vin: Option<&str>,
) -> Vec<&'a Loaded> {
    let sim = vin == Some(crate::sim::VIN);
    let other = model.and_then(crate::vinmodel::other_name);
    let named: Vec<&str> = model.into_iter().chain(other.as_deref()).collect();
    let mut fit: Vec<&Loaded> = sets
        .iter()
        .filter(|s| (s.set.name == SIM_SET) == sim)
        .filter(|s| {
            sim || make
                .is_some_and(|m| !s.set.make.is_empty() && s.set.make.eq_ignore_ascii_case(m))
        })
        .filter(|s| s.set.years.is_empty() || year.is_some_and(|y| md::year_in(&s.set.years, y)))
        .filter(|s| {
            s.set.models.is_empty()
                || (s.set.models.iter()).any(|p| named.iter().any(|m| model_fits(p, m)))
        })
        .collect();
    // a set for this model comes before one for the whole make (OBDb's make-wide sets, ICA-295)
    if fit.iter().any(|s| !s.set.models.is_empty()) {
        fit.retain(|s| !s.set.models.is_empty());
    }
    fit
}

/// The built-in set for the simulated vehicle: never used on any other.
pub const SIM_SET: &str = "sim";

/// Why `set` may not be used on this vehicle even when named with `--set`, if it may not: the simulated vehicle's set
/// (made-up identifiers) on anything but the simulated vehicle's VIN, an unread VIN included.
pub fn set_refused(set: &str, vin: Option<&str>) -> Option<String> {
    (set == SIM_SET && vin != Some(crate::sim::VIN)).then(|| {
        format!(
            "the {SIM_SET:?} set is the simulated vehicle's (made-up identifiers): it is never sent to another vehicle{}",
            if vin.is_none() {
                " (this one's VIN could not be read)"
            } else {
                ""
            }
        )
    })
}

/// Words of a model name, lowercase: letters and digits, everything else a break ("F-150" is "f", "150").
fn model_words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Whether a set's model phrase ("F 150", "Tacoma") is in the vehicle's model name as whole words in a row ("2017 Ford
/// F-150 XLT" and "F150" fit "F 150"; "Focus" and "F-250" do not).
pub fn model_fits(phrase: &str, model: &str) -> bool {
    let p = model_words(phrase);
    let m = model_words(model);
    if p.is_empty() {
        return false;
    }
    let joined = p.concat();
    m.windows(p.len()).any(|w| w == p.as_slice()) || m.contains(&joined)
}

/// Puts the values I named in the module files `old` of a set (as they are written) into `new`, the capture that replaces
/// them: their names and layouts are mine, not the capture's, so they stay, as the names beside an imported set's files do.
/// A request with such values keeps all its values, and one the capture does not have stays with its samples. Returns how
/// many stay; an error when they do not fit what the capture shows.
pub fn keep_named(old: &[ModuleDef], new: &mut Vec<ModuleDef>) -> Result<usize, String> {
    let mut kept = 0;
    for m in old {
        for r in &m.requests {
            let named = r.values.iter().filter(|v| md::capture::named_by_hand(v));
            let named = named.count();
            if named == 0 {
                continue;
            }
            kept += named;
            let i = new
                .iter()
                .position(|n| place(n) == place(m))
                .unwrap_or_else(|| {
                    let mut head = m.clone();
                    head.requests.clear();
                    new.push(head);
                    new.len() - 1
                });
            let same = |n: &&mut md::RequestDef| (n.service, n.ident) == (r.service, r.ident);
            match new[i].requests.iter_mut().find(same) {
                Some(n) => {
                    n.values.clone_from(&r.values);
                    n.min_len = n.min_len.max(r.min_len);
                }
                None => new[i].requests.push(r.clone()),
            }
        }
    }
    for m in new {
        md::validate(m).map_err(|e| {
            format!(
                "{}: the values named by hand in the set there do not fit this capture ({e}): give it another --name",
                m.module.label()
            )
        })?;
    }
    Ok(kept)
}

/// Writes an import as a set in `root` (the user's library): refuses to replace a set that is there unless `replace`. What
/// is mine in the set it replaces stays: the names I gave its values, and the copies kept of files I had written in. A file
/// there that cannot be read (a slip made in it by hand) is kept as such a copy ("7E0.toml.before-1"), and so is every file
/// of a set whose set.toml cannot be. Returns the set's folder and the copies made now.
pub fn write_set(
    root: &Path,
    imp: &Imported,
    replace: bool,
) -> Result<(PathBuf, Vec<PathBuf>), String> {
    crate::guest::writes("a module-data set")?;
    let set = imp
        .set
        .as_ref()
        .ok_or("the import has no set information")?;
    md::check_set(set)?;
    let dir = root.join(&set.name);
    let e = |p: &Path, x: std::io::Error| format!("{}: {x}", p.display());
    // (its name, what is in it, whether it is a copy made now)
    let mut mine: Vec<(String, Vec<u8>, bool)> = Vec::new();
    if dir.exists() {
        if !replace {
            return Err(format!(
                "{} is there already: --replace replaces it",
                dir.display()
            ));
        }
        let whole = read_dir(&dir).is_ok();
        for f in std::fs::read_dir(&dir).map_err(|x| e(&dir, x))?.flatten() {
            let (p, name) = (f.path(), f.file_name().to_string_lossy().into_owned());
            let kept = name == OWN_NAMES || name.contains(BEFORE);
            if !kept && !name.ends_with(".toml") {
                continue;
            }
            let bytes = std::fs::read(&p).map_err(|x| e(&p, x))?;
            let reads = || {
                std::str::from_utf8(&bytes)
                    .is_ok_and(|t| name == "set.toml" || md::parse_module(t, &name).is_ok())
            };
            if kept || !whole || !reads() {
                mine.push((name, bytes, !kept));
            }
        }
        std::fs::remove_dir_all(&dir).map_err(|x| e(&dir, x))?;
    }
    std::fs::create_dir_all(&dir).map_err(|x| e(&dir, x))?;
    for (name, text) in md::set_files(set, &imp.modules) {
        let p = dir.join(&name);
        std::fs::write(&p, text).map_err(|x| e(&p, x))?;
    }
    // the copies there already first, so that one made now takes a number of its own
    mine.sort_by_key(|m| m.2);
    let mut copies = Vec::new();
    for (name, bytes, now) in mine {
        let p = if now {
            before_path(&dir.join(&name))
        } else {
            dir.join(&name)
        };
        std::fs::write(&p, bytes).map_err(|x| e(&p, x))?;
        if now {
            copies.push(p);
        }
    }
    copies.sort();
    Ok((dir, copies))
}

/// What the name of a copy kept of a set's file has after the file's own ("7E0.toml.before-1").
const BEFORE: &str = ".toml.before-";

/// Where the file at `path`, a set's, is kept as it was: beside it, under the first number that is free.
pub fn before_path(path: &Path) -> PathBuf {
    (1..)
        .map(|n| path.with_extension(format!("toml.before-{n}")))
        .find(|p| !p.exists())
        .expect("some number is free")
}

// ---------------------------------------------------------------------------------------------------------------------
// Reading

/// One value as read.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub id: String,
    pub name: String,
    pub path: String,
    /// The definition's own unit (converted for display by `shown`).
    pub unit: String,
    pub decimals: Option<u8>,
    pub shown: Shown,
    /// The source marks this value not yet verified for the vehicle's model year.
    pub unverified: bool,
    pub at_limit: bool,
    /// Why it cannot be right on this vehicle (`doubt`), when it was held against what the vehicle says and is not.
    pub doubt: Option<crate::doubt::Doubt>,
}

impl Reading {
    /// The value as text: US units when `us`, then the marks ("at limit", "unverified", why it looks wrong).
    pub fn text(&self, us: bool) -> String {
        let mut t = match &self.shown {
            Shown::Number(x) => {
                let (v, u) = units::shown(&self.unit, *x, us);
                let n = match self.decimals {
                    Some(d) => format!("{v:.*}", d as usize),
                    // up to two decimals, without trailing zeros
                    None => {
                        let t = format!("{v:.2}");
                        let t = t.trim_end_matches('0').trim_end_matches('.');
                        if t == "-0" {
                            "0".into()
                        } else {
                            t.to_string()
                        }
                    }
                };
                if u.is_empty() {
                    n
                } else if u == "min" && v >= 600.0 {
                    format!("{n} {u}, {} h", crate::j1979::thousands((v / 60.0) as u64))
                } else {
                    format!("{n} {u}")
                }
            }
            Shown::State(s) | Shown::Text(s) | Shown::Hex(s) => s.clone(),
            Shown::NoReading => "no reading".into(),
        };
        if self.at_limit {
            t += " (at limit)";
        }
        if self.unverified {
            t += " (unverified)";
        }
        if let Some(d) = &self.doubt {
            t += &format!(" (looks wrong: {})", d.why(us));
        }
        t
    }

    /// The value as a number in the units `text` shows, for a CSV column.
    pub fn number(&self, us: bool) -> Option<f64> {
        match self.shown {
            Shown::Number(x) => Some(units::shown(&self.unit, x, us).0),
            _ => None,
        }
    }

    /// The unit `text` shows.
    pub fn shown_unit(&self, us: bool) -> &str {
        units::shown(&self.unit, 0.0, us).1
    }
}

/// What one request did.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Values(Vec<Reading>),
    /// `7F <service> <code>`.
    Refused(u8),
    /// No answer.
    Silent,
    /// An answer with fewer data bytes than the definition needs (another variant of the module).
    Short(usize),
    /// Not sent, and why.
    Skipped(String),
    /// Asked too recently (its `every`): not sent this pass.
    NotDue,
    /// The adapter or the answer failed.
    Failed(String),
}

impl Outcome {
    /// In words, for every outcome but values.
    pub fn describe(&self) -> String {
        match self {
            Outcome::Values(v) => format!("{} value(s)", v.len()),
            Outcome::Refused(c) => format!("refused (7F {c:02X}: {})", uds::nrc(*c)),
            Outcome::Silent => "no answer".into(),
            Outcome::Short(n) => {
                format!("answer too short ({n} data bytes): another variant of the module?")
            }
            Outcome::Skipped(why) => format!("not sent: {why}"),
            Outcome::NotDue => "not due yet".into(),
            Outcome::Failed(e) => format!("failed: {e}"),
        }
    }
}

/// What a read covers.
#[derive(Clone, Debug, Default)]
pub struct Scope {
    /// The vehicle's model year, when known.
    pub year: Option<u16>,
    /// Send requests limited to some years even though the year is unknown.
    pub all_years: bool,
    /// Requests this vehicle refused before (from its state): skipped, unless `retry`.
    pub refused_before: BTreeSet<Key>,
    pub retry: bool,
    /// Requests this vehicle never answered while driving: a recording leaves them out (`silent`, ICA-269), and nothing
    /// else looks at them.
    pub silent: crate::silent::Silent,
}

/// A module as the pacer and a vehicle's state tell modules apart: its request ID and, behind a gateway, its address
/// byte. The modules behind one gateway share its request ID, and what one of them did (silence, a slowdown, a refusal
/// kept for the session or for the vehicle, a value checked) is not another's.
pub type Place = (u32, Option<u8>);

/// The module `m` is, as a `Place`.
pub fn place(m: &ModuleDef) -> Place {
    (m.module.tx, m.module.ext)
}

/// (module, service, identifier): a request as the pacer and a vehicle's state (`State`, `module-data.toml`) key it.
pub type Key = (Place, u8, u16);

/// The key of request `r` of module `m`.
pub fn key(m: &ModuleDef, r: &RequestDef) -> Key {
    (place(m), r.service, r.ident)
}

/// "7C0", "750.2A", "18DA30F1": a module in the pacer's words.
fn place_label(p: Place) -> String {
    let id = if p.0 > 0x7FF {
        format!("{:08X}", p.0)
    } else {
        format!("{:03X}", p.0)
    };
    match p.1 {
        Some(a) => format!("{id}.{a:02X}"),
        None => id,
    }
}

/// Whether the source marks `r` unverified for this year (with the year unknown: when it marks any year).
pub(crate) fn unverified(r: &RequestDef, year: Option<u16>) -> bool {
    match year {
        Some(y) => !r.unverified.is_empty() && md::year_in(&r.unverified, y),
        None => !r.unverified.is_empty(),
    }
}

/// One request: every gate checked again, paced, sent, and its answer decoded.
pub fn read_request(
    link: &mut dyn Link,
    pacer: &mut Pacer,
    gates: &Gates,
    m: &ModuleDef,
    r: &RequestDef,
    scope: &Scope,
) -> Outcome {
    match fetch_request(link, pacer, gates, m, r, scope) {
        Ok(d) => decode_all(r, &d, scope.year),
        Err(o) => o,
    }
}

/// `read_request` up to the answer: every gate checked again, paced and sent; the answer's data (after the echo), or the
/// outcome when there is none. Naming unknown values (`naming`) works on the bytes themselves.
pub fn fetch_request(
    link: &mut dyn Link,
    pacer: &mut Pacer,
    gates: &Gates,
    m: &ModuleDef,
    r: &RequestDef,
    scope: &Scope,
) -> Result<Vec<u8>, Outcome> {
    fetch_request_in(link, pacer, gates, m, r, scope, false)
}

/// `fetch_request`, with `in_session` when the module was put in the extended session for this request
/// (`sessionread`, ICA-189): a request that needs that session then passes the gates; one that needs another never does.
pub(crate) fn fetch_request_in(
    link: &mut dyn Link,
    pacer: &mut Pacer,
    gates: &Gates,
    m: &ModuleDef,
    r: &RequestDef,
    scope: &Scope,
    in_session: bool,
) -> Result<Vec<u8>, Outcome> {
    may_send_in(gates, m, r, scope, in_session)?;
    let reach = link.reach();
    if m.module.ids == Ids::Can29 && !reach.can29 && !reach.switch29 {
        return Err(Outcome::Skipped(
            "a 29-bit ID, and this vehicle's CAN carries 11-bit IDs to this adapter".into(),
        ));
    }
    let k = key(m, r);
    pacer.before(k, r.every)?;
    // the gates hold both to one module's IDs
    let (tx, rx) = (m.module.tx, m.module.rx());
    let nap = pacer.nap();
    let ask = |link: &mut dyn Link| match on_bus(link, &m.module, |l| {
        uds::read_data_with(l, tx, rx, r.service, r.ident, &mut |d| nap(d))
    }) {
        Ok(DataAnswer::Data(d)) => Ok(d),
        Ok(DataAnswer::Refused(c)) => Err(Outcome::Refused(c)),
        Ok(DataAnswer::Silent) => Err(Outcome::Silent),
        // a key off answers NO DATA, UNABLE TO CONNECT or CAN ERROR: no answer, not a failure that drops the request
        // for good (ICA-180: a watch resumes when the vehicle wakes)
        Err(e) if e.is_silence() => Err(Outcome::Silent),
        Err(e) => Err(Outcome::Failed(e.to_string())),
    };
    let mut out = ask(link);
    // A negative answer names no identifier, so it could be a late refusal of an earlier request: one that would drop
    // this request for the session (or be kept for the vehicle as "not there") is asked once more, paced, and believed
    // only when the module refuses again.
    if matches!(out, Err(Outcome::Refused(c)) if lasting_refusal(c)) {
        pacer.again(k);
        out = ask(link);
    }
    if let (Some(kept), Ok(d)) = (pacer.bytes.as_mut(), &out) {
        kept.insert(k, d.clone());
    }
    // an answer is paced as any answer with data is, whether or not its values decode
    let data = Outcome::Values(Vec::new());
    pacer.after(
        k,
        match &out {
            Ok(_) => &data,
            Err(o) => o,
        },
    );
    out
}

/// Whether `read_request` would send `r` to `m` at all, before the pacer is asked: every gate (reachable, the module and
/// request gates, no session, the model years, a refusal kept for this vehicle); the outcome saying why not otherwise. A
/// recording builds its columns from what passes.
pub fn may_send(
    gates: &Gates,
    m: &ModuleDef,
    r: &RequestDef,
    scope: &Scope,
) -> Result<(), Outcome> {
    may_send_in(gates, m, r, scope, false)
}

/// `may_send`; with `in_session` (the module is in the extended session, opened by `sessionread` for these reads), a
/// request that needs the extended session passes, and one that needs any other session is refused all the same.
pub(crate) fn may_send_in(
    gates: &Gates,
    m: &ModuleDef,
    r: &RequestDef,
    scope: &Scope,
    in_session: bool,
) -> Result<(), Outcome> {
    if let Err(why) = reachable(m) {
        return Err(Outcome::Skipped(why.into()));
    }
    if let Some(why) = gates.request_refused(m, r) {
        return Err(Outcome::Skipped(why));
    }
    if let Some(s) = &r.needs_session {
        if !in_session {
            return Err(Outcome::Skipped(
                "needs a diagnostic session (Icarus opens one only for a vehicle with session reads switched on)"
                    .into(),
            ));
        }
        crate::sessionread::opens(s).map_err(Outcome::Skipped)?;
    }
    if !r.years.is_empty() {
        match scope.year {
            Some(y) if !md::year_in(&r.years, y) => {
                return Err(Outcome::Skipped(format!("not for {y}")))
            }
            None if !scope.all_years => {
                return Err(Outcome::Skipped(
                    "for some model years only, and the year is not known (--year or --all-years)"
                        .into(),
                ))
            }
            _ => {}
        }
    }
    if scope.refused_before.contains(&key(m, r)) && !scope.retry {
        return Err(Outcome::Skipped(
            "this vehicle refused it before (--all asks again)".into(),
        ));
    }
    Ok(())
}

/// A refusal asking again cannot change in this session: not there (11, 12, 31), security access (33), or a session
/// Icarus does not open (7E, 7F). It drops the request for the session, and 11/12/31 are kept for the vehicle.
pub fn lasting_refusal(code: u8) -> bool {
    matches!(code, 0x11 | 0x12 | 0x31 | 0x33 | 0x7E | 0x7F)
}

/// Every value of a request from its answer's data (after the echo).
pub fn decode_all(r: &RequestDef, data: &[u8], year: Option<u16>) -> Outcome {
    if data.len() < r.min_len.unwrap_or(0) {
        return Outcome::Short(data.len());
    }
    let unv = unverified(r, year);
    let mut out = Vec::new();
    for v in &r.values {
        match md::decode(v, data) {
            Ok(d) => out.push(Reading {
                id: v.id.clone(),
                name: v.name.clone(),
                path: v.path.clone(),
                unit: v.unit.clone(),
                decimals: v.decimals,
                shown: d.shown,
                unverified: unv,
                at_limit: d.at_limit,
                doubt: None,
            }),
            Err(_) => return Outcome::Short(data.len()),
        }
    }
    Outcome::Values(out)
}

/// Every request of a module whose values pass `only` (all of them when None), in order, each with what it did. Values
/// not passing `only` are left out of the readings; a request none of whose values pass is not sent. The request itself
/// is returned, not its label: one module may hold the same `22 xxxx` several times, one layout for each range of
/// model years, each with its own value ids.
pub fn read_module<'m>(
    link: &mut dyn Link,
    pacer: &mut Pacer,
    gates: &Gates,
    m: &'m ModuleDef,
    scope: &Scope,
    only: Option<&dyn Fn(&ValueDef) -> bool>,
) -> Vec<(&'m RequestDef, Outcome)> {
    let mut out = Vec::new();
    for r in &m.requests {
        let wanted: Vec<&ValueDef> = r
            .values
            .iter()
            .filter(|v| only.is_none_or(|f| f(v)))
            .collect();
        if wanted.is_empty() {
            continue;
        }
        let mut o = read_request(link, pacer, gates, m, r, scope);
        if let Outcome::Values(v) = &mut o {
            v.retain(|x| wanted.iter().any(|w| w.id == x.id));
        }
        out.push((r, o));
    }
    out
}

// ---------------------------------------------------------------------------------------------------------------------
// Pacing

/// The least time between any two data requests.
pub const MIN_GAP: Duration = Duration::from_millis(50);
/// No request is asked more often than this, whatever its `every`.
pub const MIN_EVERY: Duration = Duration::from_millis(250);
/// The most a busy module is slowed to.
pub const MAX_SLOW: Duration = Duration::from_secs(2);

/// How many failed answers in a row (garbled, the adapter's error) drop a request for the session.
pub const MAX_FAILED: u32 = 3;

/// The one rate limit every data request goes through (one per link). The clock is passed in, so tests check the pacing
/// without sleeping; `uds::read_data` waits through the same clock between the sends of one request (see there: at most
/// 8 sends a call, none closer than 50 ms; a lasting refusal is asked once more, after the gap, so 16 at the very most),
/// and the gap to the next request is counted from the end of the last.
pub struct Pacer {
    now: fn() -> Instant,
    sleep: fn(Duration),
    /// Why reading must stop now (Ctrl+C, a recording that owns the adapter), if it must.
    stop: fn() -> Option<String>,
    gap: Duration,
    last: Option<Instant>,
    asked: HashMap<Key, Instant>,
    /// A busy module's own gap, and the clean answers since it was last raised.
    slow: HashMap<Place, (Duration, u32)>,
    last_module: HashMap<Place, Instant>,
    silent: HashMap<Place, u32>,
    /// Whether the last request to a module got a real answer (data or a refusal); a sweep asks a refusal again unless so.
    answered: HashMap<Place, bool>,
    failed: HashMap<Key, u32>,
    dropped: HashMap<Key, String>,
    gone: HashMap<Place, String>,
    /// The battery, measured between modules (ICA-306).
    battery: crate::lowbattery::Watch,
    /// The last data each request gave, bytes as they came, when kept (`keeping_bytes`).
    bytes: Option<HashMap<Key, Vec<u8>>>,
    /// Requests sent so far.
    pub sent: u64,
}

impl Pacer {
    pub fn new(now: fn() -> Instant, sleep: fn(Duration), stop: fn() -> Option<String>) -> Pacer {
        Pacer {
            now,
            sleep,
            stop,
            gap: MIN_GAP,
            last: None,
            asked: HashMap::new(),
            slow: HashMap::new(),
            last_module: HashMap::new(),
            silent: HashMap::new(),
            answered: HashMap::new(),
            failed: HashMap::new(),
            dropped: HashMap::new(),
            gone: HashMap::new(),
            battery: crate::lowbattery::Watch::off(),
            bytes: None,
            sent: 0,
        }
    }

    /// The real clock; the gap raised by `ICARUS_DATA_GAP_MS` (never lowered below 50 ms); stops on Ctrl+C (when
    /// `actuator::catch_interrupt` was called) and, on a real vehicle (not `stand_in`: the simulated vehicle or a replay
    /// is no vehicle a recording is on), when a drive is being recorded in the background.
    pub fn real(stand_in: bool) -> Pacer {
        fn interrupted() -> Option<String> {
            crate::actuator::interrupted().then(|| "stopped (Ctrl+C)".into())
        }
        fn stop() -> Option<String> {
            interrupted().or_else(|| {
                crate::drivelog::recording_now()
                    .map(|p| format!("a recording owns the vehicle ({})", p.display()))
            })
        }
        let gap = std::env::var("ICARUS_DATA_GAP_MS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .map(Duration::from_millis)
            .unwrap_or(MIN_GAP);
        let stops: fn() -> Option<String> = if stand_in { interrupted } else { stop };
        Pacer::new(Instant::now, std::thread::sleep, stops).with_gap(gap)
    }

    /// A longer gap between requests (a shorter one than 50 ms is not taken).
    pub fn with_gap(mut self, gap: Duration) -> Pacer {
        self.gap = gap.max(MIN_GAP);
        self
    }

    /// Stops when the battery falls too low (`battery_stops`).
    pub fn with_battery(mut self, battery: crate::lowbattery::Watch) -> Pacer {
        self.battery = battery;
        self
    }

    /// Keeps the bytes of each answer when `on` (`bytes`).
    pub fn keeping_bytes(mut self, on: bool) -> Pacer {
        self.bytes = on.then(HashMap::new);
        self
    }

    /// What request `k` last answered (after the echo), when bytes are kept.
    pub fn bytes(&self, k: Key) -> Option<&[u8]> {
        self.bytes.as_ref()?.get(&k).map(Vec::as_slice)
    }

    /// Between two modules: why reading must stop for the battery, if it must.
    pub fn battery_stops(&mut self, link: &mut dyn Link) -> Option<String> {
        self.battery.stops(link)
    }

    pub fn gap(&self) -> Duration {
        self.gap
    }

    /// Why reading must stop now, if it must.
    pub fn stopped(&self) -> Option<String> {
        (self.stop)()
    }

    /// Asks the modules that stopped answering (three reads in a row unanswered) again from now on: a watch whose file
    /// is closed for a silence looks now and then whether the vehicle woke (ICA-180). Refusals stay as they were.
    pub fn ask_again(&mut self) {
        self.gone.clear();
        self.silent.clear();
    }

    /// How long `before` would wait now before asking `k` (the least gap, and a busy module's own slowdown), without
    /// waiting or counting anything: a recording asks first, and leaves a slowed module for a later sweep rather than
    /// hold its standard values up (ICA-218).
    pub fn would_wait(&self, k: Key) -> Duration {
        let now = (self.now)();
        let mut until = self.last.map(|l| l + self.gap);
        if let (Some((slow, _)), Some(t)) = (self.slow.get(&k.0), self.last_module.get(&k.0)) {
            let u = *t + *slow;
            until = Some(until.map_or(u, |x| x.max(u)));
        }
        until
            .filter(|u| *u > now)
            .map_or(Duration::ZERO, |u| u - now)
    }

    /// Whether the last request to the module at `place` brought no real answer (silence, a timeout, a garbled or failed
    /// one, or none yet): only then can a refusal that names no identifier be a late answer to an earlier request. A
    /// sweep (ICA-126) asks a refusal again only so; `fetch_request` always does.
    pub(crate) fn after_no_answer(&self, place: Place) -> bool {
        !self.answered.get(&place).copied().unwrap_or(false)
    }

    /// The pacer's clock now (a sweep's own time limits are counted on it, so tests count them without sleeping).
    pub fn now(&self) -> Instant {
        (self.now)()
    }

    /// A read of the vehicle that is no request of this pacer's (the conditions a sweep holds to): waits out the gap
    /// first, and counts the gap from the end of it.
    pub(crate) fn paced_other<R>(&mut self, f: impl FnOnce() -> R) -> R {
        let now = (self.now)();
        if let Some(u) = self.last.map(|l| l + self.gap).filter(|u| *u > now) {
            (self.sleep)(u - now);
        }
        let r = f();
        self.last = Some((self.now)());
        r
    }

    /// Why the module at `place` is asked nothing more this session, if it stopped answering (`after`: three reads in
    /// a row).
    pub(crate) fn gone(&self, place: Place) -> Option<&str> {
        self.gone.get(&place).map(String::as_str)
    }

    /// Counts the gap from now when this pacer has sent nothing yet: whoever sends through a pacer made a moment ago
    /// (a command that has just read a module's identity by other means) calls this first, so its first request waits
    /// the gap as every later one does.
    pub(crate) fn begin(&mut self) {
        if self.last.is_none() {
            self.last = Some((self.now)());
        }
    }

    /// The pacer's own wait, for whoever sends through it (`uds::read_data_with` between the sends of one request).
    pub(crate) fn nap(&self) -> fn(Duration) {
        self.sleep
    }

    /// Before a request: waits out the gap, or says why it must not go now.
    pub(crate) fn before(&mut self, k: Key, every: Option<f64>) -> Result<(), Outcome> {
        if let Some(why) = (self.stop)() {
            return Err(Outcome::Skipped(why));
        }
        if let Some(why) = self.gone.get(&k.0) {
            return Err(Outcome::Skipped(why.clone()));
        }
        if let Some(why) = self.dropped.get(&k) {
            return Err(Outcome::Skipped(why.clone()));
        }
        let now = (self.now)();
        if let (Some(e), Some(t)) = (every, self.asked.get(&k)) {
            let period = Duration::from_secs_f64(e).max(MIN_EVERY);
            if now.duration_since(*t) < period {
                return Err(Outcome::NotDue);
            }
        }
        let mut until = self.last.map(|l| l + self.gap);
        if let (Some((slow, _)), Some(t)) = (self.slow.get(&k.0), self.last_module.get(&k.0)) {
            let u = *t + *slow;
            until = Some(until.map_or(u, |x| x.max(u)));
        }
        if let Some(u) = until.filter(|u| *u > now) {
            (self.sleep)(u - now);
        }
        let at = (self.now)();
        self.last = Some(at);
        self.last_module.insert(k.0, at);
        self.asked.insert(k, at);
        self.sent += 1;
        Ok(())
    }

    /// Before the same request is asked once more within one read (to confirm a refusal): the gap, and a busy module's
    /// own, waited from the end of the answer; it counts as a request sent.
    pub(crate) fn again(&mut self, k: Key) {
        let mut wait = self.gap;
        if let Some((slow, _)) = self.slow.get(&k.0) {
            wait = wait.max(*slow);
        }
        (self.sleep)(wait);
        let at = (self.now)();
        self.last = Some(at);
        self.last_module.insert(k.0, at);
        self.sent += 1;
    }

    /// After an answer: a busy module is slowed; a refused request, one that failed `MAX_FAILED` times in a row, or a silent
    /// module dropped for the session. The gap to the next request starts now.
    pub(crate) fn after(&mut self, k: Key, o: &Outcome) {
        let at = (self.now)();
        self.last = Some(at);
        self.last_module.insert(k.0, at);
        if !matches!(o, Outcome::Failed(_)) {
            self.failed.remove(&k);
        }
        let real = matches!(
            o,
            Outcome::Refused(_) | Outcome::Values(_) | Outcome::Short(_)
        );
        self.answered.insert(k.0, real);
        // a refusal is an answer: the module is there, so the silences before it no longer count in a row
        if real {
            self.silent.insert(k.0, 0);
        }
        match o {
            Outcome::Refused(0x21) => {
                let s = self.slow.entry(k.0).or_insert((Duration::ZERO, 0));
                s.0 = (s.0 * 2).max(self.gap * 2).min(MAX_SLOW);
                s.1 = 0;
            }
            Outcome::Refused(c @ (0x11 | 0x12 | 0x31)) => {
                self.dropped.insert(
                    k,
                    format!("refused this session (7F {c:02X}: {})", uds::nrc(*c)),
                );
            }
            // security access or another session: Icarus unlocks nothing and opens no session, so asking again changes
            // nothing
            Outcome::Refused(c @ (0x33 | 0x7E | 0x7F)) => {
                self.dropped.insert(
                    k,
                    format!(
                        "refused this session (7F {c:02X}: {}; Icarus unlocks nothing, and opens a session only for session reads)",
                        uds::nrc(*c)
                    ),
                );
            }
            Outcome::Failed(e) => {
                let n = self.failed.entry(k).or_insert(0);
                *n += 1;
                if *n >= MAX_FAILED {
                    self.dropped.insert(
                        k,
                        format!("failed {MAX_FAILED} times in a row this session (last: {e})"),
                    );
                }
            }
            Outcome::Silent => {
                let n = self.silent.entry(k.0).or_insert(0);
                *n += 1;
                if *n >= 3 {
                    self.gone.insert(
                        k.0,
                        format!("{} stopped answering (ignition off?)", place_label(k.0)),
                    );
                }
            }
            Outcome::Values(_) | Outcome::Short(_) | Outcome::Refused(_) => {
                self.silent.insert(k.0, 0);
                if let Some(s) = self.slow.get_mut(&k.0) {
                    s.1 += 1;
                    if s.1 >= 10 {
                        s.0 /= 2;
                        s.1 = 0;
                        if s.0 < self.gap {
                            s.0 = Duration::ZERO;
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Per-vehicle state

/// `module-data.toml` in a vehicle's `Definitions` folder: the set it uses, what each request did, the values checked;
/// those of the modules behind a gateway in `module-data-gateway.toml` beside it (`GATEWAY_FILE`), the files chosen
/// for modules with several in `module-data-variants.toml` (`VARIANTS_FILE`), and what each checked value was then in
/// `module-data-checks.toml` (`CHECKS_FILE`).
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct State {
    #[serde(default)]
    pub set: Option<String>,
    #[serde(default, rename = "request")]
    pub requests: Vec<RequestState>,
    #[serde(default, rename = "value")]
    pub values: Vec<ValueState>,
    /// The file I chose for each module with several in the set (variants, ICA-184), where its identity picked none.
    #[serde(default, rename = "variant")]
    pub variants: Vec<VariantChoice>,
    /// What each value was when it was marked as checked (ICA-276); a mark from before this was kept has none.
    #[serde(default, rename = "check")]
    pub checks: Vec<CheckedAs>,
}

/// A value as it was when it was marked as checked (`[[check]]`, ICA-276).
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CheckedAs {
    pub module: u32,
    /// The module's address byte behind a gateway, as in `RequestState`.
    #[serde(default)]
    pub ext: Option<u8>,
    pub id: String,
    /// The value then, in the words of `made_on`.
    pub value: String,
}

/// What a check stands for (ICA-276): the value's name, the request it is in, and how its bytes are read. Named as
/// something else, laid out anew or in another request it is another value, and these words differ. Its ID, its place in
/// the tree, its notes, its decimals and its limits are not part of it.
fn made_on(r: &RequestDef, v: &ValueDef) -> String {
    let mut o = format!(
        "{}: {} byte {} bit {}, {} bits {}{}, (raw * {} + {}) / {} + {}",
        v.name.trim(),
        r.label(),
        v.byte,
        v.bit,
        v.bits,
        v.order.word(),
        if v.signed { " signed" } else { "" },
        v.mul,
        v.bias,
        v.div,
        v.add
    );
    if !v.unit.is_empty() {
        o += &format!(" {}", v.unit);
    }
    if v.kind != md::ValueKind::Number {
        o += &format!(", {}", format!("{:?}", v.kind).to_lowercase());
    }
    for (raw, label) in &v.states {
        o += &format!(", {raw} = {label}");
    }
    o
}

/// The file chosen for a module that has several in the vehicle's set (`[[variant]]`, ICA-184).
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct VariantChoice {
    pub module: u32,
    /// The module's address byte behind a gateway, as in `RequestState`.
    #[serde(default)]
    pub ext: Option<u8>,
    /// The file's name in the set's folder ("700_708.toml").
    pub file: String,
    /// When it was chosen.
    pub chosen: String,
    /// Chosen against the one file the module's identity matched: it holds over the identity until I choose again.
    #[serde(default)]
    pub over_identity: bool,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RequestState {
    pub module: u32,
    /// The module's address byte behind a gateway (`ext = 0x2A`): such an entry is kept in the gateway file
    /// (`GATEWAY_FILE`). A main file written before the byte was kept has none: its entries are read as those of the
    /// modules without one.
    #[serde(default)]
    pub ext: Option<u8>,
    pub service: u8,
    pub ident: u16,
    /// The first positive answer of the right length.
    #[serde(default)]
    pub answered: Option<String>,
    /// "7F 22 31": not on this vehicle.
    #[serde(default)]
    pub refused: Option<String>,
    /// Answered with this many data bytes, too few.
    #[serde(default)]
    pub short: Option<usize>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ValueState {
    pub module: u32,
    /// The module's address byte behind a gateway, as in `RequestState`.
    #[serde(default)]
    pub ext: Option<u8>,
    pub id: String,
    /// When the owner confirmed it reads right.
    pub checked: String,
    #[serde(default)]
    pub note: Option<String>,
}

/// Where a vehicle's state goes: its folder's `Definitions/module-data.toml`; the simulated vehicle's in
/// `~/.local/state/icarus/sim/`. None for a vehicle whose VIN could not be read: its state is kept for the run only, never
/// shared with the simulation's or another unknown vehicle's.
pub fn state_path(vin: Option<&str>) -> Result<Option<PathBuf>, String> {
    // a guest's vehicle (ICA-172), and a bench ECM (ICA-194): no folder, its state for the run only
    if crate::guest::on() || crate::bench::on() {
        return Ok(None);
    }
    match vin {
        None => Ok(None),
        Some(v) if v == crate::sim::VIN => crate::audit::path()
            .and_then(|p| p.parent().map(|d| d.join("sim/module-data.toml")))
            .map(Some)
            .ok_or("no state folder".into()),
        // a replayed capture's masked VIN, a blank one, one that is no VIN: like an unread VIN's, for the run only (one
        // capture's, one bench ECU's, is not the next one's)
        Some(v) if !crate::garage::storable(v) => Ok(None),
        Some(v) => Ok(Some(
            crate::garage::ensure(v)
                .map_err(|x| format!("the vehicle's folder could not be made: {x}"))?
                .join("Definitions/module-data.toml"),
        )),
    }
}

/// The value IDs marked as checked (`State::check`) for the module at `at` on any of my vehicles or the simulated one. A
/// mark from before ICA-276 names its value by the ID alone, so another value given one of these would be shown as
/// checked too.
pub fn checked_ids(at: Place) -> Vec<String> {
    crate::garage::vehicles()
        .into_iter()
        .map(|(_, _, dir)| dir.join("Definitions/module-data.toml"))
        .chain(state_path(Some(crate::sim::VIN)).ok().flatten())
        .filter_map(|f| State::load(&f).ok())
        .flat_map(|s| s.values)
        .filter(|v| (v.module, v.ext) == at)
        .map(|v| v.id)
        .collect()
}

/// Beside a vehicle's `module-data.toml`, the entries of the modules behind a gateway (those with an address byte,
/// `ext`; ICA-228). An older Icarus reads the main file refusing any field it does not know, and would drop module data
/// altogether over an `ext` there; it never reads this file, and this one reads both.
pub const GATEWAY_FILE: &str = "module-data-gateway.toml";

/// The file beside the state at `path` that holds its gateway entries (`GATEWAY_FILE`).
pub fn gateway_path(path: &Path) -> PathBuf {
    path.with_file_name(GATEWAY_FILE)
}

/// Beside a vehicle's `module-data.toml`, the files chosen for its modules that have several in the set (ICA-184), those
/// behind a gateway with their address byte. A file of its own for the reason `GATEWAY_FILE` is one: an older Icarus
/// reads the other two refusing any table it does not know, and never reads this one.
pub const VARIANTS_FILE: &str = "module-data-variants.toml";

/// The file beside the state at `path` that holds its variant choices (`VARIANTS_FILE`).
pub fn variants_path(path: &Path) -> PathBuf {
    path.with_file_name(VARIANTS_FILE)
}

/// Beside a vehicle's `module-data.toml`, what each value marked as checked was then (ICA-276), those behind a gateway
/// with their address byte. A file of its own for the reason `VARIANTS_FILE` is one.
pub const CHECKS_FILE: &str = "module-data-checks.toml";

/// The file beside the state at `path` that holds what its checks were made on (`CHECKS_FILE`).
pub fn checks_path(path: &Path) -> PathBuf {
    path.with_file_name(CHECKS_FILE)
}

const CHECKS_HEAD: &str = "# Icarus: what each value marked as checked on this vehicle was then: its name, its request, its bytes and scaling. A mark \
     stands only for that.\n";
const STATE_HEAD: &str =
    "# Icarus: what each module-data request did on this vehicle, and the values checked on it.\n";
const VARIANTS_HEAD: &str =
    "# Icarus: the module-data file chosen for each of this vehicle's modules that has several in its set.\n";
const GATEWAY_HEAD: &str = "# Icarus: what each module-data request did on this vehicle's modules behind a gateway (each by its address \
     byte), and the values checked on them.\n";

impl State {
    /// The state at `path`, with the gateway entries kept beside it (`GATEWAY_FILE`); none yet: empty.
    pub fn load(path: &Path) -> Result<State, String> {
        let mut s = State::read(path)?;
        let g = State::read(&gateway_path(path))?;
        s.requests.extend(g.requests);
        s.values.extend(g.values);
        s.variants.extend(g.variants);
        s.variants
            .extend(State::read(&variants_path(path))?.variants);
        s.checks.extend(State::read(&checks_path(path))?.checks);
        Ok(s)
    }

    fn read(path: &Path) -> Result<State, String> {
        match std::fs::read_to_string(path) {
            Ok(t) => toml::from_str(&t).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(State::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// Writes the state to `path` and its gateway entries beside it (`GATEWAY_FILE`, removed when there are none),
    /// each file whole or not at all, so the main file stays one an older Icarus reads.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        // for the run only in a guest session (ICA-172; `state_path` gives no file then)
        if crate::guest::on() {
            return Ok(());
        }
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        let (main, gateway, variants, checks) = self.split();
        crate::vehicles::write_replacing(path, &main.to_toml())?;
        // a file beside it with nothing to keep is removed, so an emptied one leaves no stale entry
        let beside = |file: PathBuf, part: State, head: &str| {
            if part == State::default() {
                match std::fs::remove_file(&file) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                        Err(format!("{}: {e}", file.display()))
                    }
                    _ => Ok(()),
                }
            } else {
                crate::vehicles::write_replacing(&file, &part.text(head))
            }
        };
        beside(gateway_path(path), gateway, GATEWAY_HEAD)?;
        beside(variants_path(path), variants, VARIANTS_HEAD)?;
        beside(checks_path(path), checks, CHECKS_HEAD)
    }

    /// (the set and the entries of modules without an address byte, the entries of those behind a gateway, the variant
    /// choices, what the checks were made on).
    fn split(&self) -> (State, State, State, State) {
        let (gr, mr): (Vec<RequestState>, Vec<RequestState>) =
            self.requests.iter().cloned().partition(|r| r.ext.is_some());
        let (gv, mv): (Vec<ValueState>, Vec<ValueState>) =
            self.values.iter().cloned().partition(|v| v.ext.is_some());
        (
            State {
                set: self.set.clone(),
                requests: mr,
                values: mv,
                ..State::default()
            },
            State {
                requests: gr,
                values: gv,
                ..State::default()
            },
            State {
                variants: self.variants.clone(),
                ..State::default()
            },
            State {
                checks: self.checks.clone(),
                ..State::default()
            },
        )
    }

    /// The state as the main file's text.
    pub fn to_toml(&self) -> String {
        self.text(STATE_HEAD)
    }

    fn text(&self, head: &str) -> String {
        let q = |s: &str| toml::Value::String(s.to_string()).to_string();
        let mut o = String::from(head);
        if let Some(s) = &self.set {
            o += &format!("set = {}\n", q(s));
        }
        // the address byte only where there is one (the gateway file: `save` keeps the main file without any)
        let ext = |e: Option<u8>| e.map(|e| format!("ext = 0x{e:02X}\n")).unwrap_or_default();
        for r in &self.requests {
            o += &format!(
                "\n[[request]]\nmodule = 0x{:03X}\n{}service = 0x{:02X}\nident = 0x{:0w$X}\n",
                r.module,
                ext(r.ext),
                r.service,
                r.ident,
                w = if r.service == 0x22 { 4 } else { 2 }
            );
            if let Some(a) = &r.answered {
                o += &format!("answered = {}\n", q(a));
            }
            if let Some(a) = &r.refused {
                o += &format!("refused = {}\n", q(a));
            }
            if let Some(n) = r.short {
                o += &format!("short = {n}\n");
            }
        }
        for v in &self.values {
            o += &format!(
                "\n[[value]]\nmodule = 0x{:03X}\n{}id = {}\nchecked = {}\n",
                v.module,
                ext(v.ext),
                q(&v.id),
                q(&v.checked)
            );
            if let Some(n) = &v.note {
                o += &format!("note = {}\n", q(n));
            }
        }
        for c in &self.variants {
            o += &format!(
                "\n[[variant]]\nmodule = 0x{:03X}\n{}file = {}\nchosen = {}\n",
                c.module,
                ext(c.ext),
                q(&c.file),
                q(&c.chosen)
            );
            if c.over_identity {
                o += "over_identity = true\n";
            }
        }
        for c in &self.checks {
            o += &format!(
                "\n[[check]]\nmodule = 0x{:03X}\n{}id = {}\nvalue = {}\n",
                c.module,
                ext(c.ext),
                q(&c.id),
                q(&c.value)
            );
        }
        o
    }

    /// Keeps `file` as the one chosen for the module at `at` (ICA-184), in place of any earlier choice.
    pub fn choose_variant(&mut self, at: Place, file: &str, today: &str, over_identity: bool) {
        self.variants.retain(|c| (c.module, c.ext) != at);
        self.variants.push(VariantChoice {
            module: at.0,
            ext: at.1,
            file: file.to_string(),
            chosen: today.to_string(),
            over_identity,
        });
    }

    fn entry(&mut self, k: Key) -> &mut RequestState {
        let i = match self
            .requests
            .iter()
            .position(|r| ((r.module, r.ext), r.service, r.ident) == k)
        {
            Some(i) => i,
            None => {
                self.requests.push(RequestState {
                    module: k.0 .0,
                    ext: k.0 .1,
                    service: k.1,
                    ident: k.2,
                    ..Default::default()
                });
                self.requests.len() - 1
            }
        };
        &mut self.requests[i]
    }

    /// Notes what a request did (the first right-length answer, a refusal that says "not here", a short answer). True when
    /// something changed.
    pub fn record(&mut self, k: Key, o: &Outcome, today: &str) -> bool {
        let before = self.clone();
        match o {
            Outcome::Values(_) => {
                let e = self.entry(k);
                if e.answered.is_none() {
                    e.answered = Some(today.to_string());
                }
                (e.refused, e.short) = (None, None);
            }
            Outcome::Refused(c @ (0x11 | 0x12 | 0x31)) => {
                self.entry(k).refused = Some(format!("7F {:02X} {c:02X}", k.1));
            }
            Outcome::Short(n) => self.entry(k).short = Some(*n),
            _ => {}
        }
        *self != before
    }

    /// The requests this vehicle refused as not there.
    pub fn refused_keys(&self) -> BTreeSet<Key> {
        self.requests
            .iter()
            .filter(|r| r.refused.is_some())
            .map(|r| ((r.module, r.ext), r.service, r.ident))
            .collect()
    }

    /// Marks the value `id` of request `r`, of the module at `at`, as checked by the owner: as it is read now (`made_on`).
    pub fn check(&mut self, at: Place, r: &RequestDef, id: &str, note: Option<&str>, today: &str) {
        self.checks
            .retain(|c| !((c.module, c.ext) == at && c.id == id));
        let v = r.values.iter().find(|v| v.id == id);
        self.checks.extend(v.map(|v| CheckedAs {
            module: at.0,
            ext: at.1,
            id: id.to_string(),
            value: made_on(r, v),
        }));
        self.values
            .retain(|v| !((v.module, v.ext) == at && v.id == id));
        self.values.push(ValueState {
            module: at.0,
            ext: at.1,
            id: id.to_string(),
            checked: today.to_string(),
            note: note.map(str::to_string),
        });
    }

    /// The mark on the value `id` of request `r`, of the module at `at`: none when it was not checked, or was another value
    /// when it was (`made_on`, ICA-276). A mark from before that was kept does not say, and stands.
    pub fn checked(&self, at: Place, r: &RequestDef, id: &str) -> Option<&ValueState> {
        let v = r.values.iter().find(|v| v.id == id)?;
        let then = self
            .checks
            .iter()
            .find(|c| (c.module, c.ext) == at && c.id == id);
        if then.is_some_and(|c| c.value != made_on(r, v)) {
            return None;
        }
        self.values
            .iter()
            .find(|v| (v.module, v.ext) == at && v.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::Elm;
    use crate::sim::SimCar;
    use std::cell::Cell;

    thread_local! {
        static CLOCK: Cell<Duration> = const { Cell::new(Duration::ZERO) };
        static NAPS: Cell<Duration> = const { Cell::new(Duration::ZERO) };
    }
    fn base() -> Instant {
        static B: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        *B.get_or_init(Instant::now)
    }
    fn fake_now() -> Instant {
        base() + CLOCK.with(|c| c.get())
    }
    fn fake_sleep(d: Duration) {
        CLOCK.with(|c| c.set(c.get() + d));
        NAPS.with(|n| n.set(n.get() + d));
    }
    fn advance(d: Duration) {
        CLOCK.with(|c| c.set(c.get() + d));
    }
    fn never() -> Option<String> {
        None
    }
    fn pacer() -> Pacer {
        Pacer::new(fake_now, fake_sleep, never)
    }

    fn sim_set() -> Loaded {
        load_set("sim", None, &crate::vehicles::builtin()).unwrap()
    }

    /// The simulated transmission's request that holds its fluid temperature (`SIM_ATF`).
    fn atf_request() -> RequestDef {
        let set = sim_set();
        let holds = |r: &&RequestDef| r.values.iter().any(|v| v.id == "SIM_ATF");
        let m = set.module(0x701).unwrap();
        m.requests.iter().find(holds).unwrap().clone()
    }

    fn sim_scope() -> Scope {
        let year = crate::vin::decode(crate::sim::VIN).unwrap().year;
        assert_eq!(year, Some(2025), "the simulated VIN's model year");
        Scope {
            year,
            ..Default::default()
        }
    }

    fn values(o: &Outcome) -> &[Reading] {
        match o {
            Outcome::Values(v) => v,
            other => panic!("{other:?}"),
        }
    }

    fn find<'a>(v: &'a [Reading], id: &str) -> &'a Reading {
        v.iter().find(|r| r.id == id).unwrap()
    }

    #[test]
    fn every_built_in_set_is_icarus_own_and_loads_with_no_refusals() {
        for (n, _) in builtin() {
            let s = load_set(n, None, &crate::vehicles::builtin()).unwrap();
            assert_eq!(
                s.set.source.from, "Icarus",
                "{n}: built-in sets are Icarus's own facts only"
            );
            assert!(s.refused.is_empty(), "{n}: {:?}", s.refused);
            assert!(!s.modules.is_empty());
        }
    }

    #[test]
    fn reading_the_simulated_engine_and_transmission() {
        let set = sim_set();
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        let mut p = pacer();
        let scope = sim_scope();
        let engine = set.module(0x700).unwrap();
        let got = read_module(&mut elm, &mut p, &set.gates, engine, &scope, None);
        let labels: Vec<String> = got.iter().map(|g| g.0.label()).collect();
        assert_eq!(
            labels,
            vec!["22 1F01", "22 1F02", "22 1F03", "22 1F04", "22 1F05", "22 1F06", "22 1F07"]
        );
        // a 20-byte answer over several frames
        let v = values(&got[0].1);
        assert_eq!(find(v, "SIM_ECT").shown, Shown::Number(90.0));
        assert_eq!(find(v, "SIM_ECT").text(true), "194 °F");
        assert_eq!(find(v, "SIM_ECT").text(false), "90 °C");
        assert_eq!(find(v, "SIM_RPM").shown, Shown::Number(700.0));
        assert_eq!(find(v, "SIM_KNOCK").text(true), "-2.0 °", "signed");
        assert_eq!(find(v, "SIM_BATT").text(true), "14.1 V");
        assert_eq!(find(v, "SIM_VSS").text(true), "0 mph");
        assert_eq!(find(v, "SIM_TAG").shown, Shown::Text("ICARUS".into()));
        // "response pending" first, then the answer
        let trims = values(&got[1].1);
        assert_eq!(find(trims, "SIM_STFT").text(true), "2.3 %");
        assert_eq!(find(trims, "SIM_LTFT").text(true), "-10.2 %");
        assert_eq!(got[2].1, Outcome::Refused(0x31));
        assert_eq!(got[3].1, Outcome::Skipped("not for 2025".into()));
        assert!(matches!(&got[4].1, Outcome::Skipped(w) if w.contains("diagnostic session")));
        // the transmission: unverified for this year by its source
        let t = read_module(
            &mut elm,
            &mut p,
            &set.gates,
            set.module(0x701).unwrap(),
            &scope,
            None,
        );
        let v = values(&t[0].1);
        assert_eq!(find(v, "SIM_ATF").text(true), "179.6 °F (unverified)");
        assert_eq!(find(v, "SIM_LOCKUP").shown, Shown::State("on".into()));
        assert_eq!(find(v, "SIM_GEAR").shown, Shown::Number(3.0));
        // a local identifier (21) on 7E0, and `only` choosing one value
        let only = |v: &ValueDef| v.id == "SIM_ISC";
        let k = read_module(
            &mut elm,
            &mut p,
            &set.gates,
            set.module(0x7E0).unwrap(),
            &scope,
            Some(&only),
        );
        assert_eq!(
            values(&k[0].1),
            &[Reading {
                id: "SIM_ISC".into(),
                name: "idle speed control".into(),
                path: "Engine.Idle".into(),
                unit: "%".into(),
                decimals: None,
                shown: Shown::Number(30.0),
                unverified: false,
                at_limit: false,
                doubt: None,
            }]
        );
        // the refused request is dropped for the session
        let again = read_module(&mut elm, &mut p, &set.gates, engine, &scope, None);
        assert!(matches!(&again[2].1, Outcome::Skipped(w) if w.contains("refused this session")));
        // each gap between sends is checked in `every_send_is_at_least_the_gap_apart`
    }

    #[test]
    fn a_definition_on_the_broadcast_or_an_answer_id_sends_nothing() {
        use crate::sim::recording::Recorder;
        let profiles = crate::vehicles::builtin();
        let set = sim_set();
        for tx in ["0x7DF", "0x7E8", "0x708", "0x7B8"] {
            let m = module(tx, "");
            let gates = Gates::new(&profiles, &set.modules, "toyota");
            let (port, log) = Recorder::new(SimCar::new());
            let mut elm = Elm::connect(Box::new(port)).unwrap();
            log.lock().unwrap().clear();
            let o = read_request(
                &mut elm,
                &mut pacer(),
                &gates,
                &m,
                &m.requests[0],
                &Scope::default(),
            );
            assert!(
                matches!(&o, Outcome::Skipped(w) if w.starts_with("refused")),
                "{tx}: {o:?}"
            );
            assert!(
                sent(&log.lock().unwrap()).is_empty(),
                "{tx}: nothing was sent"
            );
        }
    }

    /// The (header, request) pairs sent, from a log of what went to the adapter.
    fn sent(log: &[String]) -> Vec<(u16, String)> {
        let (mut header, mut out) = (0x7DF, Vec::new());
        for l in log {
            let c = l.trim_end_matches('\r');
            if let Some(h) = c.strip_prefix("ATSH") {
                header = u16::from_str_radix(h, 16).unwrap();
            } else if !c.is_empty() && c.chars().all(|ch| ch.is_ascii_hexdigit()) {
                out.push((header, c.to_string()));
            }
        }
        out
    }

    /// A module file written for the gate tests (of kind "body" unless `extra` gives one).
    fn module(tx: &str, extra: &str) -> ModuleDef {
        let kind = if extra.contains("kind =") {
            ""
        } else {
            "kind = \"body\""
        };
        md::parse_module(
            &format!(
                "format = 1\n[module]\nname = \"test module\"\ntx = {tx}\n{kind}\n{extra}\n[[request]]\nservice = 0x22\nident = 0x1F21\n\
                 [[request.value]]\nid = \"X\"\nname = \"x\"\nbyte = 0\nbits = 8\n"
            ),
            "test",
        )
        .unwrap()
    }

    #[test]
    fn the_airbag_module_gets_no_data_request() {
        use crate::sim::recording::Recorder;
        let profiles = crate::vehicles::builtin();
        for (tx, extra) in [
            ("0x780", ""),
            ("0x7A0", "kind = \"airbag\""),
            ("0x7A0", "rx = 0x788"),
            ("0x7A1", ""),
        ] {
            let mut ms = vec![module(tx, extra)];
            if tx == "0x7A1" {
                ms[0].module.name = "occupant classification".into();
            }
            let gates = Gates::new(&profiles, &ms, "toyota");
            let refused = gate(&mut ms, &gates);
            assert_eq!(refused.len(), 1, "{tx} {extra}");
            assert_eq!(refused[0].1, "airbag module: identity only");
            assert!(
                ms[0].requests.is_empty(),
                "kept for its identity, without data requests"
            );
        }
        // and at send time, for a definition that never went through the loader
        let m = module("0x780", "");
        let gates = Gates::new(&profiles, std::slice::from_ref(&m), "toyota");
        let (port, log) = Recorder::new(SimCar::new());
        let mut elm = Elm::connect(Box::new(port)).unwrap();
        log.lock().unwrap().clear();
        let o = read_request(
            &mut elm,
            &mut pacer(),
            &gates,
            &m,
            &m.requests[0],
            &Scope::default(),
        );
        assert_eq!(o, Outcome::Skipped("airbag module: identity only".into()));
        assert!(sent(&log.lock().unwrap()).is_empty(), "nothing was sent");
    }

    /// ICA-100: a chassis or driver-assist module, by its kind, its name, or the vehicle profile's name for its address
    /// (the stricter of the file and the profile), gets nothing from a sweep unless its own file lists the sweep's
    /// identifiers, which are then the only ones; its own requests stay module data's to read, and any other module gets
    /// the whole sweep. With the make not known every profile's names count.
    #[test]
    fn chassis_and_driver_assist_modules_are_swept_only_by_what_their_file_lists() {
        let profiles = crate::vehicles::builtin();
        let range = || 0xDE00..=0xDEFF;
        for (tx, extra, name, words) in [
            ("0x7D4", "kind = \"radar\"", None, "\"radar\""),
            ("0x7D4", "kind = \"ADAS\"", None, "\"ADAS\""),
            ("0x7D4", "", Some("front camera"), "\"front camera\""),
            ("0x7D4", "", Some("EPS (steering)"), "steering"),
            ("0x7B0", "", None, "\"ABS / VSC / TRC (skid control)\""),
            ("0x7A1", "", None, "\"electric power steering\""),
        ] {
            let mut ms = vec![module(tx, extra)];
            if let Some(n) = name {
                ms[0].module.name = n.into();
            }
            let gates = Gates::new(&profiles, &ms, "toyota");
            let e = gates.sweep(&ms[0], 0x22, range()).unwrap_err();
            assert!(
                e.contains("chassis and driver-assist")
                    && e.contains(words)
                    && e.contains("22 DE00-DEFF"),
                "{tx} {extra}: {e}"
            );
            assert!(gates.chassis(&ms[0].module).is_some());
            // its own file's requests are listed, so module data reads them as before
            assert!(gate(&mut ms, &gates).is_empty(), "{tx} {extra}");
        }
        // the identifiers its file lists, and only those, in order, each once (a file may list one for several years)
        let mut abs = module("0x7B0", "");
        for ident in [0xDE05, 0xDE01, 0xDE05] {
            let mut r = abs.requests[0].clone();
            r.ident = ident;
            abs.requests.push(r);
        }
        let gates = Gates::new(&profiles, std::slice::from_ref(&abs), "toyota");
        assert_eq!(
            gates.sweep(&abs, 0x22, range()),
            Ok(Sweep::Listed(vec![0xDE01, 0xDE05]))
        );
        // not a chassis module: the whole sweep; an airbag module: still nothing
        let cluster = module("0x7C0", "");
        assert_eq!(gates.sweep(&cluster, 0x22, range()), Ok(Sweep::Whole));
        assert!(gates
            .sweep(&module("0x780", ""), 0x22, range())
            .unwrap_err()
            .contains("airbag"));
        // the vehicle's profile decides: on a Ford, 7B0 named nothing there is a body module by its file, and Ford's ABS
        // (760) and parking aid (736) are chassis and driver-assist modules
        let ford = |tx: &str| {
            let m = module(tx, "");
            let g = Gates::for_vehicle(&profiles, std::slice::from_ref(&m), "ford", Some("ford"));
            g.sweep(&m, 0x22, range())
        };
        assert_eq!(ford("0x7B0"), Ok(Sweep::Whole));
        assert!(ford("0x760").unwrap_err().contains("\"ABS\""));
        assert!(ford("0x736")
            .unwrap_err()
            .contains("driver-assist module (the ford profile"));
        // with the make not known, any profile naming the address a chassis module's counts
        let m = module("0x7B0", "");
        let g = Gates::for_vehicle(&profiles, std::slice::from_ref(&m), "ford", None);
        assert!(g.sweep(&m, 0x22, range()).is_err());
        assert_eq!(chassis_kind("instrument cluster (combination meter)"), None);
        assert_eq!(chassis_kind("air conditioning"), None);
        assert_eq!(chassis_kind("tire pressure"), None);
        // the abbreviations module names use for them, and words run together, count as their words do
        for (name, what) in [
            ("MDPS", "steering"),
            ("SCC (7D0)", "driver-assist"),
            ("ACC", "driver-assist"),
            ("SAS", "steering"),
            ("yaw rate sensor", "brake or stability control"),
            ("AVM", "driver-assist"),
            ("SPAS", "driver-assist"),
            ("EyeSight", "driver-assist"),
            ("PCS", "driver-assist"),
            ("FCW", "driver-assist"),
            ("AEB", "driver-assist"),
            ("LDW", "driver-assist"),
            ("RCTA", "driver-assist"),
            ("IPMA (image processing)", "driver-assist"),
            ("SCCM", "steering"),
            ("ParkAssist", "driver-assist"),
            ("FrontCamera", "driver-assist"),
            ("BlindSpot", "driver-assist"),
            ("ABSModule", "brake or stability control"),
            ("EPS2", "steering"),
        ] {
            assert_eq!(chassis_kind(name), Some(what), "{name}");
        }
        for name in [
            "BodyControl",
            "keyless access",
            "gateway (GWM)",
            "ACM (audio)",
            "HVAC",
            "main body",
        ] {
            assert_eq!(chassis_kind(name), None, "{name}");
        }
    }

    /// ICA-100: a set made for one make, used on a vehicle of another, still keeps a sweep off the address the vehicle's own
    /// profile names a chassis module, though the set's make names nothing there: a Ford set on the Toyota at 7B0 (the
    /// Toyota profile's ABS), and a Toyota set on a Ford at 760 (the Ford profile's ABS).
    #[test]
    fn a_set_for_another_make_keeps_the_vehicles_chassis_names() {
        let profiles = crate::vehicles::builtin();
        let range = || 0xDE00..=0xDEFF;
        for (tx, set_make, vehicle, named) in [
            (
                "0x7B0",
                "ford",
                "toyota",
                "the toyota profile names it \"ABS / VSC / TRC",
            ),
            (
                "0x760",
                "toyota",
                "ford",
                "the ford profile names it \"ABS\"",
            ),
        ] {
            let m = module(tx, "");
            let alone = Gates::for_vehicle(
                &profiles,
                std::slice::from_ref(&m),
                set_make,
                Some(set_make),
            );
            assert_eq!(
                alone.sweep(&m, 0x22, range()),
                Ok(Sweep::Whole),
                "{tx} on a {set_make}"
            );
            let g =
                Gates::for_vehicle(&profiles, std::slice::from_ref(&m), set_make, Some(vehicle));
            let e = g.sweep(&m, 0x22, range()).unwrap_err();
            assert!(
                e.contains(named),
                "{tx}, a {set_make} set on a {vehicle}: {e}"
            );
        }
    }

    /// ICA-101: module-data files of the key kinds load, and get no data request (identity only), as the airbag module;
    /// so does a module of an innocent kind at an address a vehicle profile gives a key kind, a 29-bit one included, and
    /// the as-built sweep sends such a module nothing.
    #[test]
    fn key_modules_get_no_data_request() {
        use crate::sim::recording::Recorder;
        let builtin = crate::vehicles::builtin();
        for (extra, why) in [
            (
                "kind = \"immobilizer\"",
                "immobilizer module: identity only",
            ),
            ("kind = \"smart-key\"", "smart-key module: identity only"),
            (
                "kind = \"certification\"",
                "certification module: identity only",
            ),
            (
                "kind = \"immobiliser ECU\"",
                "immobilizer module: identity only",
            ),
        ] {
            // read as a set's files, as the loader reads them
            let file = format!(
                "format = 1\n[module]\nname = \"m\"\ntx = 0x7D5\n{extra}\n[[request]]\nservice = 0x22\nident = 0x1F21\n\
                 [[request.value]]\nid = \"X\"\nname = \"x\"\nbyte = 0\nbits = 8\n"
            );
            let set = "format = 1\nname = \"keys\"\nmake = \"toyota\"\n[source]\nfrom = \"hand\"\n";
            let (info, mut ms, problems) = read_files(
                &[("set.toml".into(), set.into()), ("7D5.toml".into(), file)],
                "test",
            )
            .unwrap();
            assert!(problems.is_empty(), "{problems:?}");
            let gates = Gates::new(&builtin, &ms, &info.make);
            let refused = gate(&mut ms, &gates);
            assert_eq!(refused.len(), 1, "{extra}");
            assert_eq!(refused[0].1, why, "{extra}");
            assert!(ms[0].requests.is_empty(), "kept for its identity");
            assert_eq!(gates.identity_only(&ms[0].module).as_deref(), Some(why));
        }
        // by a profile's address, whatever the module's own file says
        let p = crate::vehicles::parse(
            "toyota",
            "a test",
            "name = \"t\"\n\
             [[module]]\ntx = 0x7D5\nname = \"module\"\nkind = \"smart-key\"\n\
             [[module]]\ntx = 0x18DA40F1\nname = \"module\"\nkind = \"certification\"\n\
             [[module]]\ntx = 0x750\nrx = 0x758\next = 0x5C\nname = \"module\"\nkind = \"immobilizer\"\n",
        )
        .unwrap();
        let profiles = [builtin.clone(), vec![p]].concat();
        let body = module("0x7D5", "");
        let wide = module("0x18DA40F1", "ids = \"can29\"");
        let behind = module("0x750", "rx = 0x758\next = 0x5C\ntester = 0x5C");
        let main_body = module("0x750", "rx = 0x758\next = 0x40\ntester = 0x40");
        let gates = Gates::new(
            &profiles,
            &[
                body.clone(),
                wide.clone(),
                behind.clone(),
                main_body.clone(),
            ],
            "toyota",
        );
        assert_eq!(
            gates.module_refused(&body).as_deref(),
            Some("smart-key module: identity only")
        );
        assert_eq!(
            gates.module_refused(&wide).as_deref(),
            Some("certification module: identity only"),
            "29-bit, matched whole"
        );
        assert_eq!(
            gates.module_refused(&behind).as_deref(),
            Some("immobilizer module: identity only")
        );
        assert_eq!(
            gates.module_refused(&main_body),
            None,
            "another module behind the same gateway is not fenced"
        );
        let (port, log) = Recorder::new(SimCar::new());
        let mut elm = Elm::connect(Box::new(port)).unwrap();
        log.lock().unwrap().clear();
        let o = read_request(
            &mut elm,
            &mut pacer(),
            &gates,
            &body,
            &body.requests[0],
            &Scope::default(),
        );
        assert_eq!(
            o,
            Outcome::Skipped("smart-key module: identity only".into())
        );
        let open = crate::fence::Fence::default();
        let e = crate::asbuilt::read(
            &mut elm,
            0x7D5,
            0x7DD,
            &profiles,
            Some("toyota"),
            None,
            &open,
        )
        .unwrap_err();
        assert!(e.contains("smart-key module: identity only"), "{e}");
        assert!(sent(&log.lock().unwrap()).is_empty(), "nothing was sent");
    }

    /// A key module that only a module-data file names (no profile does): the as-built sweep sends it nothing when the
    /// fence (as `fence::current` builds it, from the sets too) has it, and another set whose file names the same address
    /// innocently gets no data request there either.
    #[test]
    fn a_key_module_only_a_set_names_is_fenced_in_every_set_and_from_the_sweep() {
        use crate::sim::recording::Recorder;
        let profiles = crate::vehicles::builtin();
        let dir = crate::TestDir::new("moddata-keys");
        let request = "[[request]]\nservice = 0x22\nident = 0x1F21\n\
                       [[request.value]]\nid = \"X\"\nname = \"x\"\nbyte = 0\nbits = 8\n";
        for (set, kind) in [("keys", "smart-key"), ("body", "body")] {
            let d = dir.join(set);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(
                d.join("set.toml"),
                format!(
                    "format = 1\nname = \"{set}\"\nmake = \"toyota\"\n[source]\nfrom = \"hand\"\n"
                ),
            )
            .unwrap();
            std::fs::write(
                d.join("7D5.toml"),
                format!(
                    "format = 1\n[module]\nname = \"module\"\ntx = 0x7D5\nkind = \"{kind}\"\n{request}"
                ),
            )
            .unwrap();
        }
        // alone, the body set's file is a body module, and would be read
        let alone = load_set("body", Some(&dir), &profiles).unwrap();
        assert_eq!(alone.modules[0].requests.len(), 1);
        let (sets, problems) = load_all(Some(&dir), &profiles);
        assert!(problems.is_empty(), "{problems:?}");
        let body = sets.iter().find(|s| s.set.name == "body").unwrap();
        assert!(body.modules[0].requests.is_empty(), "{:?}", body.refused);
        assert!(
            body.refused
                .iter()
                .any(|(_, why)| why == "smart-key module: identity only"),
            "{:?}",
            body.refused
        );
        // and still on the vehicle (the gates rebuilt for its make)
        let on = body.on_vehicle(&profiles, Some("toyota"));
        assert_eq!(
            on.gates.module_refused(&on.modules[0]).as_deref(),
            Some("smart-key module: identity only")
        );
        // the as-built sweep: the fence from the sets has it, so nothing is sent
        let mut fence = crate::fence::Fence::default();
        for s in &sets {
            fence.add_modules(s.modules.iter().map(|m| &m.module));
        }
        let (port, log) = Recorder::new(SimCar::new());
        let mut elm = Elm::connect(Box::new(port)).unwrap();
        log.lock().unwrap().clear();
        let e = crate::asbuilt::read(
            &mut elm,
            0x7D5,
            0x7DD,
            &profiles,
            Some("toyota"),
            None,
            &fence,
        )
        .unwrap_err();
        assert!(e.contains("smart-key module: identity only"), "{e}");
        assert!(sent(&log.lock().unwrap()).is_empty(), "nothing was sent");
        // without it, the sweep would go (the simulated vehicle has no 7D5, so it is not answered)
        let open = crate::fence::Fence::default();
        let e = crate::asbuilt::read(
            &mut elm,
            0x7D5,
            0x7DD,
            &profiles,
            Some("toyota"),
            None,
            &open,
        )
        .unwrap_err();
        assert!(!e.contains("identity only"), "{e}");
        assert!(!sent(&log.lock().unwrap()).is_empty(), "DE00 was asked");
    }

    #[test]
    fn never_on_the_broadcast_or_an_answer_id() {
        let profiles = crate::vehicles::builtin();
        let set = sim_set();
        for (tx, why) in [
            ("0x7DF", "broadcast"),
            ("0x7E8", "answer ID"),
            ("0x708", "answer ID"),
            ("0x6F0", "not a module request ID"),
        ] {
            let m = module(tx, "");
            let mut all = set.modules.clone();
            all.push(m.clone());
            let gates = Gates::new(&profiles, &all, "toyota");
            let w = gates.module_refused(&m).unwrap_or_else(|| panic!("{tx}"));
            assert!(w.contains(why), "{tx}: {w}");
        }
        // 708 is refused because the set's engine module answers from it, even with no profile naming it
        let gates = Gates::new(&[], &set.modules, "");
        assert!(gates
            .module_refused(&module("0x708", ""))
            .unwrap()
            .contains("another module in this set"));
        assert!(gates
            .module_refused(&module("0x7A0", "rx = 0x7A0"))
            .unwrap()
            .contains("own request ID"));
        assert_eq!(gates.module_refused(&module("0x7A0", "")), None);
    }

    #[test]
    fn module_data_through_the_gateway() {
        // OBDb's Tacoma layout: the tire pressure module at 750 with address byte 2A, answering with 2A first
        let m = md::parse_module(
            "format = 1\n[module]\nname = \"tire pressure\"\ntx = 0x750\nrx = 0x758\next = 0x2A\ntester = 0x2A\nkind = \"tpms\"\n\
             [[request]]\nservice = 0x22\nident = 0x2021\n\
             [[request.value]]\nid = \"TID_1\"\nname = \"Tire 1 position\"\nbyte = 0\nbits = 8\n",
            "t",
        )
        .unwrap();
        assert!(reachable(&m).is_ok());
        let profiles = crate::vehicles::builtin();
        let gates = Gates::new(&profiles, std::slice::from_ref(&m), "toyota");
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        let o = read_request(
            &mut elm,
            &mut pacer(),
            &gates,
            &m,
            &m.requests[0],
            &Scope::default(),
        );
        let Outcome::Values(v) = o else {
            panic!("{o:?}")
        };
        assert_eq!(v[0].shown, Shown::Number(1.0));
        // normal addressing afterwards: the engine's own data still reads
        assert!(crate::uds::module_dtcs(&mut elm, 0x7E0, 0x7E8)
            .unwrap()
            .is_ok());
    }

    /// ICA-106: a set that reads the VIN (22 F190) or a module's serial number (22 F18C), as one imported before captures
    /// left them out may, has those reads refused at load and at send: `module_data` would hand them whole to a model.
    #[test]
    fn the_vin_and_serial_numbers_are_never_read_as_module_data() {
        let profiles = crate::vehicles::builtin();
        let mut m = module("0x7E0", "kind = \"engine\"");
        let first = m.requests[0].clone();
        for (ident, what) in [(0xF190, "the VIN"), (0xF18C, "the module's serial number")] {
            let mut r = first.clone();
            r.ident = ident;
            m.requests.push(r);
            let gates = Gates::new(&profiles, std::slice::from_ref(&m), "toyota");
            let why = gates
                .request_refused(&m, m.requests.last().unwrap())
                .unwrap();
            assert!(
                why.starts_with(&format!("22 {ident:04X} is {what}: identity")),
                "{why}"
            );
            // at send: the simulated engine answers 22 F190 with its VIN, and is not asked
            let o = read_request(
                &mut Elm::connect(Box::new(SimCar::new())).unwrap(),
                &mut pacer(),
                &gates,
                &m,
                m.requests.last().unwrap(),
                &Scope::default(),
            );
            assert_eq!(o, Outcome::Skipped(why));
        }
        // at load: taken out, listed with why; the module's own data stays
        let gates = Gates::new(&profiles, std::slice::from_ref(&m), "toyota");
        let mut ms = vec![m];
        let refused = gate(&mut ms, &gates);
        assert_eq!(refused.len(), 2, "{refused:?}");
        assert!(refused.iter().all(|(_, y)| y.contains("identity")));
        assert_eq!(ms[0].requests.len(), 1);
        assert_eq!(ms[0].requests[0].ident, 0x1F21);
    }

    #[test]
    fn only_reading_services_and_reachable_modules() {
        let gates = Gates::new(&[], &[], "");
        let mut m = module("0x7A0", "");
        m.requests[0].service = 0x2E;
        assert!(gates
            .request_refused(&m, &m.requests[0])
            .unwrap()
            .contains("not a data read"));
        m.requests[0].service = 0x1A;
        m.requests[0].ident = 0x80;
        assert!(gates
            .request_refused(&m, &m.requests[0])
            .unwrap()
            .contains("identity only"));
        for (extra, why) in [
            ("ext = 0x40\ntester = 0xF1", "another address byte"),
            ("bus = \"ms-can\"", "second CAN bus"),
            ("ids = \"kline\"", "K-line"),
        ] {
            let m = module("0x750", extra);
            assert!(reachable(&m).unwrap_err().contains(why), "{extra}");
            let o = read_request(
                &mut Elm::connect(Box::new(SimCar::new())).unwrap(),
                &mut pacer(),
                &gates,
                &m,
                &m.requests[0],
                &Scope::default(),
            );
            assert!(
                matches!(&o, Outcome::Skipped(w) if w.starts_with("not reachable yet")),
                "{o:?}"
            );
        }
        let can29 = md::parse_module(
            "format = 1\n[module]\nname = \"x\"\ntx = 0x18DA10F1\nrx = 0x18DAF110\nids = \"can29\"\n",
            "t",
        )
        .unwrap();
        assert!(reachable(&can29).is_ok(), "since ICA-304");
    }

    #[test]
    fn pacing_with_a_fake_clock() {
        let mut p = pacer();
        let k = ((0x700, None), 0x22, 0x1F01);
        let start = fake_now();
        p.before(k, Some(1.0)).unwrap();
        p.after(k, &Outcome::Values(vec![]));
        // another request right away waits out the gap
        p.before(((0x700, None), 0x22, 0x1F02), None).unwrap();
        assert_eq!(fake_now() - start, MIN_GAP);
        // the first is not due again until its `every` has passed
        assert_eq!(p.before(k, Some(1.0)), Err(Outcome::NotDue));
        advance(Duration::from_secs(1));
        assert!(p.before(k, Some(1.0)).is_ok());
        // an `every` shorter than 0.25 s is held to 0.25 s
        let fast = ((0x700, None), 0x22, 0x1F09);
        p.before(fast, Some(0.01)).unwrap();
        advance(Duration::from_millis(100));
        assert_eq!(p.before(fast, Some(0.01)), Err(Outcome::NotDue));
        // busy: the module's gap doubles, up to 2 s
        let busy = ((0x701, None), 0x22, 0x1F11);
        for _ in 0..8 {
            p.after(busy, &Outcome::Refused(0x21));
        }
        assert_eq!(p.slow[&(0x701, None)].0, MAX_SLOW);
        advance(Duration::from_secs(5));
        p.before(busy, None).unwrap();
        let t0 = fake_now();
        p.before(busy, None).unwrap();
        assert_eq!(fake_now() - t0, MAX_SLOW);
        for _ in 0..10 {
            p.after(busy, &Outcome::Values(vec![]));
        }
        assert_eq!(
            p.slow[&(0x701, None)].0,
            MAX_SLOW / 2,
            "halved after 10 clean answers"
        );
        // refused as not there: dropped for the session
        let gone = ((0x700, None), 0x22, 0x1F03);
        p.after(gone, &Outcome::Refused(0x31));
        assert!(
            matches!(p.before(gone, None), Err(Outcome::Skipped(w)) if w.contains("refused this session"))
        );
        // three silent answers: the module is dropped
        for _ in 0..3 {
            p.after(((0x7C4, None), 0x22, 1), &Outcome::Silent);
        }
        assert!(
            matches!(p.before(((0x7C4, None), 0x22, 2), None), Err(Outcome::Skipped(w)) if w.contains("stopped answering"))
        );
        // the gap can be raised, never lowered
        assert_eq!(pacer().with_gap(Duration::from_millis(10)).gap(), MIN_GAP);
        assert_eq!(
            pacer().with_gap(Duration::from_millis(200)).gap(),
            Duration::from_millis(200)
        );
        // stopping (Ctrl+C, a recording) sends nothing
        fn stop() -> Option<String> {
            Some("a recording owns the adapter".into())
        }
        let mut s = Pacer::new(fake_now, fake_sleep, stop);
        assert!(matches!(s.before(k, None), Err(Outcome::Skipped(w)) if w.contains("recording")));
        assert_eq!(s.sent, 0);
    }

    /// The modules behind one gateway share its request ID and are told apart by their address bytes: one that is not
    /// there (three reads unanswered), one that is busy and one that refuses an identifier leave the others as they
    /// were. Read through the simulated gateway, the tire pressure module's value is read though the main body module
    /// refused the same identifier for the session.
    #[test]
    fn the_modules_behind_one_gateway_are_paced_apart() {
        let mut p = pacer();
        let (body, tires, absent) = (
            (0x750, Some(0x40)),
            (0x750, Some(0x2A)),
            (0x750, Some(0x99)),
        );
        for _ in 0..3 {
            p.after((absent, 0x22, 0x2021), &Outcome::Silent);
        }
        assert!(
            matches!(p.before((absent, 0x22, 0x2021), None), Err(Outcome::Skipped(w)) if w == "750.99 stopped answering (ignition off?)")
        );
        p.after((body, 0x22, 0x2021), &Outcome::Refused(0x31));
        p.after((body, 0x22, 0x2022), &Outcome::Refused(0x21));
        assert!(
            matches!(p.before((body, 0x22, 0x2021), None), Err(Outcome::Skipped(w)) if w.contains("refused this session"))
        );
        assert!(
            p.would_wait((body, 0x22, 0x2022)) > p.gap(),
            "the busy one is slowed"
        );
        advance(Duration::from_secs(1));
        assert_eq!(p.would_wait((tires, 0x22, 0x2021)), Duration::ZERO);
        assert!(p.before((tires, 0x22, 0x2021), None).is_ok());
        // a module in front of the gateway with the same number as an address byte is another module again
        assert!(p.before(((0x750, None), 0x22, 0x2021), None).is_ok());
        // through the gateway: the same identifier asked of both, with one pacer
        let file = |name: &str, ext: u8| {
            md::parse_module(
                &format!(
                    "format = 1\n[module]\nname = \"{name}\"\ntx = 0x750\nrx = 0x758\next = 0x{ext:02X}\n\
                     tester = 0x{ext:02X}\nkind = \"body\"\n[[request]]\nservice = 0x22\nident = 0x2021\n\
                     [[request.value]]\nid = \"X\"\nname = \"x\"\nbyte = 0\nbits = 8\n"
                ),
                "t",
            )
            .unwrap()
        };
        let (body, tires) = (file("main body", 0x40), file("tire pressure", 0x2A));
        let profiles = crate::vehicles::builtin();
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        let mut p = pacer();
        let mut read = |m: &ModuleDef| {
            let gates = Gates::new(&profiles, std::slice::from_ref(m), "toyota");
            read_request(
                &mut elm,
                &mut p,
                &gates,
                m,
                &m.requests[0],
                &Scope::default(),
            )
        };
        assert_eq!(
            read(&body),
            Outcome::Refused(0x31),
            "the main body module has no 22 2021"
        );
        assert!(matches!(read(&body), Outcome::Skipped(w) if w.contains("refused this session")));
        assert!(matches!(read(&tires), Outcome::Values(v) if v.len() == 1));
    }

    /// A link that answers from a script: each request takes the next window. It notes where each went, and never takes a
    /// broadcast.
    struct Script(Vec<Vec<crate::elm::Answer>>, usize);
    impl Link for Script {
        fn request(&mut self, _: &[u8]) -> Result<Vec<crate::elm::Answer>, crate::elm::ObdError> {
            unreachable!()
        }
        fn request_to(
            &mut self,
            _: u32,
            _: u32,
            _: &[u8],
        ) -> Result<Vec<crate::elm::Answer>, crate::elm::ObdError> {
            self.1 += 1;
            Ok(self.0.get(self.1 - 1).cloned().unwrap_or_default())
        }
        fn protocol(&self) -> crate::elm::Protocol {
            crate::elm::Protocol::Can11At500
        }
        fn adapter(&self) -> String {
            "script".into()
        }
        fn voltage(&mut self) -> Option<f64> {
            None
        }
    }

    #[test]
    fn a_late_answer_to_another_identifier_is_not_taken() {
        let a = |d: &[u8]| crate::elm::Answer {
            from: "708".into(),
            data: d.to_vec(),
        };
        // the window holds a late answer to 1F01 and then the right one
        let mut l = Script(
            vec![vec![a(&[0x62, 0x1F, 0x01, 9]), a(&[0x62, 0x1F, 0x02, 7])]],
            0,
        );
        assert_eq!(
            uds::read_data(&mut l, 0x700, 0x708, 0x22, 0x1F02).unwrap(),
            DataAnswer::Data(vec![7])
        );
        // only the late one: asked once more, and the second window has the right answer
        let mut l = Script(
            vec![
                vec![a(&[0x62, 0x1F, 0x01, 9])],
                vec![a(&[0x62, 0x1F, 0x02, 7])],
            ],
            0,
        );
        assert_eq!(
            uds::read_data(&mut l, 0x700, 0x708, 0x22, 0x1F02).unwrap(),
            DataAnswer::Data(vec![7])
        );
        assert_eq!(l.1, 2);
        // and the second window is paced: it waits RESEND_WAIT (on the pacer's clock), at least the least gap
        assert!(uds::RESEND_WAIT >= MIN_GAP);
        let mut l = Script(
            vec![
                vec![a(&[0x62, 0x1F, 0x01, 9])],
                vec![a(&[0x62, 0x1F, 0x02, 7])],
            ],
            0,
        );
        let before = NAPS.with(|n| n.get());
        assert_eq!(
            uds::read_data_with(&mut l, 0x700, 0x708, 0x22, 0x1F02, &mut fake_sleep).unwrap(),
            DataAnswer::Data(vec![7])
        );
        assert_eq!(NAPS.with(|n| n.get()) - before, uds::RESEND_WAIT);
        // late twice: silent, never the wrong bytes
        let mut l = Script(
            vec![
                vec![a(&[0x62, 0x1F, 0x01, 9])],
                vec![a(&[0x62, 0x1F, 0x01, 9])],
            ],
            0,
        );
        assert_eq!(
            uds::read_data(&mut l, 0x700, 0x708, 0x22, 0x1F02).unwrap(),
            DataAnswer::Silent
        );
        // refusals; and the bytes Icarus builds are only reads
        let mut l = Script(vec![vec![a(&[0x7F, 0x22, 0x31])]], 0);
        assert_eq!(
            uds::read_data(&mut l, 0x700, 0x708, 0x22, 0x1F02).unwrap(),
            DataAnswer::Refused(0x31)
        );
        assert!(uds::read_data(&mut l, 0x700, 0x708, 0x2E, 0x1F02).is_err());
        assert!(uds::read_data(&mut l, 0x700, 0x708, 0x21, 0x1F02).is_err());
        // a short answer
        let set = sim_set();
        let r = &set.module(0x700).unwrap().requests[0];
        assert_eq!(decode_all(r, &[1, 2, 3], None), Outcome::Short(3));
    }

    /// Replacing a set loses nothing of mine: a module file with a slip in it, the copies kept before, and all of a set whose
    /// set.toml has one, stay beside what is written; a whole set is replaced as it always was.
    #[test]
    fn a_replaced_set_keeps_what_cannot_be_read() {
        let root = crate::TestDir::new("set-replaced");
        let set = |modules: &[&str]| {
            Imported {
            set: Some(
                md::parse_set("format = 1\nname = \"found\"\n[source]\nfrom = \"hand\"\n").unwrap(),
            ),
            modules: modules
                .iter()
                .map(|tx| {
                    let t = format!(
                        "format = 1\n[module]\nname = \"M\"\ntx = 0x{tx}\n[[request]]\nservice = 0x22\nident = 1\n\
                         [[request.value]]\nid = \"X\"\nname = \"X\"\nbyte = 0\nbits = 8\n"
                    );
                    md::parse_module(&t, tx).unwrap()
                })
                .collect(),
            ..Default::default()
        }
        };
        let names = |dir: &Path| {
            let mut v: Vec<String> = std::fs::read_dir(dir)
                .unwrap()
                .map(|f| f.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            v.sort();
            v
        };
        let (dir, copies) = write_set(&root, &set(&["7E0", "7C0"]), false).unwrap();
        assert!(copies.is_empty());
        let (_, copies) = write_set(&root, &set(&["7E0"]), true).unwrap();
        assert!(copies.is_empty());
        assert_eq!(names(&dir), ["7E0.toml", "set.toml"]);
        // a slip in the module's file, twice
        for n in ["7E0.toml.before-1", "7E0.toml.before-2"] {
            std::fs::write(dir.join("7E0.toml"), format!("[module # {n}")).unwrap();
            let (_, copies) = write_set(&root, &set(&["7E0"]), true).unwrap();
            assert_eq!(copies, [dir.join(n)]);
        }
        for n in ["7E0.toml.before-1", "7E0.toml.before-2"] {
            let kept = std::fs::read_to_string(dir.join(n)).unwrap();
            assert_eq!(kept, format!("[module # {n}"));
        }
        assert_eq!(read_dir(&dir).unwrap().1.len(), 1);
        // one in set.toml: Icarus knows none of its files as the set's, so all of them stay
        std::fs::write(dir.join("set.toml"), "name = found").unwrap();
        let (_, copies) = write_set(&root, &set(&["7C0"]), true).unwrap();
        assert_eq!(
            copies,
            [dir.join("7E0.toml.before-3"), dir.join("set.toml.before-1")]
        );
        assert_eq!(
            names(&dir),
            [
                "7C0.toml",
                "7E0.toml.before-1",
                "7E0.toml.before-2",
                "7E0.toml.before-3",
                "set.toml",
                "set.toml.before-1"
            ]
        );
    }

    #[test]
    fn sets_match_the_vehicle_and_the_simulation_keeps_its_own() {
        let dir = crate::TestDir::new("moddata");
        let profiles = crate::vehicles::builtin();
        let imp = Imported {
            set: Some(SetInfo {
                format: 1,
                name: "toy-truck".into(),
                make: "toyota".into(),
                models: vec!["Truck".into()],
                years: vec![[2016, 2023]],
                source: md::Source {
                    from: "hand".into(),
                    ..Default::default()
                },
            }),
            modules: vec![module("0x7A0", ""), module("0x780", "")],
            ..Default::default()
        };
        let mut gated = imp.clone();
        gate_imported(&mut gated, &profiles);
        assert!(gated
            .left_out
            .iter()
            .any(|(w, why)| w.starts_with("780") && why.contains("airbag")));
        write_set(&dir, &gated, false).unwrap();
        assert!(write_set(&dir, &gated, false)
            .unwrap_err()
            .contains("--replace"));
        write_set(&dir, &gated, true).unwrap();
        let (sets, problems) = load_all(Some(&dir), &profiles);
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(sets.len(), 2, "the user's set and the built-in one");
        let names = |v: Vec<&Loaded>| v.iter().map(|s| s.set.name.clone()).collect::<Vec<_>>();
        assert_eq!(
            names(sets_for(
                &sets,
                Some("toyota"),
                Some(2017),
                Some("2017 Toyota Truck"),
                Some("X")
            )),
            vec!["toy-truck"]
        );
        // a make-wide set (no models) is for a model without its own, or not known; the model's own set comes first
        let wide = || {
            let mut all = load_all(Some(&dir), &profiles).0;
            for s in &mut all {
                if s.set.name == "toy-truck" {
                    s.set.name = "toy-all".into();
                    s.set.models.clear();
                }
            }
            all.extend(load_all(Some(&dir), &profiles).0);
            all
        };
        let all = wide();
        let fit = |model| names(sets_for(&all, Some("toyota"), Some(2017), model, Some("X")));
        assert_eq!(fit(Some("Truck")), vec!["toy-truck"]);
        assert_eq!(fit(Some("Car")), vec!["toy-all"]);
        assert_eq!(fit(None), vec!["toy-all"]);
        assert!(sets_for(&sets, Some("toyota"), Some(2030), None, None).is_empty());
        assert!(sets_for(
            &sets,
            Some("toyota"),
            Some(2017),
            Some("2017 Toyota Car"),
            None
        )
        .is_empty());
        assert!(sets_for(&sets, Some("subaru"), Some(2017), Some("Truck"), None).is_empty());
        // nothing guessed: the model, the year or the make unknown fits no set that names one
        assert!(
            sets_for(&sets, Some("toyota"), Some(2017), None, Some("X")).is_empty(),
            "the model unknown: a Tacoma's set is not put on a Prius"
        );
        assert!(
            sets_for(&sets, Some("toyota"), None, Some("Truck"), None).is_empty(),
            "the year unknown"
        );
        assert!(
            sets_for(&sets, None, Some(2017), Some("Truck"), None).is_empty(),
            "the make unknown"
        );
        // and an unread VIN never gets the simulated vehicle's set
        assert!(sets_for(&sets, Some("toyota"), Some(2025), None, None).is_empty());
        assert_eq!(
            names(sets_for(
                &sets,
                Some("toyota"),
                Some(2025),
                None,
                Some(crate::sim::VIN)
            )),
            vec!["sim"]
        );
        // a hand-edited file that names a write is refused when the set is read, and named
        std::fs::write(dir.join("toy-truck/7A0.toml"), "format = 1\n[module]\nname = \"x\"\ntx = 0x7A0\n[[request]]\nservice = 0x2E\nident = 1\n").unwrap();
        let s = load_set("toy-truck", Some(&dir), &profiles).unwrap();
        assert!(s
            .refused
            .iter()
            .any(|(w, why)| w.ends_with("7A0.toml") && why.contains("not one Icarus reads with")));
    }

    #[test]
    fn a_model_fits_by_its_whole_phrase() {
        for model in ["F-150", "2017 Ford F-150 XLT", "f150", "F 150 Raptor"] {
            assert!(model_fits("F 150", model), "{model}");
        }
        for model in ["Focus", "Fusion", "F-250", "Fiesta", "F-1500", "150", ""] {
            assert!(!model_fits("F 150", model), "{model}");
        }
        assert!(model_fits("Tacoma", "2017 Toyota Tacoma TRD"));
        assert!(!model_fits("Tacoma", "Prius"));
        assert!(!model_fits("", "Prius"), "an empty phrase fits nothing");
        assert!(model_fits("Range Rover", "Land Rover Range Rover Sport"));
        assert!(!model_fits("Range Rover", "Range-Sport Rover"));
    }

    #[test]
    fn the_simulated_set_is_never_used_on_another_vehicle() {
        assert_eq!(set_refused(SIM_SET, Some(crate::sim::VIN)), None);
        assert!(set_refused(SIM_SET, Some("JTEXAMPLE00000000"))
            .unwrap()
            .contains("never sent to another vehicle"));
        assert!(set_refused(SIM_SET, None)
            .unwrap()
            .contains("VIN could not be read"));
        assert_eq!(set_refused("toy-truck", None), None);
        // an unread VIN's state is not the simulation's file, nor kept anywhere another vehicle would read it
        assert_eq!(state_path(None).unwrap(), None);
    }

    /// ICA-269: a module behind a gateway that nothing names could be a key module (Toyota keeps the smart key behind 750,
    /// with the doors and the tire pressures), so on every make it gets its identity read and no data request. A kind, a
    /// name of its own or the make's profile naming its address byte lets it be read, and a module on a request ID of its
    /// own is read as before.
    #[test]
    fn a_module_behind_a_gateway_that_nothing_names_gets_no_data_request() {
        let profiles = crate::vehicles::builtin();
        let behind = |ext: u8, name: &str, kind: &str| {
            let mut m = module(
                "0x750",
                &format!("rx = 0x758\next = 0x{ext:02X}\ntester = 0x{ext:02X}"),
            );
            m.module.kind = kind.into();
            m.module.name = name.into();
            m
        };
        let toyota = |m: &ModuleDef| Gates::new(&profiles, std::slice::from_ref(m), "toyota");
        for (ext, name) in [
            (0xB5, "module (750.B5)"),
            (0xAD, " Module (750.AD) "),
            (0xB5, "750.B5"),
            (0xB5, "module"),
            (0xB5, ""),
        ] {
            let m = behind(ext, name, "");
            let why = toyota(&m)
                .module_refused(&m)
                .unwrap_or_else(|| panic!("{name:?}"));
            assert!(
                why.contains(&format!("750.{ext:02X}")) && why.contains("could be a key module"),
                "{name:?}: {why}"
            );
        }
        for m in [
            behind(0xB5, "module (750.B5)", "body"),
            behind(0x42, "blind spot monitor", ""),
            behind(0x42, "ACC", ""),
            // the Toyota profile names the main body there
            behind(0x40, "module (750.40)", ""),
        ] {
            assert_eq!(toyota(&m).module_refused(&m), None, "{:?}", m.module);
        }
        // the profile's name counts only on a vehicle of that make
        let body = behind(0x40, "module (750.40)", "");
        for make in [None, Some("subaru")] {
            let set = std::slice::from_ref(&body);
            let gates = Gates::for_vehicle(&profiles, set, "toyota", make);
            assert!(gates.module_refused(&body).is_some(), "{make:?}");
        }
        // what a public list says of one is told, and opens nothing (ICA-292)
        let radar = behind(0x0F, "module (750.0F)", "");
        let why = toyota(&radar).module_refused(&radar).unwrap();
        assert!(
            why.contains("could be a key module") && why.contains("listed as front radar"),
            "{why}"
        );
        for make in [None, Some("subaru")] {
            let set = std::slice::from_ref(&radar);
            let why = Gates::for_vehicle(&profiles, set, "toyota", make)
                .module_refused(&radar)
                .unwrap();
            assert!(!why.contains("listed as"), "{make:?}: {why}");
        }
        // a kind that says a key module fences it as one
        let power = behind(0xE9, "module (750.E9)", "power-source");
        assert_eq!(
            toyota(&power).module_refused(&power).as_deref(),
            Some("power-source module: identity only")
        );
        // a request ID of its own: as before
        let mut own = module("0x7B4", "");
        own.module.kind.clear();
        own.module.name = "module (7B4)".into();
        assert_eq!(toyota(&own).module_refused(&own), None);
    }

    /// ICA-269: an import keeps what it found on a module behind a gateway that nothing names, so the reads are not lost;
    /// the set refuses them each time it is loaded, and giving the module's file a kind is all it takes to read them.
    #[test]
    fn an_import_keeps_the_reads_of_an_unnamed_module_and_the_set_refuses_them_until_it_is_named() {
        let profiles = crate::vehicles::builtin();
        let set = "format = 1\nname = \"t\"\nmake = \"toyota\"\n[source]\nfrom = \"hand\"\n";
        let file = |kind: &str| {
            format!(
                "format = 1\n[module]\nname = \"module (750.52)\"\ntx = 0x750\nrx = 0x758\next = 0x52\n{kind}\
                 [[request]]\nservice = 0x21\nident = 0xE1\n\
                 [[request.value]]\nid = \"X\"\nname = \"x\"\nbyte = 0\nbits = 8\n"
            )
        };
        let mut imp = Imported {
            set: Some(md::parse_set(set).unwrap()),
            modules: vec![md::parse_module(&file(""), "750.52.toml").unwrap()],
            ..Default::default()
        };
        gate_imported(&mut imp, &profiles);
        assert!(imp.left_out.is_empty(), "{:?}", imp.left_out);
        assert_eq!(imp.modules[0].requests.len(), 1, "kept in its file");
        let load = |kind: &str| {
            let files = [
                ("set.toml".to_string(), set.to_string()),
                ("750.52.toml".to_string(), file(kind)),
            ];
            load_files(&files, "a test", &profiles)
                .unwrap()
                .on_vehicle(&profiles, Some("toyota"))
        };
        let unnamed = load("");
        assert!(unnamed.modules[0].requests.is_empty());
        assert!(
            unnamed
                .refused
                .iter()
                .any(|(what, why)| what.contains("750.52") && why.contains("could be a key module")),
            "{:?}",
            unnamed.refused
        );
        assert_eq!(load("kind = \"body\"\n").modules[0].requests.len(), 1);
        assert!(load("kind = \"smart-key\"\n").modules[0]
            .requests
            .is_empty());
    }

    #[test]
    fn a_module_of_unknown_kind_gets_nothing_where_the_profile_names_no_airbag_module() {
        let profiles = crate::vehicles::builtin();
        let mut unknown = module("0x7A2", "");
        unknown.module.kind.clear();
        unknown.module.name = "module (7A2)".into();
        // GM's profile names no airbag module: a module that is only an address could be it; nor does Nissan's (752 is
        // fenced by ID, not named in its profile: one Leaf-only source does not lift the caution); Honda's names only a
        // 29-bit one, so an 11-bit module could still be it (ICA-108)
        for make in [
            "gm",
            "honda",
            "nissan",
            "stellantis",
            "bmw",
            "",
            "nosuchmake",
        ] {
            let gates = Gates::new(&profiles, std::slice::from_ref(&unknown), make);
            let why = gates
                .module_refused(&unknown)
                .unwrap_or_else(|| panic!("{make}"));
            assert!(why.contains("could be the airbag module"), "{make}: {why}");
        }
        let honda = Gates::new(&profiles, std::slice::from_ref(&unknown), "honda");
        assert!(
            honda
                .module_refused(&unknown)
                .unwrap()
                .contains("the honda profile names no airbag module on 11-bit CAN"),
            "Honda's 29-bit airbag entry leaves its 11-bit modules under the caution"
        );
        // with a kind, or named by the profile (GM's 7E0 engine), or on a make whose profile knows its airbag module
        let gates = Gates::new(&profiles, std::slice::from_ref(&unknown), "gm");
        assert_eq!(
            gates.module_refused(&module("0x7A2", "")),
            None,
            "kind = body"
        );
        let mut engine = unknown.clone();
        engine.module.tx = 0x7E0;
        assert_eq!(gates.module_refused(&engine), None);
        let gates = Gates::new(&profiles, std::slice::from_ref(&unknown), "toyota");
        assert_eq!(gates.module_refused(&unknown), None);
        // an acronym in the name is enough, whatever the make
        let mut sdm = unknown.clone();
        sdm.module.name = "SDM".into();
        assert_eq!(
            gates.module_refused(&sdm).as_deref(),
            Some("airbag module: identity only")
        );
        // and at load: the requests come out, listed
        let mut ms = vec![unknown];
        let gates = Gates::new(&profiles, &ms, "gm");
        let refused = gate(&mut ms, &gates);
        assert!(
            ms[0].requests.is_empty() && refused.len() == 1,
            "{refused:?}"
        );
    }

    /// ICA-223: GM's airbag module (247) and its theft-deterrent module (242) are fenced whatever a file says they are, and
    /// BMW's module 47, whose answers share 647, is not.
    #[test]
    fn gms_airbag_and_theft_modules_are_fenced_by_address() {
        let profiles = crate::vehicles::builtin();
        let why = |make: Option<&str>, tx: u32| {
            let m = module(
                &format!("0x{tx:03X}"),
                &format!("rx = 0x{:03X}\nkind = \"body\"", tx + 0x400),
            );
            Gates::for_vehicle(&profiles, std::slice::from_ref(&m), "gm", make).module_refused(&m)
        };
        let airbag = Some("airbag module: identity only".to_string());
        assert_eq!(why(Some("gm"), 0x247), airbag);
        assert_eq!(why(None, 0x247), airbag);
        assert_eq!(
            why(Some("gm"), 0x242).as_deref(),
            Some("immobilizer module: identity only")
        );
        assert_eq!(why(Some("gm"), 0x243), None);
        for make in [Some("gm"), None] {
            assert_eq!(
                Gates::write_caution(&profiles, make, 0x247, 0x647),
                Some(Caution::Airbag)
            );
        }
        // one nothing names keeps the caution: newer cars have the airbag module elsewhere
        assert!(matches!(
            Gates::write_caution(&profiles, Some("gm"), 0x24A, 0x64A),
            Some(Caution::Unknown(_))
        ));
        let mut bmw = module("0x6F1", "rx = 0x647\next = 0x47\ntester = 0xF1");
        bmw.module.kind = "body".into();
        let gates = Gates::new(&profiles, std::slice::from_ref(&bmw), "bmw");
        assert_eq!(gates.module_refused(&bmw), None);
    }

    /// ICA-294: 744 is the airbag module on Dodge and Peugeot and another module on other makes (`actuator::SHARED_CAN`).
    #[test]
    fn the_airbag_module_at_a_shared_id_is_fenced_on_its_makes_and_where_the_make_is_not_known() {
        let profiles = crate::vehicles::builtin();
        // with a kind, so only the airbag fence can refuse it
        let at_744 = |rx: &str| module("0x744", &format!("rx = {rx}\nkind = \"body\""));
        let why = |set: &str, vehicle: Option<&str>, rx: &str| {
            let m = at_744(rx);
            Gates::for_vehicle(&profiles, std::slice::from_ref(&m), set, vehicle).module_refused(&m)
        };
        let fenced = Some("airbag module: identity only".to_string());
        for (set, vehicle, rx) in [
            ("stellantis", Some("stellantis"), "0x4C4"),
            ("stellantis", Some("stellantis"), "0x7AE"), // whatever answer ID a file gives
            ("peugeot-citroen", Some("peugeot-citroen"), "0x644"),
            ("vw-audi", Some("stellantis"), "0x7AE"), // another make's set on a Dodge
            ("stellantis", Some("vw-audi"), "0x7AE"),
            ("vw-audi", None, "0x7AE"), // the vehicle's make not known
            ("", None, "0x7AE"),
            ("vw-audi", Some("vw-audi"), "0x4C4"), // its answer ID, on any make
        ] {
            assert_eq!(why(set, vehicle, rx), fenced, "{set} on {vehicle:?}, {rx}");
        }
        for (make, rx) in [
            ("vw-audi", "0x7AE"),
            ("nissan", "0x764"),
            ("hyundai-kia", "0x74C"),
        ] {
            assert_eq!(why(make, Some(make), rx), None, "{make}");
        }
        for make in [Some("stellantis"), Some("peugeot-citroen"), None] {
            assert_eq!(
                Gates::write_caution(&profiles, make, 0x744, 0x74C),
                Some(Caution::Airbag),
                "{make:?}"
            );
        }
        assert_eq!(
            Gates::write_caution(&profiles, Some("stellantis"), 0x18DA_C0F1, 0x18DA_F1C0),
            Some(Caution::Airbag)
        );
    }

    /// ICA-294: ISO 15765-4 gives 7E0-7E7 to the OBD-II computers on every make, so the reads a file lists need no name in a
    /// profile; a sweep and a write still do.
    #[test]
    fn the_obd_ii_computers_take_listed_reads_on_every_known_make() {
        let profiles = crate::vehicles::builtin();
        for make in profiles.iter().map(|p| p.id.as_str()).chain([""]) {
            for tx in 0x7E0..=0x7E7 {
                let mut m = module(&format!("0x{tx:03X}"), "");
                m.module.kind.clear();
                m.module.name = format!("module ({tx:03X})");
                let gates = Gates::new(&profiles, std::slice::from_ref(&m), make);
                let refused = gates.module_refused(&m).is_some();
                assert_eq!(refused, make.is_empty(), "{make} {tx:03X}");
                let unknown = Gates::for_vehicle(&profiles, std::slice::from_ref(&m), make, None);
                assert!(unknown.module_refused(&m).is_some(), "{make} {tx:03X}");
                let named = gates.unknown_kind(&m.module).is_none();
                assert_eq!(
                    gates.sweep(&m, 0x22, 0..=0xFFFF).is_ok(),
                    named,
                    "{make} {tx:03X}"
                );
                let make = (!make.is_empty()).then_some(make);
                let write = Gates::write_caution(&profiles, make, tx, tx + 8);
                assert_eq!(write.is_none(), named, "{make:?} {tx:03X}");
                // a file that calls it the airbag module is believed
                m.module.name = "SRS".into();
                assert!(gates.module_refused(&m).is_some(), "{make:?} {tx:03X}");
            }
        }
    }

    /// ICA-294: Peugeot's modules below 700 are read where its own profile names them, and never written to; the body
    /// computer with the immobilizer (752) and anything unnamed stay closed, as does 6A8 on another make.
    #[test]
    fn modules_below_700_are_read_only_where_the_makes_profile_names_them() {
        let profiles = crate::vehicles::builtin();
        let why = |make: &str, tx: &str, rx: &str| {
            let mut m = module(tx, &format!("rx = {rx}"));
            m.module.kind.clear();
            m.module.name = "module".into();
            Gates::for_vehicle(&profiles, std::slice::from_ref(&m), make, Some(make))
                .module_refused(&m)
        };
        assert_eq!(why("peugeot-citroen", "0x6A8", "0x688"), None);
        assert_eq!(why("peugeot-citroen", "0x6A9", "0x689"), None);
        assert!(why("peugeot-citroen", "0x6B7", "0x697").is_some());
        assert!(why("peugeot-citroen", "0x752", "0x652").is_some());
        assert!(why("stellantis", "0x6A8", "0x688")
            .unwrap()
            .contains("the airbag module of some models only"));
        assert!(why("toyota", "0x6A8", "0x688").is_some());
        assert!(crate::clear::refused_on(
            &profiles,
            Some("peugeot-citroen"),
            0x6A8,
            0x688,
            "engine"
        )
        .is_some());
    }

    /// ICA-108: modules on 29-bit CAN and K-line. An airbag module there (Honda's 18DA53F1, by its address alone; a K-line
    /// module whose file calls it the SRS unit) and one the fence cannot classify (no kind in its file, not named by the
    /// make's profile) get identity only, on every make (Toyota's, whose profile names its airbag module, included): no
    /// data request at load, none at send time on the simulated vehicle, and no sweep (the as-built block). With a kind
    /// in its file, or named by the make's profile, such a module is classified, and left to `reachable` as before.
    #[test]
    fn modules_on_29_bit_can_and_k_line_get_identity_only_unless_classified() {
        use crate::sim::recording::Recorder;
        let profiles = crate::vehicles::builtin();
        let head = |tx: &str, rx: &str, ids: &str, name: &str, kind: &str| {
            let mut m = module(
                tx,
                &format!("rx = {rx}\nids = \"{ids}\"\nkind = \"{kind}\""),
            );
            m.module.name = name.into();
            m
        };
        let srs29 = head("0x18DA53F1", "0x18DAF153", "can29", "module (18DA53F1)", "");
        let srs_k = head("0x58", "0x58", "kline", "SRS unit", "");
        let odd29 = head("0x18DA42F1", "0x18DAF142", "can29", "module (18DA42F1)", "");
        let odd_k = head("0x28", "0x28", "kline", "module (K-line 28)", "");
        let all = [srs29.clone(), srs_k.clone(), odd29.clone(), odd_k.clone()];
        for make in ["honda", "toyota", "nissan", "gm", ""] {
            let gates = Gates::new(&profiles, &all, make);
            for m in [&srs29, &srs_k] {
                assert_eq!(
                    gates.module_refused(m).as_deref(),
                    Some("airbag module: identity only"),
                    "{make}: {}",
                    m.module.label()
                );
            }
            for (m, what) in [(&odd29, "29-bit"), (&odd_k, "K-line")] {
                let why = gates.module_refused(m).unwrap_or_else(|| panic!("{make}"));
                assert!(
                    why.contains("could be the airbag module")
                        && why.contains("identity only")
                        && why.contains(what),
                    "{make}: {why}"
                );
            }
            for m in &all {
                assert!(gates.request_refused(m, &m.requests[0]).is_some());
                assert!(gates.sweep(m, 0x22, 0xDE00..=0xDEFF).is_err());
                let (port, log) = Recorder::new(SimCar::honda());
                let mut elm = Elm::connect(Box::new(port)).unwrap();
                log.lock().unwrap().clear();
                let o = read_request(
                    &mut elm,
                    &mut pacer(),
                    &gates,
                    m,
                    &m.requests[0],
                    &Scope::default(),
                );
                assert!(matches!(o, Outcome::Skipped(_)), "{make}: {o:?}");
                assert!(sent(&log.lock().unwrap()).is_empty(), "nothing was sent");
            }
            let mut ms = all.to_vec();
            let refused = gate(&mut ms, &gates);
            assert!(
                ms.iter().all(|m| m.requests.is_empty()) && refused.len() == 4,
                "{make}: {refused:?}"
            );
        }
        // the as-built sweep of a 29-bit address the sweep found asks nothing either
        let e = crate::asbuilt::plan(
            &profiles,
            Some("honda"),
            0x18DA_42F1,
            0x18DA_F142,
            None,
            &crate::fence::Fence::default(),
        )
        .unwrap_err();
        assert!(e.contains("could be the airbag module"), "{e}");
        // classified: by a kind in its file, or the make's profile naming it (Honda's airbag entry is named, but its
        // address is the airbag module's)
        let gates = Gates::new(&profiles, &[], "honda");
        let engine = head("0x18DA10F1", "0x18DAF110", "can29", "engine", "engine");
        let body = head("0x28", "0x28", "kline", "body", "body");
        assert_eq!(gates.module_refused(&engine), None);
        assert_eq!(gates.module_refused(&body), None);
        assert!(reachable(&engine).is_ok() && reachable(&body).is_err());
    }

    /// ICA-304: a classified 29-bit module's values are read, on a 29-bit vehicle as it is and on an 11-bit one through the
    /// switch and back; an address that is not one module's gets nothing.
    #[test]
    fn a_29_bit_module_is_read_only_at_one_modules_address() {
        use crate::sim::recording::Recorder;
        let gates = Gates::new(&crate::vehicles::builtin(), &[], "honda");
        let made = |tx: u32, rx: u32, kind: &str| {
            let mut m = module(
                &format!("{tx:#X}"),
                &format!("rx = {rx:#X}\nids = \"can29\"\nkind = \"{kind}\""),
            );
            // the part number, which the simulated modules answer
            m.requests[0].ident = 0xF187;
            m
        };
        let ask = |car: SimCar, m: &ModuleDef| {
            let (port, log) = Recorder::new(car);
            let mut elm = Elm::connect(Box::new(port)).unwrap();
            log.lock().unwrap().clear();
            let o = fetch_request(
                &mut elm,
                &mut pacer(),
                &gates,
                m,
                &m.requests[0],
                &Scope::default(),
            );
            let log = log.lock().unwrap().concat();
            assert!(
                crate::j1979::read(&mut elm, 0x0C).is_ok(),
                "OBD-II after it"
            );
            (o, log)
        };
        let engine = made(0x18DA_10F1, 0x18DA_F110, "engine");
        let (o, log) = ask(SimCar::honda(), &engine);
        assert_eq!(o.unwrap(), b"37820-ICARUS");
        assert!(
            !log.contains("ATTP"),
            "no switch on a 29-bit vehicle: {log}"
        );
        // an 11-bit vehicle: 29-bit CAN is tried for it and left again
        let (o, log) = ask(SimCar::new(), &engine);
        assert_eq!(o, Err(Outcome::Silent));
        assert!(log.contains("ATTP7") && log.ends_with("ATTP6\r"), "{log}");
        for (tx, rx, kind) in [
            (0x18DA_53F1, 0x18DA_F153, "body"), // Honda's airbag module, by its address
            (0x18DA_10F1, 0x18DA_F110, "airbag"), // by its kind
            (0x18DA_42F1, 0x18DA_F142, ""),     // not known
            (0x18DA_10F1, 0x18DA_F111, "engine"), // another module's answer
            (0x18DB_33F1, 0x18DA_F110, "engine"), // the broadcast
            (0x18DA_F110, 0x18DA_10F1, "engine"), // an answer ID
            (0x18DA_FFF1, 0x18DA_F1FF, "body"),
            (0x18FE_F100, 0x18FE_F108, "body"), // J1939's
            (0x0000_FC00, 0x0000_FC08, "body"), // a header alone, as sets imported before ICA-294 have it
        ] {
            let (o, log) = ask(SimCar::honda(), &made(tx, rx, kind));
            assert!(
                matches!(o, Err(Outcome::Skipped(_))),
                "{tx:X} {kind}: {o:?}"
            );
            assert!(log.is_empty(), "{tx:X}: {log}");
        }
        for (tx, rx) in [
            (0x17FC_007B, 0x17FE_007B),
            (0x14DA_11F1, 0x142A_F111),
            (0x1DD0_1635, 0x1EC6_AE80),
        ] {
            assert_eq!(gates.module_refused(&made(tx, rx, "body")), None, "{tx:X}");
        }
    }

    #[test]
    fn the_airbag_caution_follows_the_vehicle_not_the_set() {
        let profiles = crate::vehicles::builtin();
        let mut unknown = module("0x7A2", "");
        unknown.module.kind.clear();
        unknown.module.name = "module (7A2)".into();
        let set = Loaded {
            set: SetInfo {
                format: 1,
                name: "toy-truck".into(),
                make: "toyota".into(),
                models: vec![],
                years: vec![],
                source: md::Source::default(),
            },
            variants: Vec::new(),
            modules: vec![unknown.clone()],
            refused: vec![],
            source: "test".into(),
            gates: Gates::new(&profiles, std::slice::from_ref(&unknown), "toyota"),
        };
        assert_eq!(
            set.gates.module_refused(&unknown),
            None,
            "on a Toyota the airbag module's address is known"
        );
        // a Toyota set on a GM, or on a vehicle whose make is not known: the module could be the airbag module
        for vehicle in [Some("gm"), Some("honda"), None] {
            let on = set.on_vehicle(&profiles, vehicle);
            let why = on
                .gates
                .module_refused(&unknown)
                .unwrap_or_else(|| panic!("{vehicle:?}"));
            assert!(
                why.contains("could be the airbag module"),
                "{vehicle:?}: {why}"
            );
            assert!(
                on.modules[0].requests.is_empty(),
                "{vehicle:?}: no request kept"
            );
            assert!(
                on.refused.iter().any(|(w, _)| w.starts_with("7A2")),
                "{vehicle:?}"
            );
            // and at send time, nothing goes out
            let (port, log) = crate::sim::recording::Recorder::new(SimCar::new());
            let mut elm = Elm::connect(Box::new(port)).unwrap();
            log.lock().unwrap().clear();
            let o = read_request(
                &mut elm,
                &mut pacer(),
                &on.gates,
                &unknown,
                &unknown.requests[0],
                &Scope::default(),
            );
            assert!(
                matches!(&o, Outcome::Skipped(w) if w.contains("airbag")),
                "{o:?}"
            );
            assert!(
                sent(&log.lock().unwrap()).is_empty(),
                "{vehicle:?}: nothing was sent"
            );
        }
        // the vehicle's make the set's: as loaded
        let same = set.on_vehicle(&profiles, Some("toyota"));
        assert_eq!(same.gates.module_refused(&unknown), None);
        assert_eq!(same.modules[0].requests.len(), 1);
        // a GM set on a Toyota keeps the GM caution (the stricter of the two)
        let gm = Gates::for_vehicle(
            &profiles,
            std::slice::from_ref(&unknown),
            "gm",
            Some("toyota"),
        );
        assert!(gm.module_refused(&unknown).is_some());
        // a module only one of the two profiles names is not of known kind on the other make's vehicle (Nissan names 743)
        let mut tcm = unknown.clone();
        tcm.module.tx = 0x743;
        let on = |vehicle| {
            Gates::for_vehicle(
                &profiles,
                std::slice::from_ref(&tcm),
                "nissan",
                Some(vehicle),
            )
        };
        assert!(on("honda").module_refused(&tcm).is_some());
        assert_eq!(on("nissan").module_refused(&tcm), None);
    }

    #[test]
    fn an_address_a_profile_names_as_the_airbag_module_is_refused() {
        // a user's profile naming its airbag module at an address Icarus does not know as one
        let mut profiles = crate::vehicles::builtin();
        profiles.push(
            crate::vehicles::parse(
                "myvan",
                "test",
                "name = \"My van\"\n[[module]]\ntx = 0x7A4\nname = \"SDM\"\n",
            )
            .unwrap(),
        );
        assert!(
            !crate::actuator::is_airbag(0x7A4, ""),
            "not one of the built-in airbag IDs"
        );
        // a set file that calls it only by its address, or even gives it another kind
        let mut by_address = module("0x7A4", "");
        by_address.module.kind.clear();
        by_address.module.name = "module (7A4)".into();
        let body = module("0x7A4", "");
        // answering from the airbag module's answer ID
        let answers = module("0x7A6", "rx = 0x7AC");
        for m in [&by_address, &body, &answers] {
            for make in ["myvan", "toyota", "gm", ""] {
                let gates = Gates::new(&profiles, std::slice::from_ref(m), make);
                assert_eq!(
                    gates.module_refused(m).as_deref(),
                    Some("airbag module: identity only"),
                    "{} on {make:?}",
                    m.module.tx
                );
            }
        }
        // at load: its requests come out
        let mut ms = vec![body.clone(), module("0x7A0", "")];
        let gates = Gates::new(&profiles, &ms, "myvan");
        let refused = gate(&mut ms, &gates);
        assert!(
            ms[0].requests.is_empty() && ms[1].requests.len() == 1,
            "{refused:?}"
        );
        assert_eq!(refused[0].1, "airbag module: identity only");
        // the van's profile names its airbag module: another module of unknown kind is not refused for that
        let mut other = by_address.clone();
        other.module.tx = 0x7A0;
        assert_eq!(gates.module_refused(&other), None);
    }

    #[test]
    fn a_refusal_is_believed_only_when_the_module_refuses_again() {
        let profiles = crate::vehicles::builtin();
        let m = module("0x7A0", "");
        let r = &m.requests[0];
        let gates = Gates::new(&profiles, std::slice::from_ref(&m), "toyota");
        let a = |d: &[u8]| crate::elm::Answer {
            from: "7A8".into(),
            data: d.to_vec(),
        };
        // the pacer's key, which the vehicle's state keeps too
        let k = key(&m, r);
        let kept = k;
        // a late "out of range" from an earlier request, then the module's own answer when asked again
        let mut l = Script(
            vec![
                vec![a(&[0x7F, 0x22, 0x31])],
                vec![a(&[0x62, 0x1F, 0x21, 5])],
            ],
            0,
        );
        let mut p = pacer();
        let before = NAPS.with(|n| n.get());
        let o = read_request(&mut l, &mut p, &gates, &m, r, &Scope::default());
        assert!(
            matches!(&o, Outcome::Values(v) if v[0].shown == Shown::Number(5.0)),
            "{o:?}"
        );
        assert_eq!(l.1, 2, "asked twice");
        assert!(
            NAPS.with(|n| n.get()) - before >= MIN_GAP,
            "the second ask is paced"
        );
        assert_eq!(p.sent, 2);
        let mut state = State::default();
        state.record(kept, &o, "2026-11-14");
        assert!(state.refused_keys().is_empty(), "not kept as refused");
        advance(Duration::from_secs(1));
        assert!(p.before(k, None).is_ok(), "nor dropped for the session");
        // a late refusal and then silence: not believed either
        let mut l = Script(vec![vec![a(&[0x7F, 0x22, 0x31])], vec![]], 0);
        let o = read_request(&mut l, &mut pacer(), &gates, &m, r, &Scope::default());
        assert_eq!(o, Outcome::Silent);
        assert!(!State::default().record(kept, &o, "2026-11-14"));
        // refused twice: believed, dropped for the session and kept for the vehicle
        let mut l = Script(
            vec![vec![a(&[0x7F, 0x22, 0x31])], vec![a(&[0x7F, 0x22, 0x31])]],
            0,
        );
        let mut p = pacer();
        let o = read_request(&mut l, &mut p, &gates, &m, r, &Scope::default());
        assert_eq!(o, Outcome::Refused(0x31));
        assert_eq!(l.1, 2);
        assert!(
            matches!(p.before(k, None), Err(Outcome::Skipped(w)) if w.contains("refused this session"))
        );
        let mut state = State::default();
        assert!(state.record(kept, &o, "2026-11-14"));
        assert!(state.refused_keys().contains(&kept));
        // a refusal that may change ("conditions not correct") is not asked again within the read
        let mut l = Script(
            vec![
                vec![a(&[0x7F, 0x22, 0x22])],
                vec![a(&[0x62, 0x1F, 0x21, 5])],
            ],
            0,
        );
        let o = read_request(&mut l, &mut pacer(), &gates, &m, r, &Scope::default());
        assert_eq!((o, l.1), (Outcome::Refused(0x22), 1));
    }

    #[test]
    fn one_module_per_request_id() {
        let profiles = crate::vehicles::builtin();
        let mut ms = vec![module("0x7A0", ""), module("0x7A0", "rx = 0x7AA")];
        let gates = Gates::new(&profiles, &ms, "toyota");
        let refused = gate(&mut ms, &gates);
        assert_eq!(ms[0].requests.len(), 1, "the first keeps its requests");
        assert!(ms[1].requests.is_empty());
        assert!(
            refused[0].1.contains("second module on request ID 7A0"),
            "{refused:?}"
        );
        // a request ID one file calls the airbag module's is the airbag module's in the other file too
        let mut ms = vec![
            module("0x7A0", "kind = \"airbag\""),
            module("0x7A0", "rx = 0x7AA"),
        ];
        let gates = Gates::new(&profiles, &ms, "toyota");
        let refused = gate(&mut ms, &gates);
        assert!(ms.iter().all(|m| m.requests.is_empty()));
        assert!(refused
            .iter()
            .all(|r| r.1 == "airbag module: identity only"));
    }

    #[test]
    fn a_set_name_cannot_leave_the_library() {
        let dir = crate::TestDir::new("setname");
        for name in ["../x", "a/b", "/etc", "..", "Sim"] {
            assert!(
                load_set(name, Some(&dir), &[])
                    .unwrap_err()
                    .contains("lowercase letters, digits and dashes"),
                "{name}"
            );
        }
    }

    #[test]
    fn only_a_real_answer_means_a_refusal_is_the_modules_own() {
        // a sweep asks a refusal again unless the module's last request got a real answer (ICA-126)
        let mut p = pacer();
        let k = ((0x700, None), 0x22, 0x1F01);
        assert!(p.after_no_answer(k.0), "nothing answered yet");
        p.after(k, &Outcome::Values(vec![]));
        assert!(!p.after_no_answer(k.0));
        p.after(k, &Outcome::Failed("garbled".into()));
        assert!(p.after_no_answer(k.0), "a garbled answer is no answer");
        p.after(k, &Outcome::Refused(0x22));
        assert!(!p.after_no_answer(k.0), "a refusal is an answer");
        p.after(k, &Outcome::Silent);
        assert!(p.after_no_answer(k.0));
    }

    #[test]
    fn failures_and_refusals_that_cannot_change_are_dropped_for_the_session() {
        let mut p = pacer();
        let k = ((0x700, None), 0x22, 0x1F01);
        // two failures, then an answer: counting starts again
        for _ in 0..2 {
            p.after(k, &Outcome::Failed("garbled".into()));
        }
        p.after(k, &Outcome::Values(vec![]));
        p.after(k, &Outcome::Failed("garbled".into()));
        assert!(p.before(k, None).is_ok());
        // three in a row: dropped
        for _ in 0..2 {
            p.after(k, &Outcome::Failed("garbled".into()));
        }
        assert!(
            matches!(p.before(k, None), Err(Outcome::Skipped(w)) if w.contains("failed 3 times in a row") && w.contains("garbled"))
        );
        for (c, word) in [(0x33, "security"), (0x7F, "session"), (0x7E, "session")] {
            let k = ((0x701, None), 0x22, c as u16);
            p.after(k, &Outcome::Refused(c));
            assert!(
                matches!(p.before(k, None), Err(Outcome::Skipped(w)) if w.contains("refused this session") && w.contains(word)),
                "{c:02X}"
            );
        }
        // "conditions not correct" may change (the engine stopped): asked again
        let k = ((0x701, None), 0x22, 0x22);
        p.after(k, &Outcome::Refused(0x22));
        assert!(p.before(k, None).is_ok());
    }

    /// A link that notes the (fake) time of every request it passes on.
    struct Timed<'a>(&'a mut dyn Link, Vec<Instant>);
    impl Link for Timed<'_> {
        fn request(&mut self, d: &[u8]) -> Result<Vec<crate::elm::Answer>, crate::elm::ObdError> {
            self.1.push(fake_now());
            self.0.request(d)
        }
        fn request_to(
            &mut self,
            tx: u32,
            rx: u32,
            d: &[u8],
        ) -> Result<Vec<crate::elm::Answer>, crate::elm::ObdError> {
            self.1.push(fake_now());
            self.0.request_to(tx, rx, d)
        }
        fn protocol(&self) -> crate::elm::Protocol {
            self.0.protocol()
        }
        fn adapter(&self) -> String {
            self.0.adapter()
        }
        fn voltage(&mut self) -> Option<f64> {
            self.0.voltage()
        }
    }

    #[test]
    fn every_send_is_at_least_the_gap_apart() {
        let set = sim_set();
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        let mut link = Timed(&mut elm, vec![]);
        let mut p = pacer();
        let scope = sim_scope();
        for _ in 0..3 {
            for tx in [0x700, 0x701, 0x7E0] {
                read_module(
                    &mut link,
                    &mut p,
                    &set.gates,
                    set.module(tx).unwrap(),
                    &scope,
                    None,
                );
            }
            advance(Duration::from_secs(2));
        }
        let times = link.1;
        assert!(
            times.len() as u64 > p.sent,
            "a pending answer was asked again within one request ({} sends, {} requests)",
            times.len(),
            p.sent
        );
        for (i, w) in times.windows(2).enumerate() {
            assert!(
                w[1] - w[0] >= MIN_GAP,
                "sends {i} and {} were {:?} apart",
                i + 1,
                w[1] - w[0]
            );
        }
    }

    /// ICA-228: two modules behind the simulated Toyota's gateway (750, address bytes 2A and 40) asked the same identifier:
    /// the tire pressure module answers it and the body module refuses it as not there. The vehicle's state keeps each
    /// module's own outcome by its address byte, so in the next run (the file saved and read back) the refusal is spared
    /// the body module alone and the tire pressure module is still read.
    #[test]
    fn two_modules_behind_one_gateway_keep_their_own_refusals_across_runs() {
        let profiles = crate::vehicles::builtin();
        let file = |ext: &str, name: &str, kind: &str| {
            md::parse_module(
                &format!(
                    "format = 1\n[module]\nname = \"{name}\"\ntx = 0x750\nrx = 0x758\next = 0x{ext}\ntester = 0x{ext}\n\
                     kind = \"{kind}\"\n[[request]]\nservice = 0x22\nident = 0x2021\n\
                     [[request.value]]\nid = \"V\"\nname = \"Value\"\nbyte = 0\nbits = 8\n"
                ),
                name,
            )
            .unwrap()
        };
        let mut ms = vec![
            file("2A", "tire pressure", "tpms"),
            file("40", "main body", "body"),
        ];
        let gates = Gates::new(&profiles, &ms, "toyota");
        assert!(
            gate(&mut ms, &gates).is_empty(),
            "both behind the gateway are read"
        );
        let path = crate::test_home().join("ica228/Definitions/module-data.toml");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let run = || {
            let mut state = State::load(&path).unwrap();
            let scope = Scope {
                refused_before: state.refused_keys(),
                ..Scope::default()
            };
            let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
            let mut p = pacer();
            let got: Vec<Outcome> = ms
                .iter()
                .map(|m| {
                    let o = read_request(&mut elm, &mut p, &gates, m, &m.requests[0], &scope);
                    state.record(key(m, &m.requests[0]), &o, "2026-12-01");
                    o
                })
                .collect();
            state.save(&path).unwrap();
            got
        };
        let first = run();
        assert!(
            matches!(&first[0], Outcome::Values(v) if !v.is_empty()),
            "{first:?}"
        );
        assert_eq!(first[1], Outcome::Refused(0x31));
        let kept = std::fs::read_to_string(gateway_path(&path)).unwrap();
        assert!(
            kept.contains("ext = 0x2A") && kept.contains("ext = 0x40"),
            "{kept}"
        );
        let second = run();
        assert!(
            matches!(&second[0], Outcome::Values(v) if !v.is_empty()),
            "the tire pressure module is still read: {second:?}"
        );
        assert!(
            matches!(&second[1], Outcome::Skipped(w) if w.contains("refused it before")),
            "the body module's refusal is its own: {second:?}"
        );
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    /// ICA-228: a vehicle's `module-data.toml` written before the address byte was kept (no `ext` anywhere) loads as it
    /// did: each entry a module without an address byte, its refusal still spared, and the file written back the same.
    #[test]
    fn a_state_file_without_address_bytes_loads_unchanged() {
        let old = "# Icarus: what each module-data request did on this vehicle, and the values checked on it.\n\
                   set = \"sim\"\n\n\
                   [[request]]\nmodule = 0x700\nservice = 0x22\nident = 0x1F03\nrefused = \"7F 22 31\"\n\n\
                   [[request]]\nmodule = 0x701\nservice = 0x22\nident = 0x1F11\nanswered = \"2026-11-14\"\n\n\
                   [[value]]\nmodule = 0x701\nid = \"SIM_ATF\"\nchecked = \"2026-11-14\"\nnote = \"matched the gauge\"\n";
        let path = crate::test_home().join("ica228-old/Definitions/module-data.toml");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, old).unwrap();
        let s = State::load(&path).unwrap();
        assert!(s.requests.iter().all(|r| r.ext.is_none()) && s.values[0].ext.is_none());
        assert_eq!(
            s.refused_keys(),
            BTreeSet::from([((0x700, None), 0x22, 0x1F03)])
        );
        // a mark from before ICA-276 does not say what the value was then: it stands
        assert!(s
            .checked((0x701, None), &atf_request(), "SIM_ATF")
            .is_some());
        s.save(&path).unwrap();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            old,
            "written back as it was"
        );
        assert!(!gateway_path(&path).exists(), "and nothing beside it");
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    /// ICA-228 review: an older Icarus reads `module-data.toml` refusing fields it does not know (`OldState` is the file's
    /// shape before the address byte), so an entry of a module behind a gateway goes to the file beside it: the main file
    /// holds no `ext` and still reads in the old shape, and the two read back together as the state that was saved.
    #[test]
    fn gateway_entries_are_kept_beside_the_main_file() {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct OldState {
            #[serde(default, rename = "request")]
            requests: Vec<OldRequest>,
            #[serde(default, rename = "value")]
            values: Vec<OldValue>,
            #[serde(default)]
            set: Option<String>,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct OldRequest {
            module: u32,
            service: u8,
            ident: u16,
            #[serde(default)]
            answered: Option<String>,
            #[serde(default)]
            refused: Option<String>,
            #[serde(default)]
            short: Option<usize>,
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct OldValue {
            module: u32,
            id: String,
            checked: String,
            #[serde(default)]
            note: Option<String>,
        }
        let mut s = State {
            set: Some("sim".into()),
            ..Default::default()
        };
        let today = "2026-12-01";
        s.record(
            ((0x700, None), 0x22, 0x1F03),
            &Outcome::Refused(0x31),
            today,
        );
        s.record(
            ((0x750, Some(0x40)), 0x22, 0x2021),
            &Outcome::Refused(0x31),
            today,
        );
        s.record(
            ((0x750, Some(0x2A)), 0x22, 0x2021),
            &Outcome::Values(vec![]),
            today,
        );
        s.check((0x701, None), &atf_request(), "SIM_ATF", None, today);
        let mut tire = atf_request();
        tire.values[0].id = "TID_1".into();
        s.check((0x750, Some(0x2A)), &tire, "TID_1", Some("matched"), today);
        let path = crate::test_home().join("ica228-split/Definitions/module-data.toml");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        s.save(&path).unwrap();
        let main = std::fs::read_to_string(&path).unwrap();
        assert!(!main.contains("ext"), "{main}");
        let old: OldState =
            toml::from_str(&main).expect("an older Icarus still reads the main file");
        assert_eq!(old.set.as_deref(), Some("sim"));
        let [r] = old.requests.as_slice() else {
            panic!("one request in the main file")
        };
        assert_eq!(
            (r.module, r.service, r.ident, r.refused.as_deref()),
            (0x700, 0x22, 0x1F03, Some("7F 22 31"))
        );
        assert!(r.answered.is_none() && r.short.is_none());
        let [v] = old.values.as_slice() else {
            panic!("one value in the main file")
        };
        assert_eq!(
            (
                v.module,
                v.id.as_str(),
                v.checked.as_str(),
                v.note.as_deref()
            ),
            (0x701, "SIM_ATF", today, None)
        );
        let beside = std::fs::read_to_string(gateway_path(&path)).unwrap();
        assert!(
            beside.contains("ext = 0x40")
                && beside.contains("ext = 0x2A")
                && !beside.contains("set ="),
            "{beside}"
        );
        assert_eq!(State::load(&path).unwrap(), s, "both read back together");
        // with the gateway entries gone, the file beside goes too
        s.requests.retain(|r| r.ext.is_none());
        s.values.retain(|v| v.ext.is_none());
        s.save(&path).unwrap();
        assert!(!gateway_path(&path).exists());
        assert_eq!(State::load(&path).unwrap(), s);
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn the_vehicle_remembers_what_each_request_did() {
        let mut s = State {
            set: Some("sim".into()),
            ..Default::default()
        };
        let k = ((0x701, None), 0x22, 0x1F11);
        assert!(s.record(k, &Outcome::Values(vec![]), "2026-11-14"));
        assert!(
            !s.record(k, &Outcome::Values(vec![]), "2026-11-15"),
            "the first answer is kept"
        );
        let engine = (0x700, None);
        assert!(s.record(
            (engine, 0x22, 0x1F03),
            &Outcome::Refused(0x31),
            "2026-11-14"
        ));
        assert!(
            !s.record(
                (engine, 0x22, 0x1F09),
                &Outcome::Refused(0x22),
                "2026-11-14"
            ),
            "conditions: not 'not here'"
        );
        assert!(s.record((engine, 0x21, 0x04), &Outcome::Short(2), "2026-11-14"));
        s.check(
            (0x701, None),
            &atf_request(),
            "SIM_ATF",
            Some("matched the gauge"),
            "2026-11-14",
        );
        assert_eq!(s.refused_keys(), BTreeSet::from([(engine, 0x22, 0x1F03)]));
        let text = s.to_toml();
        assert!(
            text.contains("module = 0x701") && text.contains("refused = \"7F 22 31\""),
            "{text}"
        );
        let back: State = toml::from_str(&text).unwrap();
        assert_eq!(back, s);
        assert_eq!(
            back.checked((0x701, None), &atf_request(), "SIM_ATF")
                .unwrap()
                .note
                .as_deref(),
            Some("matched the gauge")
        );
        // a refused request is skipped next time, unless asked again
        let set = sim_set();
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        let mut scope = sim_scope();
        scope.refused_before = s.refused_keys();
        let m = set.module(0x700).unwrap();
        let o = read_request(
            &mut elm,
            &mut pacer(),
            &set.gates,
            m,
            &m.requests[2],
            &scope,
        );
        assert!(matches!(&o, Outcome::Skipped(w) if w.contains("--all")));
        scope.retry = true;
        assert_eq!(
            read_request(
                &mut elm,
                &mut pacer(),
                &set.gates,
                m,
                &m.requests[2],
                &scope
            ),
            Outcome::Refused(0x31)
        );
    }

    #[test]
    fn bmw_and_gm_module_ids_take_data_reads() {
        let profiles = crate::vehicles::builtin();
        let refused = |tx: u32, ext: Option<u8>| data_request_id_refused(tx, ext, &profiles);
        // BMW's modules by their address on 6F1; DF and EF are every module, and 6F1 alone is no module
        assert_eq!(refused(0x6F1, Some(0x12)), None);
        for every in [0xDF, 0xEF] {
            assert!(refused(0x6F1, Some(every))
                .unwrap()
                .contains("every BMW module"));
        }
        assert!(refused(0x6F1, None).unwrap().contains("700-7F7"));
        // GM's body modules, 240-24F; 250 is none of them
        assert_eq!(refused(0x241, None), None);
        assert_eq!(refused(0x24F, None), None);
        assert!(refused(0x250, None).unwrap().contains("700-7F7"));
        // the rest as before: a module request ID, never an answer ID or the broadcast
        assert_eq!(refused(0x7E0, None), None);
        assert!(refused(0x7E8, None).unwrap().contains("answer ID"));
        assert!(refused(0x7DF, None).unwrap().contains("broadcast"));
        // the actions keep 700-7F7
        assert!(crate::actuator::not_one_module(0x241).is_some());
    }

    #[test]
    fn bmw_and_gm_modules_from_a_bus_log_are_kept() {
        use icarus_core::moddata::capture::{build, buslog, Options};
        let profiles = crate::vehicles::builtin();
        // made-up identifiers. BMW: 12 and 18 read on 6F1, answered on 612 and 618; a read sent to EF (every module on
        // the E-series) is answered by 612 too
        let bmw = "\
   1.000       6F1  12 03 22 40 01 00 00 00
   1.010       612  F1 05 62 40 01 0A 0B 00
   1.100       6F1  18 03 22 40 02 00 00 00
   1.110       618  F1 04 62 40 02 01 00 00
   1.200       6F1  EF 03 22 40 03 00 00 00
   1.210       612  F1 04 62 40 03 07 00 00
";
        // GM: 241 and 24A read, answered on 641 and 64A
        let gm = "\
   0.100       241  03 22 00 0C 00 00 00 00
   0.110       641  05 62 00 0C 1A F8 00 00
   0.200       24A  03 22 19 40 00 00 00 00
   0.210       64A  04 62 19 40 05 00 00 00
";
        for (make, log, want) in [
            ("bmw", bmw, ["6F1.12", "6F1.18"]),
            ("gm", gm, ["241", "24A"]),
        ] {
            let o = Options {
                file_name: format!("{make}.log"),
                make: make.into(),
                from: "bus capture".into(),
                ..Default::default()
            };
            let imp = build(&buslog::read(log).unwrap().exchanges, &o).unwrap();
            let labels: Vec<String> = imp.modules.iter().map(|m| m.module.label()).collect();
            assert_eq!(labels, want, "{:?}", imp.left_out);
            if make == "bmw" {
                assert!(
                    imp.left_out
                        .iter()
                        .any(|(w, why)| w.starts_with("6F1.EF") && why.contains("every module")),
                    "{:?}",
                    imp.left_out
                );
            }
            // GM's profile names the airbag module of some models only, so a module of unknown kind gets no request: refused for that, and not for
            // its ID. BMW's names the engine and the transmission, which keep theirs (ICA-305)
            let mut gated = imp.clone();
            gate_imported(&mut gated, &profiles);
            if make == "bmw" {
                assert!(gated.modules.iter().all(|m| m.requests.len() == 1));
                continue;
            }
            assert!(gated.modules.iter().all(|m| m.requests.is_empty()));
            assert!(
                gated
                    .left_out
                    .iter()
                    .all(|(_, why)| !why.contains("700-7F7")),
                "{:?}",
                gated.left_out
            );
            assert!(gated.left_out.iter().any(|(_, why)| why.contains("airbag")));
            // given a kind (as the module's file would be once known), every module keeps its read
            let mut known = imp.clone();
            for m in &mut known.modules {
                m.module.kind = "body".into();
            }
            gate_imported(&mut known, &profiles);
            assert!(
                known.modules.iter().all(|m| m.requests.len() == 1),
                "{:?}",
                known.left_out
            );
        }
    }

    /// A set for the variant tests (ICA-184, made-up identifiers): two files on the simulated engine's 700, each with an
    /// identity fingerprint (`first`, `second`: a part number) and a request of its own (22 1F02, 22 1F07), and two files on
    /// the airbag module's 780.
    fn variant_set(first: &str, second: &str) -> Loaded {
        let engine = |part: &str, ident: &str| {
            format!(
                "format = 1\n[module]\nname = \"engine (UDS)\"\ntx = 0x700\nkind = \"engine\"\n\
                 identity = [{{ part = \"{part}\" }}]\n\
                 [[request]]\nservice = 0x22\nident = {ident}\n\
                 [[request.value]]\nid = \"V{ident}\"\nname = \"v{ident}\"\nbyte = 0\nbits = 8\n"
            )
        };
        let airbag = "format = 1\n[module]\nname = \"airbag\"\ntx = 0x780\nkind = \"airbag\"\n\
                      identity = [{ part = \"89170-ICARUS\" }]\n\
                      [[request]]\nservice = 0x22\nident = 0x1F21\n\
                      [[request.value]]\nid = \"A\"\nname = \"a\"\nbyte = 0\nbits = 8\n";
        let files = [
            (
                "set.toml",
                "format = 1\nname = \"variants\"\nmake = \"toyota\"\n[source]\nfrom = \"hand\"\n"
                    .to_string(),
            ),
            ("700.toml", engine(first, "0x1F02")),
            ("700_708.toml", engine(second, "0x1F07")),
            ("780.toml", airbag.to_string()),
            ("780_788.toml", airbag.to_string()),
        ]
        .map(|(n, t)| (n.to_string(), t));
        load_files(&files, "test", &crate::vehicles::builtin())
            .unwrap()
            .on_vehicle(&crate::vehicles::builtin(), Some("toyota"))
    }

    /// ICA-184: of two files on one module, the one whose identity fingerprint the module's identity read matches is
    /// read (its request, not the other's), with nothing asked of the airbag module's two files; before the pick neither
    /// engine file has a data request.
    #[test]
    fn a_module_with_two_files_is_read_by_the_one_its_identity_matches() {
        let mut set = variant_set("89663-NOT-THIS", "89663-icarus ");
        assert_eq!(set.variants.len(), 4);
        assert!(
            set.modules
                .iter()
                .filter(|m| m.module.tx == 0x700)
                .all(|m| m.requests.is_empty()),
            "neither is read before one is picked"
        );
        assert!(set.refused.iter().any(|(_, why)| why == UNPICKED));
        // asked of the engine alone, once, by the identity read (22 F187...), never of the airbag module
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        let mut asked = Vec::new();
        let picked = set.pick_with(
            &mut |m: &ModuleDef| {
                asked.push(m.module.tx);
                variant_identity(&mut elm, m)
            },
            &|_| None,
            &|_| None,
        );
        assert_eq!(asked, [0x700]);
        assert!(picked.asks.is_empty(), "{picked:?}");
        assert_eq!(
            picked.notes,
            ["700: 700_708.toml of its 2 files (variants), its identity matches it"]
        );
        let engine = set.module(0x700).unwrap();
        assert_eq!(engine.file, "700_708.toml");
        assert_eq!(
            engine.requests.iter().map(|r| r.ident).collect::<Vec<_>>(),
            [0x1F07]
        );
        let other = set.modules.iter().find(|m| m.file == "700.toml").unwrap();
        assert!(other.requests.is_empty());
        assert!(!set
            .refused
            .iter()
            .any(|(what, why)| why == UNPICKED && what.starts_with("700 ")));
        assert!(set
            .refused
            .iter()
            .any(|(what, why)| what == "700 22 1F02" && why.contains("700_708.toml was picked")));
        assert!(set
            .modules
            .iter()
            .filter(|m| m.module.tx == 0x780)
            .all(|m| m.requests.is_empty()));
        // and what it reads is that file's request
        let got = read_module(
            &mut elm,
            &mut pacer(),
            &set.gates,
            engine,
            &sim_scope(),
            None,
        );
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0.ident, 0x1F07);
        assert!(
            matches!(&got[0].1, Outcome::Values(v) if !v.is_empty()),
            "{got:?}"
        );
        // the same through `pick_variants`, as `obd data` and the window pick: the identity read leaves out the VIN
        let mut set = variant_set("89663-NOT-THIS", "89663-ICARUS");
        let picked = set.pick_variants(&mut elm, &State::default(), &[]);
        assert!(picked.asks.is_empty() && set.module(0x700).unwrap().file == "700_708.toml");
        let read = variant_identity(&mut elm, &set.variants[0])
            .unwrap()
            .unwrap();
        assert_eq!(read.get(&0xF187).map(String::as_str), Some("89663-ICARUS"));
        assert!(!read.contains_key(&0xF190));
    }

    /// ICA-184 review: which file a choice picks, made-up identifiers. A choice made this run wins over the identity,
    /// even a single match, and is read without asking the module who it is. A kept choice counts where the identity
    /// matched none of the files, or is among the several it matched; a kept choice outside those, or naming a file that
    /// is not the module's, picks nothing and the module is asked about. With nothing to go by, it is asked about and
    /// none of its files is read.
    #[test]
    fn a_choice_made_now_wins_and_a_kept_one_counts_only_where_the_identity_allows() {
        let read = |part: &str| {
            let part = part.to_string();
            move |_: &ModuleDef| -> Result<Option<IdentityValues>, ObdError> {
                Ok(Some([(0xF187, part.clone())].into()))
            }
        };
        let choice = |f: &'static str| move |_: Place| Some(f.to_string());
        let keep = |f: &'static str, over: bool| move |_: Place| Some((f.to_string(), over));
        let none = |_: Place| None;
        let no_kept = |_: Place| None;
        let pick = |first: &str,
                    second: &str,
                    part: &str,
                    explicit: &dyn Fn(Place) -> Option<String>,
                    kept: &dyn Fn(Place) -> Option<(String, bool)>| {
            let mut set = variant_set(first, second);
            let mut asked = 0;
            let ident = read(part);
            let picked = set.pick_with(
                &mut |m| {
                    asked += 1;
                    ident(m)
                },
                explicit,
                kept,
            );
            let file = set
                .modules
                .iter()
                .find(|m| m.module.tx == 0x700 && !m.requests.is_empty())
                .map(|m| m.file.clone());
            (file, picked, asked)
        };
        // the identity matches 700_708 alone, but a choice made now is 700.toml: it is read, said as against the identity,
        // and marked to be kept as such
        let (f, p, _) = pick("A", "B", "B", &choice("700.toml"), &no_kept);
        assert_eq!(f.as_deref(), Some("700.toml"));
        assert_eq!(
            p.notes,
            ["700: 700.toml of its 2 files (variants), as chosen, over its identity, which matches 700_708.toml"]
        );
        assert_eq!(p.overridden, [(0x700, None)]);
        // a choice made now that the identity agrees with, or with nothing to go against: not marked
        let (f, p, _) = pick("A", "B", "B", &choice("700_708.toml"), &no_kept);
        assert_eq!(f.as_deref(), Some("700_708.toml"));
        assert!(p.overridden.is_empty());
        // a choice kept as made against the identity holds over a single match, the module not asked
        let (f, p, asked) = pick("A", "B", "B", &none, &keep("700.toml", true));
        assert_eq!((f.as_deref(), asked), (Some("700.toml"), 0));
        assert_eq!(
            p.notes,
            ["700: 700.toml of its 2 files (variants), chosen for this vehicle over its identity"]
        );
        // a single match beats a kept choice made otherwise
        let (f, ..) = pick("A", "B", "B", &none, &keep("700.toml", false));
        assert_eq!(f.as_deref(), Some("700_708.toml"));
        // none matched: the kept choice is read
        let (f, p, _) = pick("A", "B", "C", &none, &keep("700.toml", false));
        assert_eq!(f.as_deref(), Some("700.toml"));
        assert_eq!(
            p.notes,
            ["700: 700.toml of its 2 files (variants), as chosen for this vehicle"]
        );
        // both matched: a kept choice among them counts
        let (f, ..) = pick("X", "X", "X", &none, &keep("700_708.toml", false));
        assert_eq!(f.as_deref(), Some("700_708.toml"));
        // a kept choice naming no file of the module's: asked about, nothing read
        let (f, p, _) = pick("X", "X", "X", &none, &keep("701.toml", true));
        assert_eq!(f, None);
        assert_eq!(p.asks[0].why, "its identity matches 2 of them");
        // nothing to go by
        for (first, second, part, why) in [
            ("A", "B", "C", "its identity matches none of them"),
            ("X", "X", "X", "its identity matches 2 of them"),
        ] {
            let (f, p, _) = pick(first, second, part, &none, &no_kept);
            let [ask] = p.asks.as_slice() else {
                panic!("{p:?}")
            };
            assert_eq!(f, None);
            assert_eq!((ask.place, ask.why.as_str()), ((0x700, None), why));
            assert_eq!(
                ask.files,
                [
                    ("700.toml".to_string(), format!("part {first}")),
                    ("700_708.toml".to_string(), format!("part {second}")),
                ]
            );
            assert!(ask.words().contains("none is read until one is chosen"));
        }
    }

    /// ICA-184 review: one module's identity read failing leaves that module to be asked about, with why, and the next
    /// module's files are picked all the same.
    #[test]
    fn a_failed_identity_read_asks_about_that_module_alone() {
        let mut set = variant_set("A", "B");
        // a second module with two files, behind the gateway at 750 (the main body, 40)
        for f in ["750.40.toml", "750.40_758.toml"] {
            let mut m = set.variants[0].clone();
            m.module.tx = 0x750;
            m.module.rx = Some(0x758);
            m.module.ext = Some(0x40);
            m.module.kind = "body".into();
            m.file = f.into();
            m.module.identity[0].part = Some(if f == "750.40.toml" { "B" } else { "Z" }.into());
            set.variants.push(m.clone());
            m.requests.clear();
            set.modules.push(m);
        }
        let picked = set.pick_with(
            &mut |m| match m.module.tx {
                0x700 => Err(ObdError::Adapter("the adapter stopped answering".into())),
                _ => Ok(Some([(0xF187, "B".to_string())].into())),
            },
            &|_| None,
            &|_| None,
        );
        let [ask] = picked.asks.as_slice() else {
            panic!("{picked:?}")
        };
        assert_eq!(ask.place, (0x700, None));
        assert!(ask.why.contains("could not be read") && ask.why.contains("stopped answering"));
        assert_eq!(
            picked.notes,
            ["750.40: 750.40.toml of its 2 files (variants), its identity matches it"]
        );
    }

    /// ICA-184 review: a module the gates send no data request through another file is not asked who it is: a request
    /// ID another file calls the airbag module's, or one a file on another answer ID came first on (a second module).
    #[test]
    fn a_module_another_file_keeps_to_identity_is_not_asked_who_it_is() {
        let file = |kind: &str, rx: &str, part: &str| {
            format!(
                "format = 1\n[module]\nname = \"m\"\ntx = 0x7C0\n{rx}kind = \"{kind}\"\n\
                 identity = [{{ part = \"{part}\" }}]\n\
                 [[request]]\nservice = 0x22\nident = 0x1F30\n\
                 [[request.value]]\nid = \"V\"\nname = \"v\"\nbyte = 0\nbits = 8\n"
            )
        };
        for first in [
            file("airbag", "rx = 0x7CA\n", "Q"),
            file("body", "rx = 0x7CA\n", "Q"),
        ] {
            let files = [
                (
                    "set.toml",
                    "format = 1\nname = \"t\"\nmake = \"toyota\"\n[source]\nfrom = \"hand\"\n"
                        .to_string(),
                ),
                ("a.toml", first),
                ("b.toml", file("body", "", "83800-ICARUS")),
                ("c.toml", file("body", "", "OTHER")),
            ]
            .map(|(n, t)| (n.to_string(), t));
            let mut set = load_files(&files, "test", &crate::vehicles::builtin())
                .unwrap()
                .on_vehicle(&crate::vehicles::builtin(), Some("toyota"));
            assert_eq!(set.variants.len(), 2, "b and c are one module's two files");
            let mut asked = 0;
            let picked = set.pick_with(
                &mut |_| {
                    asked += 1;
                    Ok(None)
                },
                &|_| None,
                &|_| None,
            );
            assert_eq!(asked, 0, "nothing asked of 7C0");
            assert!(picked.asks.is_empty() && picked.notes.is_empty());
            assert!(set
                .modules
                .iter()
                .filter(|m| m.file != "a.toml")
                .all(|m| m.requests.is_empty()));
        }
    }

    /// ICA-184 review: two files on one module behind a gateway (the same request ID, address byte and answer ID) were
    /// both read before; now they are its variants, neither read until one is picked, and then that one alone.
    #[test]
    fn two_files_on_a_gateway_module_are_variants() {
        let body = |ident: &str| {
            format!(
                "format = 1\n[module]\nname = \"main body\"\ntx = 0x750\nrx = 0x758\next = 0x40\nkind = \"body\"\n\
                 identity = [{{ part = \"89221-ICARUS\" }}]\n\
                 [[request]]\nservice = 0x22\nident = {ident}\n\
                 [[request.value]]\nid = \"V{ident}\"\nname = \"v\"\nbyte = 0\nbits = 8\n"
            )
        };
        let files = [
            (
                "set.toml",
                "format = 1\nname = \"t\"\nmake = \"toyota\"\n[source]\nfrom = \"hand\"\n"
                    .to_string(),
            ),
            ("750.40.toml", body("0x2001")),
            ("750.40_758.toml", body("0x2002")),
        ]
        .map(|(n, t)| (n.to_string(), t));
        let mut set = load_files(&files, "test", &crate::vehicles::builtin())
            .unwrap()
            .on_vehicle(&crate::vehicles::builtin(), Some("toyota"));
        assert!(
            set.modules.iter().all(|m| m.requests.is_empty()),
            "neither read before a pick"
        );
        let picked = set.pick_with(&mut |_| Ok(None), &|_| None, &|at| {
            (at == (0x750, Some(0x40))).then(|| ("750.40_758.toml".to_string(), false))
        });
        assert!(picked.asks.is_empty(), "{picked:?}");
        let read: Vec<(String, u16)> = set
            .modules
            .iter()
            .flat_map(|m| m.requests.iter().map(|r| (m.file.clone(), r.ident)))
            .collect();
        assert_eq!(read, [("750.40_758.toml".to_string(), 0x2002)]);
    }

    /// ICA-268: an import keeps the requests of a module's alternative files (both were written empty, since nothing had
    /// picked one yet); the set read back still reads neither until one is picked.
    #[test]
    fn an_import_keeps_a_modules_alternative_files() {
        let command = |tester: &str, ident: &str| {
            format!(
                r#"{{"hdr": "750", "rax": "758", "eax": "40", "tst": "{tester}", "cmd": {{"22": "{ident}"}}, "freq": 1,
                  "signals": [{{"id": "V{ident}", "name": "v{ident}", "fmt": {{"len": 8}}}}]}}"#
            )
        };
        let text = format!(
            r#"{{"ecu": [], "commands": [{}, {}]}}"#,
            command("40", "2001"),
            command("F1", "2002")
        );
        let opts = icarus_core::moddata::obdb::Options {
            name: Some("t".into()),
            make: Some("toyota".into()),
            ..Default::default()
        };
        let mut imp = icarus_core::moddata::obdb::parse(&text, &opts).unwrap();
        let profiles = crate::vehicles::builtin();
        gate_imported(&mut imp, &profiles);
        assert_eq!(imp.modules.len(), 2);
        assert!(
            imp.modules.iter().all(|m| m.requests.len() == 1) && imp.left_out.is_empty(),
            "{:?}",
            imp.left_out
        );
        let gates = Gates::new(&profiles, &imp.modules, "toyota");
        let refused = gate(&mut imp.modules, &gates);
        assert_eq!(refused.len(), 2);
        assert!(imp.modules.iter().all(|m| m.requests.is_empty()));
    }

    /// ICA-276: a check stands for the value as it was then: its name, its request, its bytes and scaling. Laid out anew, or
    /// named as something else under the same ID, it is not checked until it is checked again; its notes, limits and
    /// decimals change nothing. What it was is kept in a file of its own (`CHECKS_FILE`), so an older Icarus reads the
    /// others as before; a mark from before that file stands.
    #[test]
    fn a_check_stands_only_for_the_value_it_was_made_on() {
        fn atf(r: &mut RequestDef) -> &mut ValueDef {
            r.values.iter_mut().find(|v| v.id == "SIM_ATF").unwrap()
        }
        let path = crate::test_home().join("ica276/Definitions/module-data.toml");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let (at, behind) = ((0x701, None), (0x750, Some(0x2A)));
        let r = atf_request();
        let mut s = State::default();
        s.check(at, &r, "SIM_ATF", Some("matched the gauge"), "2026-12-23");
        s.check(behind, &r, "SIM_ATF", None, "2026-12-23");
        s.save(&path).unwrap();
        for f in [path.clone(), gateway_path(&path)] {
            let text = std::fs::read_to_string(&f).unwrap();
            assert!(
                text.contains("SIM_ATF") && !text.contains("[[check]]"),
                "{text}"
            );
        }
        let mut s = State::load(&path).unwrap();
        assert_eq!(s.checks.len(), 2);
        assert!(s.checked(at, &r, "SIM_ATF").is_some());
        assert!(s.checked(behind, &r, "SIM_ATF").is_some());
        assert!(s.checked(at, &r, "SIM_OUT").is_none(), "never checked");
        assert!(s.checked((0x700, None), &r, "SIM_ATF").is_none());
        let mut same = r.clone();
        let v = atf(&mut same);
        (v.note, v.about, v.path) = ("a note".into(), "about".into(), "Oil".into());
        (v.decimals, v.min, v.max) = (Some(1), Some(-40.0), Some(200.0));
        assert!(s.checked(at, &same, "SIM_ATF").is_some());
        type Change = (&'static str, fn(&mut RequestDef));
        let others: [Change; 14] = [
            ("name", |r| atf(r).name = "engine oil temperature".into()),
            ("request", |r| r.ident += 1),
            ("byte", |r| atf(r).byte += 1),
            ("bit", |r| atf(r).bit = 1),
            ("bits", |r| atf(r).bits = 16),
            ("order", |r| atf(r).order = md::Order::LsbBytes),
            ("sign", |r| atf(r).signed = true),
            ("mul", |r| atf(r).mul = 0.5),
            ("bias", |r| atf(r).bias = 1.0),
            ("div", |r| atf(r).div = 2.0),
            ("add", |r| atf(r).add = -50.0),
            ("unit", |r| atf(r).unit = "°F".into()),
            ("kind", |r| atf(r).kind = md::ValueKind::Hex),
            ("states", |r| {
                atf(r).states.insert("0".into(), "cold".into());
            }),
        ];
        for (what, change) in others {
            let mut r = r.clone();
            change(&mut r);
            assert!(s.checked(at, &r, "SIM_ATF").is_none(), "{what}");
            // checked again as it is now: that one is, and the one before it no longer
            let mut again = s.clone();
            again.check(at, &r, "SIM_ATF", None, "2026-12-24");
            assert_eq!(again.checks.len(), 2, "{what}");
            assert!(again.checked(at, &r, "SIM_ATF").is_some(), "{what}");
            assert!(again.checked(at, &same, "SIM_ATF").is_none(), "{what}");
            assert!(again.checked(behind, &same, "SIM_ATF").is_some(), "{what}");
        }
        // with nothing kept of what they were, the file is gone and the marks stand for any layout, as before
        s.checks.clear();
        s.save(&path).unwrap();
        assert!(!checks_path(&path).exists());
        let s = State::load(&path).unwrap();
        atf(&mut same).add = -50.0;
        assert!(s.checked(at, &same, "SIM_ATF").is_some());
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    /// ICA-184: the files chosen for a vehicle's modules are kept in a file of their own beside its state
    /// (`VARIANTS_FILE`), a gateway module's with its address byte: the main file and the gateway file stay as an older
    /// Icarus reads them, the three read back as the state saved, a new choice replaces the old, and with none left the
    /// file is removed. A state written before (no file beside it) loads with no choice.
    #[test]
    fn variant_choices_are_kept_in_a_file_beside_the_state() {
        let path = crate::test_home().join("ica184/Definitions/module-data.toml");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let mut s = State {
            set: Some("variants".into()),
            ..Default::default()
        };
        s.record(
            ((0x750, Some(0x2A)), 0x22, 0x2021),
            &Outcome::Refused(0x31),
            "2026-12-01",
        );
        s.choose_variant((0x700, None), "700.toml", "2026-11-30", false);
        s.choose_variant((0x750, Some(0x40)), "750.40_758.toml", "2026-12-01", false);
        s.choose_variant((0x700, None), "700_708.toml", "2026-12-01", true);
        assert_eq!(
            s.variants.len(),
            2,
            "a new choice replaces the module's old one"
        );
        s.save(&path).unwrap();
        let main = std::fs::read_to_string(&path).unwrap();
        let gateway = std::fs::read_to_string(gateway_path(&path)).unwrap();
        let kept = std::fs::read_to_string(variants_path(&path)).unwrap();
        assert!(
            !main.contains("[[variant]]") && !gateway.contains("[[variant]]"),
            "{main}\n{gateway}"
        );
        assert!(
            kept.contains("[[variant]]\nmodule = 0x700\nfile = \"700_708.toml\"\nchosen = \"2026-12-01\"\nover_identity = true\n")
                && kept.contains("module = 0x750\next = 0x40\nfile = \"750.40_758.toml\""),
            "{kept}"
        );
        assert_eq!(State::load(&path).unwrap(), s);
        s.variants.clear();
        s.save(&path).unwrap();
        assert!(!variants_path(&path).exists());
        assert!(State::load(&path).unwrap().variants.is_empty());
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    /// ICA-305: a BMW's engine value is read on 6F1.12, its answer beginning with the tester's address; the airbag module, the
    /// body computer with the key functions and a module nothing names get no data read, though each would answer it.
    #[test]
    fn a_bmw_gives_its_engine_values_and_no_more() {
        let profiles = crate::vehicles::builtin();
        let gates = Gates::new(&profiles, &[], "bmw");
        let at = |ext: u8| {
            let mut m = md::parse_module(
                &format!(
                    "format = 1\n[module]\nname = \"module (6F1.{ext:02X})\"\ntx = 0x6F1\nrx = 0x6{ext:02X}\next = 0x{ext:02X}\n\
                     tester = 0xF1\n[[request]]\nservice = 0x22\nident = 0x4300\n[[request.value]]\nid = \"T\"\n\
                     name = \"coolant\"\nbyte = 0\nbits = 16\ndiv = 10\nadd = -273.15\n"
                ),
                "t",
            )
            .unwrap();
            let r = m.requests.remove(0);
            (m, r)
        };
        let mut link = Elm::connect(Box::new(SimCar::bmw())).unwrap();
        let mut read = |ext: u8| {
            let (m, r) = at(ext);
            let o = read_request(&mut link, &mut pacer(), &gates, &m, &r, &Scope::default());
            (o, link.take_sent())
        };
        let (o, _) = read(0x12);
        assert!(matches!(&o, Outcome::Values(v) if v.len() == 1), "{o:?}");
        for (ext, why) in [(0x01, "airbag"), (0x40, "immobilizer"), (0x5D, "not known")] {
            let (o, sent) = read(ext);
            assert!(
                matches!(&o, Outcome::Skipped(w) if w.contains(why)),
                "{ext:02X}: {o:?}"
            );
            assert!(sent.is_empty(), "{sent:?}");
        }
    }

    /// ICA-294: 7D2 is Hyundai's airbag module and Toyota's hybrid computer: read on a Toyota, fenced on every other make, on
    /// a Toyota's set used on another car, where the make is not known, where its file says airbag, and for every write.
    #[test]
    fn toyotas_hybrid_computer_is_read_where_hyundai_has_its_airbags() {
        let profiles = crate::vehicles::builtin();
        let why = |set: &str, vehicle: Option<&str>, extra: &str| {
            let m = module("0x7D2", extra);
            Gates::for_vehicle(&profiles, std::slice::from_ref(&m), set, vehicle).module_refused(&m)
        };
        assert_eq!(why("toyota", Some("toyota"), ""), None);
        let fenced = Some("airbag module: identity only".to_string());
        for (set, vehicle, extra) in [
            ("hyundai-kia", Some("hyundai-kia"), ""),
            ("toyota", Some("hyundai-kia"), ""),
            ("hyundai-kia", Some("toyota"), ""),
            ("toyota", None, ""),
            ("", None, ""),
            ("toyota", Some("toyota"), "kind = \"airbag\""),
        ] {
            assert_eq!(
                why(set, vehicle, extra),
                fenced,
                "{set} on {vehicle:?} {extra}"
            );
        }
        assert_eq!(
            Gates::write_caution(&profiles, Some("toyota"), 0x7D2, 0x7DA),
            Some(Caution::Airbag)
        );
    }

    /// ICA-294: each make's 29-bit modules are named, their answer IDs worked out, and the airbag module and the body
    /// computers that hold the keys get no data read.
    #[test]
    fn wide_modules_are_named_by_make() {
        let profiles = crate::vehicles::builtin();
        for (tx, rx) in [
            (0x18DA_10F1, 0x18DA_F110),
            (0x14DA_11F1, 0x142A_F111),
            (0x17FC_007B, 0x17FE_007B),
            (0x1DD0_1635, 0x1EC6_AE80),
            (0x1DD0_1801, 0x1F00_2E80),
            (0x1DD0_1A11, 0x1F42_2E80),
        ] {
            assert_eq!(crate::vehicles::wide_rx(tx), rx, "{tx:X}");
        }
        for (make, tx, open) in [
            ("vw-audi", 0x17FC_007B, true),
            ("vw-audi", 0x17FC_0011, false),
            ("gm", 0x14DA_11F1, true),
            ("gm", 0x14DA_40F1, false),
            ("volvo", 0x1DD0_1635, true),
            ("volvo", 0x1DD0_1C01, false), // the airbag module
            ("volvo", 0x1DD0_1A01, false), // the central module, which handles the keys
            ("honda", 0x18DA_60F1, true),
            ("honda", 0x18DA_53F1, false),
            ("renault", 0x18DA_DBF1, true),
        ] {
            let m = md::parse_module(
                &format!(
                    "format = 1\n[module]\nname = \"module\"\ntx = {tx:#X}\nrx = {:#X}\nids = \"can29\"\n",
                    crate::vehicles::wide_rx(tx)
                ),
                "t",
            )
            .unwrap();
            let why = Gates::for_vehicle(&profiles, std::slice::from_ref(&m), make, Some(make))
                .module_refused(&m);
            assert_eq!(why.is_none(), open, "{make} {tx:X}: {why:?}");
        }
    }
}
