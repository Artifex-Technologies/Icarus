//! Vehicle profiles: what Icarus knows about each make, kept as data (one TOML file per make in `crates/icarus-obd/vehicles`,
//! built in) so supporting another vehicle is a file, not code. Files in `~/.config/icarus/vehicles/` add makes or replace a
//! built-in one of the same name, so a module found on a vehicle can be written down without rebuilding Icarus.
//!
//! A profile names the VIN prefixes (world manufacturer identifiers) it covers and where its modules answer. The standard
//! OBD-II range (7E0-7E7) is in every profile.
//!
//! Every `[[module]]`, `[[test]]`, `[[setting]]` and `[[service]]` may say where it came from with `source` (ICA-177): a
//! document, a URL pinned to a version, or "learned by watching another tool on DATE, session FILE", which a learned entry
//! is given (`learning::source_of`). A maker's code in `[codes]` is its meaning as text, or one meaning or a list of them,
//! each with the vehicles it fits (`years`, `models`, `engines`) and its own `source` (a TSB, a maker's document):
//! `CodeMeaning`, chosen by the vehicle (`VehicleFit`). A profile without these fields reads as before; a field Icarus does
//! not know is still refused.
//!
//! The built-in profiles carry these fields in place. A user's file (`~/.config/icarus/vehicles/MAKE.toml`) never gets
//! them from Icarus: an older Icarus reads it refusing any field it does not know, and would then lose the whole file,
//! the key modules it fences among it. Where a user's entries came from and the fits of a user's codes go in a file of
//! their own beside it, `MAKE.more` (`More`), which an older Icarus never reads (it reads `*.toml` only); a learned entry
//! is written to the one and its source to the other (`add_learned_test` and its kind). A numeric setting (`number`,
//! ICA-186), which has no `values`, goes in `MAKE.more` too: one in `MAKE.toml` is left out when the profiles load, and
//! said.

use icarus_core::moddata::capture::BMW_TESTER;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    /// Required for a make of its own; a user file that adds to a built-in profile may leave it out.
    #[serde(default)]
    pub name: String,
    /// The VIN's first characters. All three name who built the car, which decides the profile before `makes` does: a Toyota
    /// 86 (JF1) is a Subaru inside.
    #[serde(default)]
    pub wmi: Vec<String>,
    /// The makes it is for, as NHTSA's table names them (`vinmodel::make`).
    #[serde(default)]
    pub makes: Vec<String>,
    #[serde(default)]
    pub notes: String,
    /// The make's modules keep bit maps of their KWP2000 local identifiers at `21 00`, `21 20`, `21 40`... (as I
    /// understand Toyota's do; `discover::local_map`): discovery walks those maps only on a make whose profile says so,
    /// since four bytes at local identifier 00 mean something else elsewhere. A user file can turn it on for a make.
    #[serde(default)]
    pub local_id_maps: bool,
    /// The airbag module this profile names is not where every model of the make has it, as far as its sources say: a module
    /// whose kind is not known could still be the airbag module (`moddata::Gates::unknown_kind`), as where none is named.
    #[serde(default)]
    pub airbag_elsewhere: bool,
    /// This make's modules answer on IDs where other makes' modules take requests (Nissan's ABS answers from 760, where Ford's
    /// and Mazda's is asked): its answer IDs are kept clear of on this make only (`uds::sweep_skips`, `uds::sweep_skips_on`).
    #[serde(default)]
    pub answers_shared: bool,
    #[serde(default, rename = "module")]
    pub modules: Vec<ModuleAddr>,
    /// Ranges of module request IDs (`[[range]]` entries), asked like modules.
    #[serde(default, rename = "range")]
    pub ranges: Vec<ModuleRange>,
    /// The maker's own trouble codes (`[codes]` table): code = meaning, or one meaning or a list with what each fits
    /// (`CodeMeaning`).
    #[serde(default, deserialize_with = "codes_from")]
    pub codes: BTreeMap<String, Vec<CodeMeaning>>,
    /// CAN IDs the maker's modules send on the bus without being asked (wheel speeds, the gear, the doors), by their hex
    /// ID: `[bus]` with `"0AA" = "wheel speeds"`; the Bus page shows the name beside the ID (`bus_names`).
    #[serde(default)]
    pub bus: BTreeMap<String, String>,
    /// What a public list says is at an address on some models (`[[listed]]` entries): a name to show, and nothing more
    /// (`Listed`).
    #[serde(default)]
    pub listed: Vec<Listed>,
    /// The models on which modules were seen answering at this profile's addresses (`[[answered]]` entries): the addresses
    /// count as checked there, and on no other model of the make (`Profile::for_vehicle`).
    #[serde(default)]
    pub answered: Vec<Answered>,
    /// Actuator tests (`[[test]]` entries; see `actuator`).
    #[serde(default, rename = "test")]
    pub tests: Vec<crate::actuator::TestDef>,
    /// Module settings (`[[setting]]` entries; see `settings`).
    #[serde(default, rename = "setting")]
    pub settings: Vec<crate::settings::SettingDef>,
    /// Service routines (`[[service]]` entries; see `service`).
    #[serde(default, rename = "service")]
    pub services: Vec<crate::service::ServiceDef>,
    /// The file's name without `.toml` (how `--make` picks it).
    #[serde(skip)]
    pub id: String,
    /// Built in, or the user's file.
    #[serde(skip)]
    pub source: String,
}

/// One meaning of a maker's trouble code (ICA-177): the text, the vehicles it fits (each list empty: any), and where it
/// came from. A code may have several, each for other vehicles (`[codes]` `P1234 = [{ meaning = "...", engines =
/// ["2GR-FKS"] }, ...]`); `meaning_for` picks by the vehicle.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CodeMeaning {
    pub meaning: String,
    /// Model years, inclusive `[from, to]` pairs.
    #[serde(default)]
    pub years: Vec<[u16; 2]>,
    /// Model names, matched as whole words in the vehicle's model ("Tacoma").
    #[serde(default)]
    pub models: Vec<String>,
    /// Engines, matched as whole words in the vehicle's engine as named in the garage ("2GR-FKS", "3.5L").
    #[serde(default)]
    pub engines: Vec<String>,
    /// Where the meaning came from: a TSB, a maker's document.
    #[serde(default)]
    pub source: String,
}

impl CodeMeaning {
    /// Whether it is limited to some vehicles (a list of years, models or engines).
    pub fn limited(&self) -> bool {
        !(self.years.is_empty() && self.models.is_empty() && self.engines.is_empty())
    }

    /// Whether it fits the vehicle `v`. A limit the vehicle's year, model or engine is not known for never fits: an
    /// unknown engine is no engine of a list. A model fits when its words begin the vehicle's name after the make
    /// (`model_words`); an engine, when its words are whole words anywhere in that name ("3.5L" and "V6" both fit
    /// "Tacoma 3.5L V6").
    pub fn fits(&self, v: &VehicleFit) -> bool {
        let engine = |list: &[String]| {
            list.is_empty()
                || v.name
                    .as_deref()
                    .is_some_and(|n| list.iter().any(|p| crate::moddata::model_fits(p, n)))
        };
        (self.years.is_empty()
            || v.year
                .is_some_and(|y| self.years.iter().any(|[a, b]| (*a..=*b).contains(&y))))
            && (self.models.is_empty() || self.model_match(v).is_some())
            && engine(&self.engines)
    }

    /// How many words of the vehicle's name its longest listed model matches, the name beginning with them; None when
    /// no listed model does. "Silverado 1500" matches "Silverado 1500 5.3L" with 2, "Tacoma" matches "Tacoma TRD 3.5L"
    /// with 1, and "F150" matches "F-150 XLT" with 1.
    pub fn model_match(&self, v: &VehicleFit) -> Option<usize> {
        let name = model_words(v.name.as_deref()?);
        self.models
            .iter()
            .map(|m| model_words(m))
            .filter(|m| !m.is_empty() && name.starts_with(m))
            .map(|m| m.len())
            .max()
    }
}

/// A name's words as models are compared: split at spaces, each word lowercase with anything not a letter or a digit
/// left out, so "F-150" and "F150" are one word alike.
fn model_words(s: &str) -> Vec<String> {
    s.split_whitespace()
        .map(|w| {
            w.chars()
                .filter(|c| c.is_alphanumeric())
                .collect::<String>()
                .to_lowercase()
        })
        .filter(|w| !w.is_empty())
        .collect()
}

/// What a maker's code meaning is chosen by: the vehicle's model year, and its name after the make, each None when not
/// known.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VehicleFit {
    pub year: Option<u16>,
    /// The vehicle's name in the garage after its year and make ("Corolla Cross 2.0L"): its model, then its engine.
    pub name: Option<String>,
}

impl VehicleFit {
    /// The vehicle with this VIN, as named in the garage (`garage::get`).
    pub fn of(vin: Option<&str>) -> VehicleFit {
        let named = vin.and_then(crate::garage::get);
        VehicleFit::with(vin, named.as_ref())
    }

    /// The vehicle with this VIN, named in the garage as `named` ("2022 Toyota Corolla Cross 2.0L": year, make, model,
    /// engine). The model year is the VIN's, its 30-year cycle settled by the named year (`vin::model_year`), else the
    /// named year; the name is what follows the make.
    pub fn with(vin: Option<&str>, named: Option<&crate::garage::Described>) -> VehicleFit {
        let name = named
            .map(|d| format!("{} {}", d.model, d.rest).trim().to_string())
            .filter(|n| !n.is_empty());
        VehicleFit {
            year: crate::vin::model_year(vin, named.and_then(|d| d.year)),
            name,
        }
    }
}

/// The meanings of `code` in profile `p` that fit the vehicle `v`: those limited to it where any is, else those for any
/// vehicle; of those limited by model, only those whose listed model matches the most of its name ("Corolla Cross" over
/// "Corolla" for a Corolla Cross). Empty when none fits (a code whose every meaning is limited, on a vehicle whose
/// engine is not known).
pub fn meaning_for<'p>(p: &'p Profile, code: &str, v: &VehicleFit) -> Vec<&'p CodeMeaning> {
    let fit: Vec<&CodeMeaning> = p
        .codes
        .get(&code.trim().to_uppercase())
        .into_iter()
        .flatten()
        .filter(|m| m.fits(v))
        .collect();
    let fit: Vec<&CodeMeaning> = if fit.iter().any(|m| m.limited()) {
        fit.into_iter().filter(|m| m.limited()).collect()
    } else {
        fit
    };
    let longest = fit.iter().filter_map(|m| m.model_match(v)).max();
    fit.into_iter()
        .filter(|m| m.models.is_empty() || m.model_match(v) == longest)
        .collect()
}

/// `[codes]` as written: each code's meaning as text, one table, or a list of tables (`CodeMeaning`); a field a meaning
/// does not know is refused, with the code named.
fn codes_from<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<BTreeMap<String, Vec<CodeMeaning>>, D::Error> {
    use serde::de::Error;
    let raw = BTreeMap::<String, toml::Value>::deserialize(d)?;
    let mut out = BTreeMap::new();
    for (code, v) in raw {
        let meanings = match v {
            toml::Value::String(text) => vec![CodeMeaning {
                meaning: text,
                ..Default::default()
            }],
            toml::Value::Array(list) => list
                .into_iter()
                .map(|m| m.try_into::<CodeMeaning>())
                .collect::<Result<_, _>>()
                .map_err(|e| D::Error::custom(format!("[codes] {code}: {e}")))?,
            table => vec![table
                .try_into::<CodeMeaning>()
                .map_err(|e| D::Error::custom(format!("[codes] {code}: {e}")))?],
        };
        out.insert(code, meanings);
    }
    Ok(out)
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ModuleAddr {
    /// The ID requests go to: an 11-bit CAN ID (up to 7FF), or a 29-bit one written with all eight digits (18DA30F1).
    pub tx: u32,
    /// The ID answers come from: tx + 8 on 11-bit CAN, and on 29-bit CAN 18DAF1xx for a request to 18DAxxF1 (ISO
    /// 15765-4's normal fixed addressing, the tester at F1), unless given.
    #[serde(default)]
    pub rx: Option<u32>,
    pub name: String,
    /// An extended address byte in front of each message (Toyota body modules behind 750, BMW).
    #[serde(default)]
    pub ext: Option<u8>,
    /// "hs-can" (the default, OBD pins 6 and 14) or another bus the adapter has to switch to ("ms-can" on older Fords).
    #[serde(default)]
    pub bus: Option<String>,
    /// What the module is, when the file says. "immobilizer", "smart-key", "certification", "power-source" and
    /// "steering-lock" fence it (`fence`): its identity is read and nothing else, and nothing is learned from it. Other
    /// words are kept as written.
    #[serde(default)]
    pub kind: String,
    /// True once Icarus has seen the module answer there on a real vehicle, whatever its model (`Profile::answered` is for
    /// one model only).
    #[serde(default)]
    pub checked: bool,
    /// Where the entry came from (`Profile`'s rule for `source`).
    #[serde(default)]
    pub source: String,
    /// The request ID of the module this one is, answering at another address (Toyota's engine computer at 700 for its own
    /// diagnostics and 7E0 for OBD-II): one module when the modules' VINs are counted (`vincheck`). In the built-in
    /// profiles only: Icarus never writes it into a user's file, which an older Icarus must still read.
    #[serde(default)]
    pub same_as: Option<u32>,
}

/// A module a public list names on some models of the make, which Icarus has not met (ICA-292). Only a name to show: such an
/// address is not among the modules a scan asks, and the gates count the module as unnamed, so one behind a gateway stays
/// at its identity read (`moddata::Gates`) until its file says what it is.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Listed {
    pub tx: u32,
    /// Its address byte, when it is behind a gateway.
    #[serde(default)]
    pub ext: Option<u8>,
    pub name: String,
    /// The models the list is of, in words.
    pub models: String,
    /// Where it came from (`Profile`'s rule for `source`).
    pub source: String,
}

/// Addresses of the profile's modules that answered on a real vehicle of one model (ICA-1).
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Answered {
    /// The model's name, matched as the first words of the vehicle's ("Tacoma").
    pub model: String,
    /// The request IDs that answered, each one of the profile's own modules.
    pub modules: Vec<u32>,
}

impl Listed {
    /// "listed as smart key (Toyota bZ4X; from SOURCE)".
    pub fn says(&self) -> String {
        format!(
            "listed as {} ({}; from {})",
            self.name, self.models, self.source
        )
    }
}

impl Profile {
    /// The profile for the vehicle with this VIN: the addresses seen answering on its model are checked ones. Its model is
    /// the one it has in the garage, else the one its VIN names; with neither, nothing more is checked.
    pub fn for_vehicle(&self, vin: Option<&str>) -> Profile {
        self.for_model(crate::garage::model(vin).as_deref())
    }

    /// `for_vehicle` by the model's name.
    fn for_model(&self, model: Option<&str>) -> Profile {
        let mut p = self.clone();
        let name = model_words(model.unwrap_or_default());
        for a in &self.answered {
            let words = model_words(&a.model);
            if words.is_empty() || !name.starts_with(&words) {
                continue;
            }
            for m in &mut p.modules {
                m.checked |= m.ext.is_none() && !m.on_ms_can() && a.modules.contains(&m.tx);
            }
        }
        p
    }

    /// What a public list says is at this address, where the profile itself names no module there.
    pub fn listed_at(&self, tx: u32, ext: Option<u8>) -> Option<&Listed> {
        if self.modules.iter().any(|m| m.tx == tx && m.ext == ext) {
            return None;
        }
        self.listed.iter().find(|l| l.tx == tx && l.ext == ext)
    }
}

/// The answer IDs the profile `p` marks as one module (`ModuleAddr::same_as`): (this one's, the other's), the other's by
/// its own entry where the profile has one, else its request ID's usual answer ID.
pub fn aliases(p: &Profile) -> Vec<(u32, u32)> {
    p.modules
        .iter()
        .filter(|m| m.ext.is_none())
        .filter_map(|m| {
            let to = m.same_as?;
            let other = p
                .modules
                .iter()
                .find(|o| o.tx == to && o.ext.is_none())
                .map(ModuleAddr::rx)
                .unwrap_or_else(|| {
                    ModuleAddr {
                        tx: to,
                        rx: None,
                        name: String::new(),
                        ext: None,
                        bus: None,
                        kind: String::new(),
                        checked: false,
                        source: String::new(),
                        same_as: None,
                    }
                    .rx()
                });
            Some((m.rx(), other))
        })
        .collect()
}

/// ISO 15765-4's 29-bit physical request IDs (normal fixed addressing): 18DA, the module's address, the tester's (F1).
pub const FIXED29: u32 = 0x18DA_0000;

/// Whether `id` is a 29-bit request in ISO 15765-4's normal fixed form, 18DAxxF1 (and not to the tester's own address).
pub fn is_fixed29_request(id: u32) -> bool {
    id & 0xFFFF_00FF == FIXED29 | 0xF1 && (id >> 8) & 0xFF != 0xF1
}

impl ModuleAddr {
    pub fn rx(&self) -> u32 {
        self.rx.unwrap_or(if self.tx > 0x7FF {
            wide_rx(self.tx)
        } else {
            // on BMW's tester ID the module's address says where it answers
            match self.ext {
                Some(a) if self.tx == BMW_TESTER => 0x600 | u32::from(a),
                _ => self.tx + 8,
            }
        })
    }

    /// A 29-bit module (its request ID above 7FF).
    pub fn is_29bit(&self) -> bool {
        self.tx > 0x7FF
    }

    /// On Ford's medium-speed CAN (OBD pins 3 and 11), which the adapter has to switch to.
    pub fn on_ms_can(&self) -> bool {
        self.bus
            .as_deref()
            .is_some_and(|b| b.eq_ignore_ascii_case("ms-can"))
    }

    /// Why a link that reaches `r` cannot reach this module, if it cannot: a bus it cannot switch to, or an ID width the
    /// vehicle's CAN does not carry to it.
    pub fn unreachable(&self, r: crate::link::Reach) -> Option<&'static str> {
        let other_bus = self
            .bus
            .as_deref()
            .is_some_and(|b| !b.eq_ignore_ascii_case("hs-can"));
        if other_bus && !self.on_ms_can() {
            Some("on a CAN bus Icarus does not know how to switch to")
        } else if self.on_ms_can() && !r.ms_can {
            Some(
                "on Ford's medium-speed CAN (OBD pins 3 and 11): it needs an adapter that switches to that bus (an \
                 OBDLink, with an STN chip), and this one cannot",
            )
        } else if self.on_ms_can() && self.is_29bit() {
            Some("a 29-bit ID on the medium-speed CAN, where Icarus asks on 11-bit IDs only")
        } else if !self.on_ms_can() && self.is_29bit() && !r.can29 && r.switch29 {
            None // reached by switching the adapter to 29-bit CAN and back (`Bus::Can29`, ICA-64)
        } else if !self.on_ms_can() && self.is_29bit() && !r.can29 {
            Some("a 29-bit ID, and this vehicle's CAN carries 11-bit IDs to this adapter")
        } else if !self.on_ms_can() && !self.is_29bit() && !r.can11 {
            Some("an 11-bit ID, and this vehicle's CAN carries 29-bit IDs to this adapter (or it is not CAN)")
        } else {
            None
        }
    }
}

/// A range of request IDs a make uses for its modules, each answered a fixed distance away (GM's body modules: requests
/// 240-24F, answers 400 higher). A scan of that make asks each one; they count as unchecked addresses.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ModuleRange {
    /// The first and last request IDs (11-bit).
    pub from: u32,
    pub to: u32,
    /// How far above its request ID each module answers (8 unless given).
    #[serde(default = "eight")]
    pub answer_offset: u32,
    /// What the modules there are ("body module"); each is named this and its ID.
    pub name: String,
}

fn eight() -> u32 {
    8
}

impl ModuleRange {
    /// Each module address the range covers.
    pub fn modules(&self) -> Vec<ModuleAddr> {
        (self.from..=self.to)
            .map(|tx| ModuleAddr {
                tx,
                rx: Some(tx + self.answer_offset),
                name: format!("{} {tx:03X}", self.name),
                ext: None,
                bus: None,
                kind: String::new(),
                checked: false,
                source: String::new(),
                same_as: None,
            })
            .collect()
    }
}

const BUILTIN: &[(&str, &str)] = &[
    ("generic", include_str!("../vehicles/generic.toml")),
    ("toyota", include_str!("../vehicles/toyota.toml")),
    ("subaru", include_str!("../vehicles/subaru.toml")),
    ("ford", include_str!("../vehicles/ford.toml")),
    ("gm", include_str!("../vehicles/gm.toml")),
    ("stellantis", include_str!("../vehicles/stellantis.toml")),
    ("honda", include_str!("../vehicles/honda.toml")),
    ("nissan", include_str!("../vehicles/nissan.toml")),
    ("hyundai-kia", include_str!("../vehicles/hyundai-kia.toml")),
    ("mazda", include_str!("../vehicles/mazda.toml")),
    ("vw-audi", include_str!("../vehicles/vw-audi.toml")),
    ("bmw", include_str!("../vehicles/bmw.toml")),
    ("mitsubishi", include_str!("../vehicles/mitsubishi.toml")),
    ("volvo", include_str!("../vehicles/volvo.toml")),
    ("mercedes", include_str!("../vehicles/mercedes.toml")),
    (
        "jaguar-land-rover",
        include_str!("../vehicles/jaguar-land-rover.toml"),
    ),
    ("porsche", include_str!("../vehicles/porsche.toml")),
    ("suzuki", include_str!("../vehicles/suzuki.toml")),
    ("renault", include_str!("../vehicles/renault.toml")),
    (
        "peugeot-citroen",
        include_str!("../vehicles/peugeot-citroen.toml"),
    ),
];

/// Why `tx`/`rx` are not a module's CAN IDs, if they are not: both 11-bit (up to 7FF), or both 29-bit written with all
/// eight digits (01000000-1FFFFFFF: a 29-bit ID's top byte is its priority, 18 in 18DAxxF1, so a shorter number is a
/// mistyped 11-bit ID), and a 29-bit request whose answer ID does not follow from it (`wide_rx`) names it.
fn ids_refused(m: &ModuleAddr) -> Option<String> {
    let wide = |id: u32| (0x0100_0000..=0x1FFF_FFFF).contains(&id);
    let ok = match (m.tx, m.rx()) {
        (t, r) if t <= 0x7FF && r <= 0x7FF => true,
        (t, r) if wide(t) && wide(r) => {
            // (GM's, VW's and Volvo's forms are known too: `wide_rx`)
            m.rx.is_some() || is_fixed29_request(t) || matches!(t >> 16, 0x14DA | 0x17FC | 0x1DD0)
        }
        _ => false,
    };
    (!ok).then(|| {
        format!(
            "{} uses {:X}/{:X}, not 11-bit CAN IDs (up to 7FF) or 29-bit ones (eight digits, such as 18DA30F1; one outside \
             the 18DAxxF1 form gives its rx)",
            m.name,
            m.tx,
            m.rx()
        )
    })
}

/// One profile from TOML text, checked: IDs must be 11-bit or 29-bit CAN IDs (`ids_refused`), a range's 11-bit and at
/// most 64 long, VIN prefixes 2-3 characters.
pub fn parse(id: &str, source: &str, text: &str) -> Result<Profile, String> {
    let mut p: Profile = toml::from_str(text).map_err(|e| format!("{source}: {e}"))?;
    for m in &p.modules {
        if let Some(why) = ids_refused(m) {
            return Err(format!("{source}: {why}"));
        }
    }
    for r in &p.ranges {
        if r.from > r.to || r.to - r.from >= 64 || r.to + r.answer_offset > 0x7FF {
            return Err(format!(
                "{source}: the range \"{}\" ({:X}-{:X}, answers {:X} higher) should be at most 64 11-bit IDs, answered \
                 on 11-bit IDs",
                r.name, r.from, r.to, r.answer_offset
            ));
        }
    }
    for a in &p.answered {
        if model_words(&a.model).is_empty() {
            return Err(format!("{source}: an [[answered]] entry names no model"));
        }
    }
    for (id, name) in &p.bus {
        if bus_id(id).is_none() || name.trim().is_empty() {
            return Err(format!(
                "{source}: [bus] {id:?} = {name:?} should be a CAN ID in hex (3 digits, or 8 for 29-bit) and a name"
            ));
        }
    }
    for t in &p.tests {
        if let Some(why) = t.refused() {
            return Err(format!("{source}: test \"{}\" refused: {why}", t.name));
        }
    }
    for s in &p.settings {
        if let Some(why) = s.refused() {
            return Err(format!("{source}: setting \"{}\" refused: {why}", s.name));
        }
    }
    for s in &p.services {
        if let Some(why) = s.refused() {
            return Err(format!("{source}: service \"{}\" refused: {why}", s.name));
        }
    }
    for w in &p.wmi {
        if !(2..=3).contains(&w.len()) || !w.chars().all(|c| c.is_ascii_alphanumeric()) {
            return Err(format!(
                "{source}: VIN prefix {w:?} should be 2 or 3 letters or digits"
            ));
        }
    }
    check_codes(source, &p.codes)?;
    p.wmi = p.wmi.iter().map(|w| w.to_uppercase()).collect();
    p.codes = std::mem::take(&mut p.codes)
        .into_iter()
        .map(|(k, v)| (k.trim().to_uppercase(), v))
        .collect();
    p.id = id.to_string();
    p.source = source.to_string();
    Ok(p)
}

/// Every code's meanings are there, with text, and years from the first to the last.
fn check_codes(source: &str, codes: &BTreeMap<String, Vec<CodeMeaning>>) -> Result<(), String> {
    for (code, meanings) in codes {
        for m in meanings {
            if m.meaning.trim().is_empty() {
                return Err(format!("{source}: [codes] {code}: a meaning with no text"));
            }
            if m.years.iter().any(|[a, b]| a > b) {
                return Err(format!(
                    "{source}: [codes] {code}: years run from the first to the last ([2016, 2023])"
                ));
            }
        }
        if meanings.is_empty() {
            return Err(format!("{source}: [codes] {code}: no meaning"));
        }
    }
    Ok(())
}

/// A user's `MAKE.more` beside `MAKE.toml` (ICA-177): where its entries came from, and codes with what they fit, which an
/// older Icarus would refuse in `MAKE.toml` itself. Applied to the make's profile once every file is in (`load`), so it
/// can name a built-in entry as well.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct More {
    #[serde(default, rename = "source")]
    pub sources: Vec<SourceOf>,
    #[serde(default, deserialize_with = "codes_from")]
    pub codes: BTreeMap<String, Vec<CodeMeaning>>,
    /// Settings an older Icarus would refuse in `MAKE.toml`: a numeric setting (`number`, ICA-186), which has no
    /// `values`. Added to the make's profile (in place of one of the same name), fenced and checked as any setting.
    #[serde(default, rename = "setting")]
    pub settings: Vec<crate::settings::SettingDef>,
    /// Tests and service routines for a module behind a gateway (`ext`, ICA-275), as its settings above: an Icarus from
    /// before ICA-274 refuses a file that holds one.
    #[serde(default, rename = "test")]
    pub tests: Vec<crate::actuator::TestDef>,
    #[serde(default, rename = "service")]
    pub services: Vec<crate::service::ServiceDef>,
}

/// One `[[source]]` of a `MAKE.more`: the entry (`of` "module" by its `tx` and `ext`, or "test", "setting" or "service"
/// by its `name`) and where it came from.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SourceOf {
    pub of: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub tx: Option<u32>,
    #[serde(default)]
    pub ext: Option<u8>,
    pub source: String,
}

/// The side file beside a user's profile file for make `id`.
pub fn more_path(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.more"))
}

/// A `MAKE.more` from its text, checked.
pub fn parse_more(source: &str, text: &str) -> Result<More, String> {
    let mut m: More = toml::from_str(text).map_err(|e| format!("{source}: {e}"))?;
    for s in &m.sources {
        let named = match s.of.as_str() {
            "module" => s.tx.is_some(),
            "test" | "setting" | "service" => !s.name.trim().is_empty(),
            other => {
                return Err(format!(
                    "{source}: a [[source]] of {other:?}: module, test, setting or service"
                ))
            }
        };
        if !named {
            return Err(format!(
                "{source}: a [[source]] of a {} names no {}",
                s.of,
                if s.of == "module" { "tx" } else { "name" }
            ));
        }
    }
    for s in &m.settings {
        if let Some(why) = s.refused() {
            return Err(format!("{source}: setting \"{}\" refused: {why}", s.name));
        }
        if let Some(why) = name_refused(&s.name) {
            return Err(format!("{source}: setting {:?}: {why}", s.name));
        }
    }
    let rest = (m.tests.iter().map(|t| ("test", &t.name, t.refused())))
        .chain((m.services.iter()).map(|s| ("service", &s.name, s.refused())));
    for (what, name, refused) in rest {
        if let Some(why) = refused {
            return Err(format!("{source}: {what} \"{name}\" refused: {why}"));
        }
        if let Some(why) = name_refused(name) {
            return Err(format!("{source}: {what} {name:?}: {why}"));
        }
    }
    check_codes(source, &m.codes)?;
    m.codes = std::mem::take(&mut m.codes)
        .into_iter()
        .map(|(k, v)| (k.trim().to_uppercase(), v))
        .collect();
    Ok(m)
}

/// Applies a `MAKE.more` to the make's profile: each source to the entry it names (one it names that is not there is
/// said), each code in place of the profile's.
fn apply_more(p: &mut Profile, more: More, file: &str) -> Vec<String> {
    let mut problems = Vec::new();
    // its entries first, so a source in the same file can name one
    for s in more.settings {
        match p.settings.iter_mut().find(|b| b.name == s.name) {
            Some(b) => *b = s,
            None => p.settings.push(s),
        }
    }
    for t in more.tests {
        match p.tests.iter_mut().find(|b| b.name == t.name) {
            Some(b) => *b = t,
            None => p.tests.push(t),
        }
    }
    for s in more.services {
        match p.services.iter_mut().find(|b| b.name == s.name) {
            Some(b) => *b = s,
            None => p.services.push(s),
        }
    }
    for s in more.sources {
        let slots: Vec<&mut String> = match s.of.as_str() {
            "module" => p
                .modules
                .iter_mut()
                .filter(|m| Some(m.tx) == s.tx && m.ext == s.ext)
                .map(|m| &mut m.source)
                .collect(),
            "test" => p
                .tests
                .iter_mut()
                .filter(|t| t.name == s.name)
                .map(|t| &mut t.source)
                .collect(),
            "setting" => p
                .settings
                .iter_mut()
                .filter(|t| t.name == s.name)
                .map(|t| &mut t.source)
                .collect(),
            _ => p
                .services
                .iter_mut()
                .filter(|t| t.name == s.name)
                .map(|t| &mut t.source)
                .collect(),
        };
        let found = slots.len();
        for slot in slots {
            *slot = s.source.clone();
        }
        if found == 0 {
            problems.push(format!(
                "{file}: a source for the {} {} names no entry of the {} profile",
                s.of,
                match s.tx {
                    Some(tx) => format!("{tx:03X}"),
                    None => format!("{:?}", s.name),
                },
                p.id
            ));
        }
    }
    p.codes.extend(more.codes);
    problems
}

pub fn builtin() -> Vec<Profile> {
    BUILTIN
        .iter()
        .map(|(id, text)| {
            parse(id, "built in", text).expect("built-in vehicle profiles parse (tested)")
        })
        .collect()
}

/// `$XDG_CONFIG_HOME/icarus/vehicles` (or `~/.config/...`).
pub fn user_dir() -> Option<PathBuf> {
    crate::folders::config().map(|c| c.join("vehicles"))
}

/// The built-in profiles plus the user's files (a user file replaces the built-in one of the same name). A broken user file
/// is reported and left out; it never stops Icarus. A test, setting or service routine aimed at a key module any profile
/// names (`fence`) is left out too, and reported, whatever it calls itself.
pub fn load(dir: Option<&Path>) -> (Vec<Profile>, Vec<String>) {
    let mut all = builtin();
    let mut problems = Vec::new();
    let mut files: Vec<PathBuf> = dir
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .collect();
    files.sort();
    for f in files {
        let id = f
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let parsed = std::fs::read_to_string(&f)
            .map_err(|e| format!("{}: {e}", f.display()))
            .and_then(|t| parse(&id, &f.display().to_string(), &t));
        // a numeric setting (ICA-186) in my MAKE.toml: an older Icarus refuses the whole file for it (an unknown field,
        // no values), and the key modules it fences with it; it goes in MAKE.more. Left out here, and said, so the
        // rest of the file (its fence among it) still loads
        let parsed = parsed.map(|mut p| {
            p.settings.retain(|s| {
                let numeric = s.number.is_some() || s.values.is_empty();
                if numeric {
                    problems.push(format!(
                        "{}: setting \"{}\": a numeric setting goes in {id}.more beside {id}.toml, which an older \
                         Icarus must still read (left out)",
                        f.display(),
                        s.name
                    ));
                }
                !numeric
            });
            p
        });
        match parsed {
            Ok(p) => match all.iter_mut().find(|q| q.id == p.id) {
                Some(q) => merge(q, p),
                None if p.name.is_empty() => {
                    problems.push(format!("{}: a new make needs a name", f.display()))
                }
                None => all.push(p),
            },
            Err(e) => problems.push(e),
        }
    }
    // a user's side files (ICA-177), once every profile file is in: a broken one is said and left out, its profile
    // loaded all the same
    let mut mores: Vec<PathBuf> = dir
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "more"))
        .collect();
    mores.sort();
    for f in mores {
        let id = f.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let shown = f.display().to_string();
        let more = std::fs::read_to_string(&f)
            .map_err(|e| format!("{shown}: {e}"))
            .and_then(|t| parse_more(&shown, &t));
        match (more, all.iter_mut().find(|q| q.id == id)) {
            (Ok(m), Some(p)) => problems.extend(apply_more(p, m, &shown)),
            (Ok(_), None) => problems.push(format!("{shown}: no vehicle profile is named {id:?}")),
            (Err(e), _) => problems.push(e),
        }
    }
    // once every file is in: an entry aimed at a key module any profile names is left out, and said
    let fence = crate::fence::Fence::of(&all);
    if !fence.is_empty() {
        for p in &mut all {
            let refused = fenced_entries(p, &fence);
            if refused.is_empty() {
                continue;
            }
            p.tests
                .retain(|t| fence.refuses_at(t.at(), t.rx().into()).is_none());
            p.settings
                .retain(|s| fence.refuses_at(s.at(), s.rx().into()).is_none());
            p.services
                .retain(|s| fence.refuses_at(s.at(), s.rx().into()).is_none());
            problems.extend(
                refused
                    .into_iter()
                    .map(|why| format!("{}: {why} (left out)", p.source)),
            );
        }
    }
    // and an entry the airbag caution keeps off (ICA-200): on a make whose profile names no airbag module on 11-bit CAN,
    // a test, setting or routine aimed at a module the profile does not name could be aimed at the airbag module
    let cautioned: Vec<(usize, Vec<Cautioned>)> = all
        .iter()
        .enumerate()
        .map(|(i, p)| (i, cautioned_entries(p, &all)))
        .filter(|(_, c)| !c.is_empty())
        .collect();
    for (i, refused) in cautioned {
        let p = &mut all[i];
        let out = |what: &str, name: &str| refused.iter().any(|r| r.0 == what && r.1 == name);
        p.tests.retain(|t| !out("test", &t.name));
        p.settings.retain(|s| !out("setting", &s.name));
        p.services.retain(|s| !out("service", &s.name));
        problems.extend(
            refused.iter().map(|(what, name, why)| {
                format!("{}: {what} \"{name}\": {why} (left out)", p.source)
            }),
        );
    }
    (all, problems)
}

/// An entry the airbag caution keeps off: ("test", "setting" or "service"; its name; why).
type Cautioned = (&'static str, String, String);

/// Each test, setting and service routine of `p` that the airbag caution keeps off on its make (ICA-200,
/// `moddata::Gates::write_caution` with `all` the profiles): (what, its name, why).
fn cautioned_entries(p: &Profile, all: &[Profile]) -> Vec<Cautioned> {
    let tests = p.tests.iter().map(|t| ("test", &t.name, t.at(), t.rx()));
    let settings = p
        .settings
        .iter()
        .map(|s| ("setting", &s.name, s.at(), s.rx()));
    let services = p
        .services
        .iter()
        .map(|s| ("service", &s.name, s.at(), s.rx()));
    tests
        .chain(settings)
        .chain(services)
        .filter_map(|(what, name, at, rx)| {
            caution_words(all, Some(&p.id), at, rx).map(|why| (what, name.clone(), why))
        })
        .collect()
}

/// Why a test, setting or routine aimed at the module at `at`, answering from `rx`, on a vehicle of `make` is refused by
/// what the profiles say (ICA-200: `moddata::Gates::write_caution_at`), if it is. An entry at a gateway's ID that names no
/// address byte is refused too (ICA-275): it names none of the modules there.
pub fn caution_words(
    profiles: &[Profile],
    make: Option<&str>,
    at: crate::fence::At,
    rx: u16,
) -> Option<String> {
    use crate::moddata::Caution;
    let tx = u32::from(at.id);
    let own = make.and_then(|m| profiles.iter().find(|p| p.id.eq_ignore_ascii_case(m)));
    if let (None, Some(p)) = (at.ext, own) {
        let here = |ext: bool| {
            p.modules
                .iter()
                .any(|m| m.tx == tx && m.ext.is_some() == ext)
        };
        if here(true) && !here(false) {
            return Some(format!(
                "refused: {at} is a gateway with several modules behind it, and the entry does not say which (ext, the \
                 module's address byte)"
            ));
        }
    }
    match crate::moddata::Gates::write_caution_at(profiles, make, (tx, at.ext), rx.into())? {
        Caution::Airbag => Some(format!(
            "refused: a vehicle profile names {at} as an airbag or occupant-detection module, and Icarus never \
             tests it, changes its settings or runs a routine in it"
        )),
        Caution::Unknown(why) => Some(crate::folders::words(&format!(
            "{why}; Icarus tests, changes settings of and runs routines in a module of unknown kind only once the \
             vehicle profile names it (a [[module]] in ~/.config/icarus/vehicles/)"
        ))),
    }
}

/// The airbag caution at the moment of a write (ICA-200), for an actuator test, a setting or a service routine aimed at
/// the module at `at`, answering from `rx` (`what` says which, for the action log): the vehicle's make is the one its VIN, read now,
/// picks from the profiles as they stand (`current`); where the VIN reads blank (or unreadable, on a connection that
/// read blank), the bench make kept on this connection (ICA-222, `benchmake`), which must agree with a VIN that names
/// one; with neither the make is not known, so a module of unknown kind is refused. Only the VIN is read; nothing is
/// sent to the module.
pub fn caution_holds(
    link: &mut dyn crate::link::Link,
    at: crate::fence::At,
    rx: u16,
    what: &str,
) -> Result<(), String> {
    let profiles = current();
    let make = crate::benchmake::for_write(link, &profiles, &format!("{what} on {at}"))?;
    match caution_words(&profiles, make.make.as_deref(), at, rx) {
        None => Ok(()),
        Some(why) => {
            let why = if make.make.is_none() {
                format!("{why}; {}", make.words())
            } else {
                why
            };
            crate::audit::log(&format!(
                "{what} on {at} refused: what the module is, is not known, or it is the airbag module"
            ));
            Err(why)
        }
    }
}

/// The profiles as they stand: the built-in ones and the home folder's (`load(user_dir())`), read again when the last
/// reading is more than a few seconds old. In this crate's tests, the test's own (`profiles_for_test`) or the built-in
/// ones: tests never read the home folder.
#[cfg(not(test))]
pub fn current() -> Vec<Profile> {
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    static LAST: Mutex<Option<(Instant, Vec<Profile>)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, p)) = last.as_ref() {
        if at.elapsed() < Duration::from_secs(5) {
            return p.clone();
        }
    }
    let p = load(user_dir().as_deref()).0;
    *last = Some((Instant::now(), p.clone()));
    p
}

/// In tests: the test's own profiles (`profiles_for_test`), else the built-in ones.
#[cfg(test)]
pub fn current() -> Vec<Profile> {
    FOR_TEST
        .with(|t| t.borrow().clone())
        .unwrap_or_else(builtin)
}

#[cfg(test)]
thread_local! {
    static FOR_TEST: std::cell::RefCell<Option<Vec<Profile>>> = const { std::cell::RefCell::new(None) };
}

/// Sets this test thread's profiles (None: the built-in ones again).
#[cfg(test)]
pub(crate) fn profiles_for_test(p: Option<Vec<Profile>>) {
    FOR_TEST.with(|t| *t.borrow_mut() = p);
}

/// Each test, setting and service routine of `p` aimed at a key module of `fence`, with the reason.
fn fenced_entries(p: &Profile, fence: &crate::fence::Fence) -> Vec<String> {
    let tests = p.tests.iter().map(|t| ("test", &t.name, t.at(), t.rx()));
    let settings = p
        .settings
        .iter()
        .map(|s| ("setting", &s.name, s.at(), s.rx()));
    let services = p
        .services
        .iter()
        .map(|s| ("service", &s.name, s.at(), s.rx()));
    tests
        .chain(settings)
        .chain(services)
        .filter_map(|(what, name, at, rx)| {
            fence
                .refuses_at(at, rx.into())
                .map(|why| format!("{what} \"{name}\" {why}"))
        })
        .collect()
}

/// A user file adds to the built-in profile of the same name: its name and notes (when given) replace, VIN prefixes and
/// codes add, a module at the same address or a test of the same name replaces, others add.
fn merge(base: &mut Profile, user: Profile) {
    if !user.name.is_empty() {
        base.name = user.name;
    }
    if !user.notes.is_empty() {
        base.notes = user.notes;
    }
    base.local_id_maps |= user.local_id_maps;
    base.airbag_elsewhere |= user.airbag_elsewhere;
    base.answers_shared |= user.answers_shared;
    for w in user.wmi {
        if !base.wmi.contains(&w) {
            base.wmi.push(w);
        }
    }
    for m in user.makes {
        if !base.makes.contains(&m) {
            base.makes.push(m);
        }
    }
    for m in user.modules {
        match base
            .modules
            .iter_mut()
            .find(|b| b.tx == m.tx && b.ext == m.ext && b.on_ms_can() == m.on_ms_can())
        {
            Some(b) => *b = m,
            None => base.modules.push(m),
        }
    }
    for r in user.ranges {
        match base.ranges.iter_mut().find(|b| b.from == r.from) {
            Some(b) => *b = r,
            None => base.ranges.push(r),
        }
    }
    base.codes.extend(user.codes);
    base.bus.extend(user.bus);
    base.answered.extend(user.answered);
    for l in user.listed {
        match base
            .listed
            .iter_mut()
            .find(|b| b.tx == l.tx && b.ext == l.ext)
        {
            Some(b) => *b = l,
            None => base.listed.push(l),
        }
    }
    for t in user.tests {
        match base.tests.iter_mut().find(|b| b.name == t.name) {
            Some(b) => *b = t,
            None => base.tests.push(t),
        }
    }
    for t in user.settings {
        match base.settings.iter_mut().find(|b| b.name == t.name) {
            Some(b) => *b = t,
            None => base.settings.push(t),
        }
    }
    // service routines too (they were dropped: a routine learned on a built-in make never loaded)
    for t in user.services {
        match base.services.iter_mut().find(|b| b.name == t.name) {
            Some(b) => *b = t,
            None => base.services.push(t),
        }
    }
    base.source = user.source;
}

/// The fields a user's profile file may hold, as an Icarus from before ICA-177 reads it (refusing any other): the file's
/// own, then each table's.
const OLD_FIELDS: &[(&str, &[&str])] = &[
    (
        "",
        &[
            "name",
            "wmi",
            "notes",
            "local_id_maps",
            "module",
            "range",
            "codes",
            "bus",
            "test",
            "setting",
            "service",
        ],
    ),
    (
        "module",
        &["tx", "rx", "name", "ext", "bus", "kind", "checked"],
    ),
    ("range", &["from", "to", "answer_offset", "name"]),
    (
        "test",
        &[
            "name",
            "module",
            "rx",
            "protocol",
            "id",
            "control",
            "on",
            "scale",
            "conditions",
            "max_seconds",
            "warning",
            "watch",
            "checked",
        ],
    ),
    (
        "setting",
        &[
            "name",
            "module",
            "rx",
            "protocol",
            "id",
            "values",
            "mask",
            "extended",
            "conditions",
            "note",
            "checked",
        ],
    ),
    (
        "service",
        &[
            "name",
            "module",
            "rx",
            "routine",
            "params",
            "extended",
            "results",
            "conditions",
            "max_seconds",
            "wired",
            "warning",
            "checked",
        ],
    ),
];

/// Why `text`, written into a user's profile file, would make an older Icarus refuse the whole file, if it would: a field
/// it does not know (`source`, `same_as`), or a `[codes]` or `[bus]` value that is not plain text (a code with fits or a
/// source, even one with only its meaning in a table). Checked on the TOML as written, not as this Icarus reads it.
fn old_shape(text: &str) -> Option<String> {
    let t: toml::Table = toml::from_str(text).ok()?;
    let known = |table: &str| {
        OLD_FIELDS
            .iter()
            .find(|(n, _)| *n == table)
            .map(|(_, f)| *f)
    };
    for k in t.keys() {
        if !known("").unwrap_or_default().contains(&k.as_str()) {
            return Some(format!("the field {k:?}"));
        }
    }
    for (table, fields) in OLD_FIELDS.iter().filter(|(n, _)| !n.is_empty()) {
        let entries = match t.get(*table) {
            Some(toml::Value::Array(a)) => {
                a.iter().filter_map(|v| v.as_table()).collect::<Vec<_>>()
            }
            _ => Vec::new(),
        };
        for e in entries {
            if let Some(k) = e.keys().find(|k| !fields.contains(&k.as_str())) {
                return Some(format!("a [[{table}]]'s field {k:?}"));
            }
            // an older Icarus needs a setting's values: a numeric one (ICA-186) has none
            if *table == "setting" && !e.contains_key("values") {
                return Some("a [[setting]] without values (a numeric setting)".into());
            }
        }
    }
    for table in ["codes", "bus"] {
        if let Some(toml::Value::Table(m)) = t.get(table) {
            if let Some((k, _)) = m.iter().find(|(_, v)| !v.is_str()) {
                return Some(format!("[{table}] {k} as more than its text"));
            }
        }
    }
    None
}

/// Adds a learned test to the user's file for this make (`add_test_to_user_file`), and its `source` (the session it was
/// learned in) to the side file beside it (`keep_source_in`), so the file itself stays one an older Icarus reads.
pub fn add_learned_test(profile_id: &str, t: &crate::actuator::TestDef) -> Result<Added, String> {
    let entry = crate::bus::to_toml(t);
    add_learned_in(profile_id, &entry, ("test", &t.name, &t.source), user_dir)
}

/// `add_learned_test` for a setting.
pub fn add_learned_setting(
    profile_id: &str,
    s: &crate::settings::SettingDef,
) -> Result<Added, String> {
    let entry = crate::settings::to_toml(s);
    add_learned_in(
        profile_id,
        &entry,
        ("setting", &s.name, &s.source),
        user_dir,
    )
}

/// A learned entry added to my file: where, and why its source was not kept beside it, if it was not.
#[derive(Clone, Debug, PartialEq)]
pub struct Added {
    pub path: PathBuf,
    /// "its source not kept: ..." (a side file that does not read, or cannot be written): the entry is added all the
    /// same, so asking again would only find its name taken.
    pub warning: Option<String>,
}

/// An entry added to the user's file (`add_entry_in`), then its source (`of`: kind, name, source) kept beside it. Once
/// the entry is in, nothing fails: a source that cannot be kept is said as a warning.
fn add_learned_in(
    profile_id: &str,
    entry: &str,
    (kind, name, source): (&str, &str, &str),
    dir: impl FnOnce() -> Option<PathBuf>,
) -> Result<Added, String> {
    let path = add_entry_in(profile_id, entry, dir)?;
    let warning = (!source.trim().is_empty())
        .then(|| {
            let folder = path.parent().ok_or("no config folder".to_string())?;
            keep_source_in(folder, profile_id, kind, name.trim(), source)
        })
        .and_then(|r| r.err())
        .map(|why| format!("its source not kept: {why}"));
    Ok(Added { path, warning })
}

/// Keeps where the entry `name` of `kind` came from in the side file of make `profile_id` in `dir` (`MAKE.more`), written
/// whole or not at all; a side file that does not read is left as it is, and nothing is added.
fn keep_source_in(
    dir: &Path,
    profile_id: &str,
    kind: &str,
    name: &str,
    source: &str,
) -> Result<(), String> {
    crate::guest::writes("a learned entry's source")?;
    let p = more_path(dir, profile_id);
    let shown = p.display().to_string();
    let mut text = match std::fs::read_to_string(&p) {
        Ok(t) => {
            parse_more(&shown, &t).map_err(|e| format!("{e}; the file was left as it is"))?;
            t
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => format!(
            "# Where the entries of {profile_id}.toml came from, and codes with what they fit: kept apart from it, which \
             an older Icarus must still read.\n"
        ),
        Err(e) => return Err(format!("{shown}: {e}; the file was left as it is, nothing added")),
    };
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text += &format!(
        "\n[[source]]\nof = {}\nname = {}\nsource = {}\n",
        toml_string(kind),
        toml_string(name),
        toml_string(source)
    );
    parse_more(&shown, &text)?;
    write_replacing(&p, &text)
}

/// Adds a setting (a `[[setting]]` entry) to the user's file for this make, as `add_test_to_user_file` does a test.
pub fn add_setting_to_user_file(profile_id: &str, entry: &str) -> Result<PathBuf, String> {
    add_test_to_user_file(profile_id, entry)
}

/// Adds a learned service routine (ICA-220) to the user's file for this make as a `[[service]]` entry, as
/// `add_test_to_user_file` does a test: unchecked, with the learner's cautious conditions kept
/// (`service::ServiceDef::as_learned`: engine off, parked, 30 s at most, the extended session, a cable). Refused before
/// the home folder is touched, like a test or a setting: a routine aimed at an airbag module, at a key module (`fence`),
/// or at a module of unknown kind on a make whose profile names no airbag module (ICA-200).
pub fn add_service_to_user_file(
    profile_id: &str,
    s: &crate::service::ServiceDef,
) -> Result<Added, String> {
    add_service_in(profile_id, s, user_dir)
}

/// `add_service_to_user_file` with the folder given by `dir` (asked for only once every check has passed).
fn add_service_in(
    profile_id: &str,
    s: &crate::service::ServiceDef,
    dir: impl FnOnce() -> Option<PathBuf>,
) -> Result<Added, String> {
    crate::guest::writes("a learned entry")?;
    let s = s.as_learned();
    if s.name.is_empty() {
        return Err("the routine needs a name".into());
    }
    let entry = crate::service::to_toml(&s);
    add_learned_in(profile_id, &entry, ("service", &s.name, &s.source), dir)
}

/// Adds a test (a `[[test]]` entry; any entry, checked the same way) to the user's file for this make, creating the file if
/// needed: it then adds to the built-in profile of the same name. The entry is checked before anything is written.
pub fn add_test_to_user_file(profile_id: &str, entry: &str) -> Result<PathBuf, String> {
    add_entry_in(profile_id, entry, user_dir)
}

/// `add_test_to_user_file` with the folder given by `dir`: every check on the entry comes before it is asked for.
fn add_entry_in(
    profile_id: &str,
    entry: &str,
    dir: impl FnOnce() -> Option<PathBuf>,
) -> Result<PathBuf, String> {
    // nothing learned on a guest's vehicle goes into my files (ICA-172): asked first, before the entry is read
    crate::guest::writes("a learned entry")?;
    if profile_id.is_empty()
        || !profile_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
    {
        return Err(format!("bad profile name {profile_id:?}"));
    }
    let new = parse(
        profile_id,
        "the new entry",
        &format!("name = \"check\"\n{entry}"),
    )?;
    // an entry for a module behind a gateway goes in the side file (ICA-275): an older Icarus would refuse the whole
    // MAKE.toml for its address byte, and lose the key modules it fences
    let behind = (new.tests.iter().map(|t| t.at()))
        .chain(new.settings.iter().map(|s| s.at()))
        .chain(new.services.iter().map(|s| s.at()))
        .any(|at| at.ext.is_some());
    // nothing an older Icarus would refuse goes into my file (ICA-177): a source, or a code with fits, goes in MAKE.more
    if let Some(what) = old_shape(entry).filter(|_| !behind) {
        return Err(format!(
            "the new entry: {what} goes in {profile_id}.more beside {profile_id}.toml (or not at all), which an older \
             Icarus must still read"
        ));
    }
    if let Some(why) = fenced_entries(&new, &crate::fence::current())
        .into_iter()
        .next()
    {
        return Err(format!("the new entry: {why}"));
    }
    // a learned entry on a make whose profile names no airbag module, aimed at a module it does not name (ICA-200)
    let profiles = current();
    if let Some((what, name, why)) = cautioned_entries(&new, &profiles).into_iter().next() {
        return Err(format!("the new entry: {what} \"{name}\": {why}"));
    }
    // a name with a control or format character (a zero-width space, a soft hyphen) reads like another name
    if let Some(why) = names_of(&new).into_iter().find_map(|(what, n)| {
        name_refused(&n).map(|why| format!("the new entry: {what} {n:?}: {why}"))
    }) {
        return Err(why);
    }
    // a name the make's profile already uses for that kind: merging replaces by name, so one would drop the other
    if let Some(p) = profiles.iter().find(|p| p.id == profile_id) {
        let source = if p.source == "built in" {
            format!("Icarus's built-in {profile_id} profile")
        } else {
            p.source.clone()
        };
        name_taken(&new, p, &source)?;
    }
    let dir = dir().ok_or("no config folder")?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let own = dir.join(format!("{profile_id}.toml"));
    let p = if behind {
        more_path(&dir, profile_id)
    } else {
        own.clone()
    };
    // only a file that is not there yet starts from the header: one that cannot be read (not UTF-8, no permission) is
    // left as it is, never overwritten
    let mut text = match std::fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && behind => format!(
            "# What {profile_id}.toml cannot hold, since an older Icarus must still read it: entries for modules behind a \
             gateway, numeric settings, where entries came from.\n"
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => format!(
            "# My additions to Icarus's {profile_id} profile (merged into the built-in one).\n"
        ),
        Err(e) => {
            return Err(format!(
                "{}: {e}; the file was left as it is, nothing added",
                p.display()
            ))
        }
    };
    // the files as they are now (the profiles above may be a few seconds old)
    let source = p.display().to_string();
    if behind {
        let more = parse_more(&source, &text)?;
        let have = Profile {
            tests: more.tests,
            settings: more.settings,
            services: more.services,
            ..Default::default()
        };
        name_taken(&new, &have, &source)?;
        if let Ok(t) = std::fs::read_to_string(&own) {
            let shown = own.display().to_string();
            name_taken(&new, &parse(profile_id, &shown, &t)?, &shown)?;
        }
    } else {
        name_taken(&new, &parse(profile_id, &source, &text)?, &source)?;
    }
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text.push('\n');
    text.push_str(entry);
    if behind {
        parse_more(&source, &text)?;
    } else {
        parse(profile_id, &source, &text)?;
    }
    write_replacing(&p, &text)?;
    Ok(p)
}

/// Each test's, setting's (and its values') and service routine's name in `p`: (what, the name).
fn names_of(p: &Profile) -> Vec<(&'static str, String)> {
    let mut n: Vec<(&'static str, String)> =
        p.tests.iter().map(|t| ("test", t.name.clone())).collect();
    for s in &p.settings {
        n.push(("setting", s.name.clone()));
        n.extend(s.values.keys().map(|k| ("setting value", k.clone())));
    }
    n.extend(p.services.iter().map(|s| ("service", s.name.clone())));
    n
}

/// Why a name is refused, if it is: empty, or with a control character or an invisible format character in it.
pub fn name_refused(name: &str) -> Option<String> {
    if name.trim().is_empty() {
        return Some("a name is needed".into());
    }
    // Unicode's format characters (category Cf): invisible, or changing the text's direction
    let format = |c: char| {
        matches!(c as u32,
            0xAD | 0x600..=0x605 | 0x61C | 0x6DD | 0x70F | 0x890..=0x891 | 0x8E2 | 0x180E | 0x200B..=0x200F
            | 0x202A..=0x202E | 0x2060..=0x2064 | 0x2066..=0x206F | 0xFEFF | 0xFFF9..=0xFFFB | 0x110BD
            | 0x110CD | 0x13430..=0x1343F | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0001 | 0xE0020..=0xE007F)
    };
    let bad = name.chars().find(|c| c.is_control() || format(*c))?;
    Some(format!(
        "a name may not hold a control or invisible character (U+{:04X}): type it again with letters, digits and spaces",
        bad as u32
    ))
}

/// Refuses a new entry whose name (trimmed, in any case) an entry of the same kind in `have` already uses.
fn name_taken(new: &Profile, have: &Profile, source: &str) -> Result<(), String> {
    let same = |a: &str, b: &str| a.trim().to_lowercase() == b.trim().to_lowercase();
    let taken = |what: &str, name: &str| -> Result<(), String> {
        Err(format!(
            "the new entry: the {what} name \"{}\" is taken by a {what} in {source}: give it another name",
            name.trim()
        ))
    };
    for t in &new.tests {
        if have.tests.iter().any(|h| same(&h.name, &t.name)) {
            return taken("test", &t.name);
        }
    }
    for s in &new.settings {
        if have.settings.iter().any(|h| same(&h.name, &s.name)) {
            return taken("setting", &s.name);
        }
    }
    for s in &new.services {
        if have.services.iter().any(|h| same(&h.name, &s.name)) {
            return taken("service", &s.name);
        }
    }
    Ok(())
}

/// Writes `text` to `p` whole or not at all: into a new file of this process in the same folder, flushed to the disk,
/// then renamed over `p` and the folder synced, so a crash or a full disk midway leaves the old file as it was. Shared by
/// the files Icarus rewrites (a vehicle profile here, a vehicle's maintenance log in maintenance.rs).
pub(crate) fn write_replacing(p: &Path, text: &str) -> Result<(), String> {
    // a vehicle profile, a fuel log, a maintenance log: none is written in a guest session (ICA-172)
    crate::guest::writes(p.file_name().and_then(|n| n.to_str()).unwrap_or("the file"))?;
    icarus_core::platform::replace(p, text).map_err(|e| format!("{}: {e}", p.display()))
}

/// `s` as a TOML basic string, with TOML's own escapes (not Rust's `{:?}`, whose `\0` and `\u{200b}` TOML rejects): a
/// value or a quoted key in the entries Icarus writes.
pub fn toml_string(s: &str) -> String {
    let mut t = String::with_capacity(s.len() + 2);
    t.push('"');
    for c in s.chars() {
        match c {
            '"' => t.push_str("\\\""),
            '\\' => t.push_str("\\\\"),
            '\n' => t.push_str("\\n"),
            '\t' => t.push_str("\\t"),
            '\r' => t.push_str("\\r"),
            c if (c as u32) < 0x20 || c as u32 == 0x7F => {
                t.push_str(&format!("\\u{:04X}", c as u32))
            }
            c => t.push(c),
        }
    }
    t.push('"');
    t
}

/// The profile for a VIN: the one that lists its whole maker's code (positions 1-3), else the one for the make NHTSA's
/// table gives it, else the one with the first two characters.
pub fn for_vin<'a>(profiles: &'a [Profile], vin: &str) -> Option<&'a Profile> {
    let v = vin.trim().to_uppercase();
    let starts = |len: usize| {
        profiles.iter().find(|p| {
            p.wmi
                .iter()
                .any(|w| w.len() == len && v.starts_with(w.as_str()))
        })
    };
    let by_make = || {
        let make = crate::vinmodel::make(&v)?;
        profiles.iter().find(|p| p.is_for(make))
    };
    starts(3).or_else(by_make).or_else(|| starts(2))
}

impl Profile {
    /// Whether it is for `make`, however its words are joined ("land-rover", "Land Rover").
    fn is_for(&self, make: &str) -> bool {
        let plain = |m: &str| m.replace('-', " ").to_lowercase();
        self.makes.iter().any(|m| plain(m) == plain(make))
    }
}

/// A profile by its file name, else the one for the make `text`, else the only one whose name contains it.
pub fn find<'a>(profiles: &'a [Profile], text: &str) -> Result<&'a Profile, String> {
    let t = text.to_lowercase();
    let named = profiles.iter().find(|p| p.id == t);
    if let Some(p) = named.or_else(|| profiles.iter().find(|p| p.is_for(&t))) {
        return Ok(p);
    }
    let hits: Vec<&Profile> = profiles
        .iter()
        .filter(|p| p.name.to_lowercase().contains(&t))
        .collect();
    match hits.len() {
        1 => Ok(hits[0]),
        0 => Err(format!(
            "no vehicle profile matches {text:?} (icarus vehicles lists them)"
        )),
        _ => Err(format!(
            "{text:?} matches {}; use the file name",
            hits.iter()
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// The actuator tests for a vehicle: its profile's, and the simulated vehicle's own when it is the simulation.
pub fn tests_for(profile: Option<&Profile>, vin: Option<&str>) -> Vec<crate::actuator::TestDef> {
    let mut v: Vec<_> = profile.map(|p| p.tests.clone()).unwrap_or_default();
    if vin == Some(crate::sim::VIN) {
        v.extend(crate::sim::tests());
    }
    v
}

/// The service routines for a vehicle: its profile's, and the simulated vehicle's own when it is the simulation.
pub fn services_for(
    profile: Option<&Profile>,
    vin: Option<&str>,
) -> Vec<crate::service::ServiceDef> {
    let mut v: Vec<_> = profile.map(|p| p.services.clone()).unwrap_or_default();
    if vin == Some(crate::sim::VIN) {
        v.extend(crate::sim::services());
    }
    v
}

/// The module settings for a vehicle: its profile's, and the simulated vehicle's own when it is the simulation.
pub fn settings_for(
    profile: Option<&Profile>,
    vin: Option<&str>,
) -> Vec<crate::settings::SettingDef> {
    let mut v: Vec<_> = profile.map(|p| p.settings.clone()).unwrap_or_default();
    if vin == Some(crate::sim::VIN) {
        v.extend(crate::sim::settings());
    }
    v
}

/// Why `tx` may not be used as one module's request ID, if it may not: 7DF and IDs outside 700-7F7
/// (`actuator::not_one_module`), and any answer ID the profiles know (7E8-7EF and every module's `rx`, `uds::sweep_skips`):
/// a request sent there would look like that module's own answer. `obd module`, `obd data` and the module-data loader all
/// ask here.
pub fn request_id_refused(tx: u32, profiles: &[Profile]) -> Option<String> {
    if tx > 0x7FF {
        // 29-bit: only ISO 15765-4's physical requests, 18DAxxF1; 18DB33F1 is the broadcast every module hears
        if !is_fixed29_request(tx) {
            return Some(format!(
                "refused: {tx:08X} is not a 29-bit module request ID (18DAxxF1)"
            ));
        }
    } else if let Some(why) = crate::actuator::not_one_module(tx as u16) {
        return Some(why);
    }
    if crate::uds::sweep_skips(profiles).contains(&tx) {
        return Some(format!(
            "refused: {tx:03X} is a module's answer ID; a request sent there would look like that module's own answer"
        ));
    }
    None
}

/// A `[bus]` key's CAN ID: three hex digits (11-bit, up to 7FF) or eight (29-bit).
fn bus_id(key: &str) -> Option<u32> {
    let id = u32::from_str_radix(key, 16).ok()?;
    match key.len() {
        3 if id <= 0x7FF => Some(id),
        8 if (0x0100_0000..=0x1FFF_FFFF).contains(&id) => Some(id),
        _ => None,
    }
}

/// What the CAN IDs a bus watch sees are, as far as Icarus knows (ICA-17): OBD-II's broadcast and answer IDs, then those of
/// the make's profile (each module's request and answer ID, its ranges, and its `[bus]` table), the profile's names last
/// so they win. A module behind a gateway shares the gateway's IDs, so those name the gateway's modules together.
pub fn bus_names(p: Option<&Profile>) -> BTreeMap<u32, String> {
    let mut n = BTreeMap::new();
    n.insert(0x7DF, "OBD-II request to every module".to_string());
    n.insert(0x18DB_33F1, "OBD-II request to every module".to_string());
    for i in 0..8u32 {
        n.insert(0x7E0 + i, format!("OBD-II request to module {}", i + 1));
        n.insert(0x7E8 + i, format!("OBD-II answer from module {}", i + 1));
    }
    let Some(p) = p else { return n };
    let mut behind: BTreeMap<(u32, u32), Vec<&str>> = BTreeMap::new();
    for m in &p.modules {
        let bus = if m.on_ms_can() {
            " (medium-speed CAN)"
        } else {
            ""
        };
        if m.ext.is_some() {
            behind.entry((m.tx, m.rx())).or_default().push(&m.name);
        } else {
            n.insert(m.tx, format!("request to {}{bus}", m.name));
            n.insert(m.rx(), format!("answer from {}{bus}", m.name));
        }
    }
    for ((tx, rx), names) in behind {
        let names = names.join(", ");
        n.insert(
            tx,
            format!("requests to the modules behind {tx:03X} ({names})"),
        );
        n.insert(
            rx,
            format!("answers from the modules behind {tx:03X} ({names})"),
        );
    }
    for r in &p.ranges {
        for tx in r.from..=r.to {
            n.insert(tx, format!("request to {} {tx:03X}", r.name));
            n.insert(
                tx + r.answer_offset,
                format!("answer from {} {tx:03X}", r.name),
            );
        }
    }
    for (key, name) in &p.bus {
        if let Some(id) = bus_id(key) {
            n.insert(id, name.trim().to_string());
        }
    }
    n
}

/// Every module address a profile names: its modules and the ones its ranges cover.
pub fn named(p: &Profile) -> Vec<ModuleAddr> {
    p.modules
        .iter()
        .cloned()
        .chain(p.ranges.iter().flat_map(ModuleRange::modules))
        .collect()
}

/// Where a module asked on the 29-bit ID `tx` answers from: 18DA<module><tester> from 18DA<tester><module>, GM's 14DA from
/// 142A the same way, VW's 17FC00xx from 17FE00xx, and Volvo's 1DD0 and a module's number from 1C000E80 with that number
/// 13 bits up (each pair in OBDb's Volvo sets is so: 1DD01635 and 1EC6AE80).
pub fn wide_rx(tx: u32) -> u32 {
    let swapped = ((tx & 0xFF) << 8) | ((tx >> 8) & 0xFF);
    match tx >> 16 {
        0x14DA => 0x142A_0000 | swapped,
        0x17FC => 0x17FE_0000 | (tx & 0xFFFF),
        0x1DD0 => 0x1C00_0E80 | (tx & 0xFFFF) << 13,
        _ => (tx & 0xFFFF_0000) | swapped,
    }
}

/// OBD-II's own modules on 11-bit CAN: 7E0-7E7.
fn obd_range() -> Vec<ModuleAddr> {
    (0..8u32)
        .map(|i| ModuleAddr {
            tx: 0x7E0 + i,
            rx: None,
            name: match i {
                0 => "engine (ECM/PCM)".into(),
                1 => "transmission (TCM)".into(),
                n => format!("OBD module {}", n + 1),
            },
            ext: None,
            bus: None,
            kind: String::new(),
            checked: false,
            source: String::new(),
            same_as: None,
        })
        .collect()
}

/// Where to look: the OBD-II range (7E0-7E7), then the profile's own modules and ranges (a profile entry for an OBD ID
/// renames it).
pub fn candidates(p: &Profile) -> Vec<ModuleAddr> {
    with_profile(obd_range(), p)
}

/// `candidates` for a vehicle whose OBD-II uses `protocol`: on 29-bit CAN, OBD-II's own modules are the engine and the
/// transmission at their usual 29-bit addresses (18DA10F1 and 18DA18F1, answered from 18DAF110 and 18DAF118) instead of
/// 7E0-7E7.
pub fn candidates_on(p: &Profile, protocol: crate::elm::Protocol) -> Vec<ModuleAddr> {
    if !crate::link::Reach::of(protocol).can29 {
        return candidates(p);
    }
    let obd = [(0x10, "engine (ECM/PCM)"), (0x18, "transmission (TCM)")]
        .into_iter()
        .map(|(a, name): (u32, &str)| ModuleAddr {
            tx: FIXED29 | a << 8 | 0xF1,
            rx: None,
            name: name.into(),
            ext: None,
            bus: None,
            kind: String::new(),
            checked: false,
            source: String::new(),
            same_as: None,
        })
        .collect();
    with_profile(obd, p)
}

fn with_profile(mut v: Vec<ModuleAddr>, p: &Profile) -> Vec<ModuleAddr> {
    for m in named(p) {
        match v.iter_mut().find(|c| {
            c.tx == m.tx && c.ext.is_none() && m.ext.is_none() && c.on_ms_can() == m.on_ms_can()
        }) {
            Some(c) => *c = m,
            None => v.push(m),
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review of ICA-220: what adding an entry to the user's file refuses, each with nothing written. A name of the same
    /// kind already used by the make's profile (trimmed, in any case), whether the profiles as loaded hold it or only the
    /// file on the disk does, since merging replaces by name and one entry would drop the other; a name with a control
    /// or invisible character; and a file that cannot be read (not UTF-8), which is left exactly as it was rather than
    /// started again from the header. A write goes through a new file renamed into place (none left behind).
    #[test]
    fn adding_refuses_a_taken_name_an_invisible_character_and_an_unreadable_file() {
        use crate::service::ServiceDef;
        let dir = crate::TestDir::new("vehicles-review220");
        crate::fence::fence_for_test(Some(crate::fence::Fence::default()));
        let verified = "[[service]]\nname = \"Throttle relearn\"\nmodule = 0x7E0\nroutine = 0x0101\nchecked = true\n";
        let file = dir.join("toyota.toml");
        std::fs::write(&file, verified).unwrap();
        let learned = ServiceDef {
            name: "  throttle RELEARN ".into(),
            module: 0x7E0,
            rx: None,
            ext: None,
            routine: 0xFF00,
            params: vec![],
            extended: true,
            results: true,
            conditions: vec![],
            max_seconds: 30,
            wired: true,
            warning: String::new(),
            checked: false,
            source: String::new(),
        };
        let asked = std::cell::Cell::new(0);
        let folder = || {
            asked.set(asked.get() + 1);
            Some(dir.to_path_buf())
        };
        // 1. the profiles as loaded know the verified routine: refused before the folder is asked for
        profiles_for_test(Some(load(Some(&dir)).0));
        let why = add_service_in("toyota", &learned, folder).unwrap_err();
        assert!(
            why.contains("the service name \"throttle RELEARN\" is taken"),
            "{why}"
        );
        assert_eq!(asked.get(), 0);
        // only the file knows it (the profiles a few seconds old): refused once it is read, nothing written
        profiles_for_test(None);
        let why = add_service_in("toyota", &learned, folder).unwrap_err();
        assert!(
            why.contains("is taken") && why.contains("toyota.toml"),
            "{why}"
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), verified);
        // a test or a setting of that name is another kind: added
        let test = "[[test]]\nname = \"Throttle relearn\"\nmodule = 0x7E0\nprotocol = \"uds\"\nid = 0x2001\n";
        add_entry_in("toyota", test, folder).unwrap();
        let (all, problems) = load(Some(&dir));
        assert!(problems.is_empty(), "{problems:?}");
        let t = find(&all, "toyota").unwrap();
        assert_eq!(
            (t.services.len(), t.services[0].checked, t.tests.len()),
            (1, true, 1),
            "the verified routine is still there"
        );
        // and a second test of that name is refused
        let why = add_entry_in("toyota", test, folder).unwrap_err();
        assert!(
            why.contains("the test name \"Throttle relearn\" is taken"),
            "{why}"
        );
        let before = std::fs::read_to_string(&file).unwrap();

        // 4. control and invisible characters in a name: written as TOML reads them, then refused in words
        for s in [
            "a\0b",
            "Oil\u{200B}reset",
            "soft\u{AD}hyphen",
            "two\nlines",
            "quote \" and \\ back",
            "tab\there",
        ] {
            let back: toml::Table = toml::from_str(&format!("x = {}", toml_string(s))).unwrap();
            assert_eq!(back["x"].as_str(), Some(s), "{s:?}");
            // as a quoted key (a setting's value names) too
            let back: toml::Table = toml::from_str(&format!("{} = 1", toml_string(s))).unwrap();
            assert!(back.contains_key(s), "{s:?}");
        }
        assert_eq!(toml_string("a\0b"), "\"a\\u0000b\"");
        assert_eq!(toml_string("q\"\\"), "\"q\\\"\\\\\"");
        asked.set(0);
        for (name, at) in [
            ("Oil\u{200B}reset", "U+200B"),
            ("soft\u{AD}hyphen", "U+00AD"),
            ("nul\0here", "U+0000"),
            ("Right\u{202E}left", "U+202E"),
        ] {
            let s = ServiceDef {
                name: name.into(),
                ..learned.clone()
            };
            let why = add_service_in("toyota", &s, folder).unwrap_err();
            assert!(
                why.contains("control or invisible character") && why.contains(at),
                "{name:?}: {why}"
            );
            let t = crate::bus::to_toml(&crate::actuator::TestDef {
                name: name.into(),
                ..crate::sim::tests().remove(0)
            });
            let why = add_entry_in("toyota", &t, folder).unwrap_err();
            assert!(why.contains(at), "{name:?}: {why}");
            let mut setting = crate::sim::settings().remove(0);
            setting.name = name.into();
            let why =
                add_entry_in("toyota", &crate::settings::to_toml(&setting), folder).unwrap_err();
            assert!(why.contains(at), "{name:?}: {why}");
            // a value's name too
            let mut setting = crate::sim::settings().remove(0);
            let (k, v) = setting.values.pop_first().unwrap();
            setting.values.insert(format!("{k}{name}"), v);
            let why =
                add_entry_in("toyota", &crate::settings::to_toml(&setting), folder).unwrap_err();
            assert!(
                why.contains("setting value") && why.contains(at),
                "{name:?}: {why}"
            );
        }
        assert_eq!(asked.get(), 0, "refused before the folder was asked for");
        // a plain name in a quote is fine
        let quoted = ServiceDef {
            name: "Idle \"base\" relearn".into(),
            ..learned.clone()
        };
        add_service_in("toyota", &quoted, folder).unwrap();
        let (all, _) = load(Some(&dir));
        assert!(find(&all, "toyota")
            .unwrap()
            .services
            .iter()
            .any(|s| s.name == "Idle \"base\" relearn"));
        let before_bytes = std::fs::read(&file).unwrap();
        assert_ne!(before_bytes, before.as_bytes());

        // 2. a file that is not UTF-8: left exactly as it was, the error said
        let mut broken = before_bytes.clone();
        broken.extend(b"# caf\xE9\n");
        std::fs::write(&file, &broken).unwrap();
        let other = ServiceDef {
            name: "Oil life reset".into(),
            routine: 0x0203,
            ..learned.clone()
        };
        let why = add_service_in("toyota", &other, folder).unwrap_err();
        assert!(
            why.contains("toyota.toml") && why.contains("left as it is"),
            "{why}"
        );
        assert_eq!(std::fs::read(&file).unwrap(), broken, "not overwritten");
        // a missing file starts from the header
        std::fs::remove_file(&file).unwrap();
        add_service_in("toyota", &other, folder).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(
            text.starts_with("# My additions") && text.contains("Oil life reset"),
            "{text}"
        );
        // no new file left beside it
        let left: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(left, ["toyota.toml"]);
        crate::fence::fence_for_test(None);
    }

    /// ICA-220: a learned routine goes into the user's file (a scratch folder here) as an unchecked `[[service]]` entry
    /// with the learner's cautious conditions, even when they were loosened on the way; one aimed at an airbag module, a
    /// key module, or a module of unknown kind on a make whose profile names no airbag module is refused before the
    /// folder is even asked for, and nothing is written.
    #[test]
    fn a_learned_routine_is_added_to_the_users_file_or_refused() {
        use crate::actuator::Condition;
        use crate::service::ServiceDef;
        let dir = crate::TestDir::new("vehicles-ica220");
        profiles_for_test(None);
        crate::fence::fence_for_test(Some(crate::fence::Fence::default()));
        let learned = ServiceDef {
            name: "  Throttle relearn ".into(),
            module: 0x7E0,
            rx: None,
            ext: None,
            routine: 0xFF00,
            params: vec![0x01, 0x02],
            extended: true,
            results: true,
            conditions: vec![Condition::EngineOff, Condition::Stationary],
            max_seconds: 30,
            wired: true,
            warning: "Learned by watching another tool.".into(),
            checked: false,
            source: String::new(),
        };
        // loosened on the way (by hand, or a later change): the entry is as cautious as the learner made it
        let loose = ServiceDef {
            conditions: vec![Condition::EngineRunning],
            max_seconds: 120,
            extended: false,
            wired: false,
            checked: true,
            ..learned.clone()
        };
        let asked = std::cell::Cell::new(0);
        let folder = || {
            asked.set(asked.get() + 1);
            Some(dir.to_path_buf())
        };
        let p = add_service_in("toyota", &loose, folder).unwrap().path;
        assert_eq!((p.clone(), asked.get()), (dir.join("toyota.toml"), 1));
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(
            text.contains("[[service]]\nname = \"Throttle relearn\""),
            "{text}"
        );
        let (all, problems) = load(Some(&dir));
        assert!(problems.is_empty(), "{problems:?}");
        let s = find(&all, "toyota")
            .unwrap()
            .services
            .iter()
            .find(|s| s.name == "Throttle relearn")
            .unwrap()
            .clone();
        assert_eq!(
            (
                s.module,
                s.routine,
                s.params.clone(),
                s.results,
                s.warning.clone()
            ),
            (
                0x7E0,
                0xFF00,
                vec![0x01, 0x02],
                true,
                learned.warning.clone()
            )
        );
        assert_eq!(
            (
                s.conditions.clone(),
                s.max_seconds,
                s.extended,
                s.wired,
                s.checked
            ),
            (
                vec![Condition::EngineOff, Condition::Stationary],
                30,
                true,
                true,
                false
            )
        );
        assert_eq!(s, learned.as_learned());
        // a second routine adds to the same file
        let reset = ServiceDef {
            name: "Learned: routine 0203 on 7E0".into(),
            routine: 0x0203,
            ..learned.clone()
        };
        add_service_in("toyota", &reset, folder).unwrap();
        let (all, _) = load(Some(&dir));
        assert_eq!(find(&all, "toyota").unwrap().services.len(), 2);
        let before = std::fs::read_to_string(&p).unwrap();

        // refused, and the folder never asked for: nothing written
        asked.set(0);
        let fenced = crate::fence::one_for_test(0x7A0, crate::fence::Kind::Immobilizer);
        for (make, s, fence, want) in [
            (
                "toyota",
                ServiceDef {
                    module: 0x780,
                    ..learned.clone()
                },
                crate::fence::Fence::default(),
                "airbag",
            ),
            (
                "toyota",
                ServiceDef {
                    module: 0x7A0,
                    ..learned.clone()
                },
                fenced,
                "immobilizer",
            ),
            (
                "gm",
                ServiceDef {
                    module: 0x7A4,
                    ..learned.clone()
                },
                crate::fence::Fence::default(),
                "could be the airbag module",
            ),
            (
                "toyota",
                ServiceDef {
                    name: "  ".into(),
                    ..learned.clone()
                },
                crate::fence::Fence::default(),
                "needs a name",
            ),
        ] {
            crate::fence::fence_for_test(Some(fence));
            let why = add_service_in(make, &s, folder).unwrap_err();
            assert!(why.contains(want), "{want}: {why}");
            assert_eq!(asked.get(), 0, "{want}: the folder was asked for");
        }
        assert_eq!(std::fs::read_to_string(&p).unwrap(), before);
        assert!(!dir.join("gm.toml").exists());
        crate::fence::fence_for_test(None);
    }

    #[test]
    fn every_built_in_profile_parses_and_prefixes_do_not_clash() {
        let all = builtin();
        assert_eq!(all.len(), BUILTIN.len());
        let mut seen = std::collections::HashMap::new();
        for p in &all {
            for w in &p.wmi {
                assert!(
                    seen.insert(w.clone(), p.id.clone()).is_none(),
                    "VIN prefix {w} is in two profiles"
                );
            }
        }
    }

    /// Each maker's code of NHTSA's table that is of one make's cars alone gets that make's profile, but for the cars another
    /// maker built. Before, a Corolla (5YF) had none and an Equinox (2CN) was a Chrysler.
    #[test]
    fn every_makers_code_gets_its_makes_profile() {
        let all = builtin();
        // who built them: a Toyota 86 and a Subaru Solterra, a Supra, a Yaris iA, a Routan, NV200s sold by Chevrolet
        let built = [
            "JF1", "JTM", "WZ1", "3MY", "2V4", "2V8", "WD0", "WD8", "3N6", "JN6",
        ];
        let mut n = 0;
        for l in include_str!("../vin_models.txt").lines() {
            let Some((wmi, make)) = l.strip_prefix('=').and_then(|l| l.split_once(' ')) else {
                continue;
            };
            let Some(want) = all.iter().find(|p| p.is_for(make)) else {
                continue;
            };
            let vin = format!("{wmi}00000000000000");
            // a code two makes share is settled by the rest of the VIN
            if built.contains(&wmi) || crate::vinmodel::make(&vin) != Some(make) {
                continue;
            }
            assert_eq!(
                for_vin(&all, &vin).map(|p| &p.id),
                Some(&want.id),
                "{wmi} {make}"
            );
            n += 1;
        }
        assert!(n > 200, "{n} codes");
        let make = |vin: &str| for_vin(&all, vin).map(|p| p.id.as_str());
        for (vin, is) in [
            ("5YFBURHE0HP000000", "toyota"),
            ("7MUAAAAG0NV000000", "toyota"),
            ("5NTJB4AE0NH000000", "hyundai-kia"),
            ("KMHLM4AG0NU000000", "hyundai-kia"),
            ("4T1C11AK0MU000000", "toyota"),
            ("JF2SH63609H000000", "subaru"),
            ("JF1ZNAA10H0000000", "subaru"),
            ("2CNFLNEY0A0000000", "gm"),
            ("WVGAV7AX0HK000000", "vw-audi"),
            ("YV1RS5920A0000000", "volvo"),
            ("VF100000000000000", "renault"),
        ] {
            assert_eq!(make(vin), Some(is), "{vin}");
        }
        for (name, is) in [
            ("land-rover", "jaguar-land-rover"),
            ("Mercedes-Benz", "mercedes"),
            ("Lexus", "toyota"),
            ("citroen", "peugeot-citroen"),
            ("Ram", "stellantis"),
        ] {
            assert_eq!(find(&all, name).unwrap().id, is, "{name}");
        }
    }

    #[test]
    fn the_vin_picks_the_make() {
        let all = builtin();
        let make = |vin: &str| for_vin(&all, vin).map(|p| p.id.as_str());
        assert_eq!(
            make("3TMCZ5AN0HM000000"),
            Some("toyota"),
            "a Mexico-built Tacoma"
        );
        assert_eq!(make("JF1VA2E60K9800000"), Some("subaru"));
        assert_eq!(make("1FTFW1E50JFA00000"), Some("ford"));
        assert_eq!(make("5NPE34AF0JH000000"), Some("hyundai-kia"));
        assert_eq!(make("5N1AT2MV0JC000000"), Some("nissan"));
        assert_eq!(make("WVWZZZ1KZ6W000000"), Some("vw-audi"));
        assert_eq!(make("ZZZ00000000000000"), None);
        assert_eq!(find(&all, "toyota").unwrap().id, "toyota");
        assert_eq!(find(&all, "Lexus").unwrap().id, "toyota");
        assert!(find(&all, "zeppelin").is_err());
    }

    #[test]
    fn answer_ids_and_the_broadcast_are_never_request_ids() {
        let all = builtin();
        for id in [0x7DF, 0x7E8, 0x7EF, 0x788, 0x758, 0x6FF, 0x7F8] {
            assert!(request_id_refused(id, &all).is_some(), "{id:03X}");
        }
        for id in [0x7E0, 0x700, 0x701, 0x7B0] {
            assert_eq!(request_id_refused(id, &all), None, "{id:03X}");
        }
    }

    #[test]
    fn candidates_merge_with_the_obd_range() {
        let all = builtin();
        let t = candidates(find(&all, "toyota").unwrap());
        assert_eq!(t[0].name, "engine (ECM)", "the profile's name for 7E0");
        assert!(t.iter().any(|m| m.tx == 0x7B0));
        let body = t.iter().find(|m| m.ext == Some(0x40)).unwrap();
        let hs = crate::link::Reach::of(crate::elm::Protocol::Can11At500);
        assert_eq!(
            (body.tx, body.rx(), body.unreachable(hs).is_some()),
            (0x750, 0x758, false)
        );
        let vw = candidates(find(&all, "vw-audi").unwrap());
        assert_eq!(vw.iter().find(|m| m.tx == 0x713).unwrap().rx(), 0x77D);
        assert_eq!(candidates(find(&all, "generic").unwrap()).len(), 8);
    }

    #[test]
    fn twenty_nine_bit_ids_and_ranges_in_a_profile() {
        let p = |t: &str| parse("x", "a file", &format!("name = \"x\"\n{t}"));
        let m = |t: &str| p(t).map(|p| p.modules[0].clone());
        // 18DAxxF1 answers from 18DAF1xx unless given; a 29-bit form Icarus does not know names its answer
        let honda = m("[[module]]\ntx = 0x18DA30F1\nname = \"EPS\"\n").unwrap();
        assert_eq!((honda.rx(), honda.is_29bit()), (0x18DA_F130, true));
        assert!(m("[[module]]\ntx = 0x1ABC0076\nname = \"odd\"\n").is_err());
        let vw = m("[[module]]\ntx = 0x17FC0076\nname = \"VW\"\n").unwrap();
        assert_eq!(vw.rx(), 0x17FE_0076, "a form Icarus knows");
        let vw = m("[[module]]\ntx = 0x17FC0076\nrx = 0x17FE0076\nname = \"VW\"\n").unwrap();
        assert_eq!(vw.rx(), 0x17FE_0076);
        // a short number above 7FF is a mistyped 11-bit ID, and widths do not mix
        for bad in [
            "tx = 0x9000",
            "tx = 0x7E0\nrx = 0x18DAF110",
            "tx = 0x18DA10F1\nrx = 0x7E8",
            "tx = 0x20000000\nrx = 0x20000001",
        ] {
            let e = m(&format!("[[module]]\n{bad}\nname = \"m\"\n")).unwrap_err();
            assert!(e.contains("not 11-bit CAN IDs"), "{bad}: {e}");
        }
        // a range: each ID asked, answered at its offset, unchecked
        let r = p(
            "[[range]]\nfrom = 0x240\nto = 0x242\nanswer_offset = 0x400\nname = \"body module\"\n",
        )
        .unwrap();
        let c = candidates(&r);
        let body: Vec<(u32, u32, &str, bool)> = c[8..]
            .iter()
            .map(|m| (m.tx, m.rx(), m.name.as_str(), m.checked))
            .collect();
        assert_eq!(
            body,
            vec![
                (0x240, 0x640, "body module 240", false),
                (0x241, 0x641, "body module 241", false),
                (0x242, 0x642, "body module 242", false)
            ]
        );
        assert!(crate::uds::sweep_skips(&[r]).contains(&0x641));
        for bad in [
            "from = 0x700\nto = 0x6FF",
            "from = 0x100\nto = 0x200",
            "from = 0x7F0\nto = 0x7F8",
        ] {
            assert!(
                p(&format!("[[range]]\n{bad}\nname = \"r\"\n")).is_err(),
                "{bad}"
            );
        }
        // what a link reaches decides, and the reason says which way it fails
        use crate::elm::Protocol::*;
        use crate::link::Reach;
        let eleven = m("[[module]]\ntx = 0x7B0\nname = \"ABS\"\n").unwrap();
        assert!(eleven.unreachable(Reach::of(Can11At500)).is_none());
        assert!(honda.unreachable(Reach::of(Can29At500)).is_none());
        assert!(honda
            .unreachable(Reach::of(Can11At500))
            .unwrap()
            .contains("29-bit ID"));
        assert!(eleven
            .unreachable(Reach::of(Can29At500))
            .unwrap()
            .contains("11-bit ID"));
        // K-line modules have addresses of their own, not CAN IDs (ICA-169): until ICA-108's fence takes them into
        // `ModuleAddr` and `Reach`, a K-line link (`kline::KwpLink`, which reports `Reach::default()`) reaches no module by ID
        for r in [
            Reach::of(Iso9141),
            Reach::of(Kwp5Baud),
            Reach::of(KwpFast),
            Reach::default(),
        ] {
            assert!(
                eleven.unreachable(r).is_some(),
                "K-line reaches no CAN-ID module"
            );
        }
        // on 29-bit CAN the OBD-II range is the engine's and the transmission's 29-bit addresses, and the profile's airbag
        // unit (ICA-108: asked for its identity and codes, as Toyota's 780 is, and nothing else), then the others it names
        let on29 = candidates_on(find(&builtin(), "honda").unwrap(), Can29At500);
        assert_eq!(
            on29.iter().map(|m| (m.tx, m.rx())).collect::<Vec<_>>(),
            vec![
                (0x18DA_10F1, 0x18DA_F110),
                (0x18DA_18F1, 0x18DA_F118),
                (0x18DA_53F1, 0x18DA_F153),
                (0x18DA_0BF1, 0x18DA_F10B),
                (0x18DA_1EF1, 0x18DA_F11E),
                (0x18DA_28F1, 0x18DA_F128),
                (0x18DA_2BF1, 0x18DA_F12B),
                (0x18DA_30F1, 0x18DA_F130),
                (0x18DA_B0F1, 0x18DA_F1B0),
                (0x18DA_B5F1, 0x18DA_F1B5),
                (0x18DA_11F1, 0x18DA_F111),
                (0x18DA_0EF1, 0x18DA_F10E),
                (0x18DA_1DF1, 0x18DA_F11D),
                (0x18DA_01F1, 0x18DA_F101),
                (0x18DA_26F1, 0x18DA_F126),
                (0x18DA_2AF1, 0x18DA_F12A),
                (0x18DA_60F1, 0x18DA_F160),
            ]
        );
        // a 29-bit module request ID must be 18DAxxF1 (the broadcast 18DB33F1 and the answers 18DAF1xx are not)
        let all = builtin();
        assert_eq!(request_id_refused(0x18DA_30F1, &all), None);
        for id in [0x18DB_33F1, 0x18DA_F130, 0x18DA_F1F1, 0x17FC_0076] {
            assert!(request_id_refused(id, &all).is_some(), "{id:08X}");
        }
    }

    /// ICA-200 for tests, settings and routines: where the make's profile names no airbag module (GM's, a new make's), an
    /// entry aimed at a module the profile does not name is left out when the profiles load (said), a new entry for such a
    /// module is not added to the user's file, and at the moment of the write one is refused after the VIN read with no
    /// write sent. An entry on a module the profile names (GM's 7E0, the new make's 7E0) stays; on Toyota, whose profile
    /// names its airbag module, every entry stays and the simulated vehicle's chime, oil-life reset and throttle test go as
    /// before.
    #[test]
    fn entries_on_a_module_of_unknown_kind_are_refused_where_the_profile_names_no_airbag_module() {
        let dir = crate::TestDir::new("vehicles-ica200");
        let setting = |name: &str, module: u16| {
            format!("[[setting]]\nname = \"{name}\"\nmodule = 0x{module:03X}\nprotocol = \"uds\"\nid = 0x1001\nvalues = {{ on = [1], off = [0] }}\n")
        };
        let test = |name: &str, module: u16| {
            format!("[[test]]\nname = \"{name}\"\nmodule = 0x{module:03X}\nprotocol = \"uds\"\nid = 0x2001\n")
        };
        let service = |name: &str, module: u16| {
            format!("[[service]]\nname = \"{name}\"\nmodule = 0x{module:03X}\nroutine = 0x3001\n")
        };
        std::fs::write(
            dir.join("gm.toml"),
            format!(
                "{}{}{}",
                setting("Door chime", 0x7A4),
                test("Wiper", 0x7A5),
                test("Fan", 0x7E0)
            ),
        )
        .unwrap();
        std::fs::write(
            dir.join("kart.toml"),
            format!(
                "name = \"Kart\"\nwmi = [\"ZZK\"]\n[[module]]\ntx = 0x7E0\nname = \"engine\"\nkind = \"engine\"\n{}{}",
                service("Relearn", 0x7A6),
                service("Idle relearn", 0x7E0)
            ),
        )
        .unwrap();
        std::fs::write(
            dir.join("toyota.toml"),
            format!(
                "{}{}{}",
                setting("Cluster beep", 0x7C0),
                test("Horn", 0x7A5),
                test("Throttle", 0x7E0)
            ),
        )
        .unwrap();
        let (all, problems) = load(Some(&dir));
        let names = |p: &Profile| {
            let mut n: Vec<String> = p.tests.iter().map(|t| t.name.clone()).collect();
            n.extend(p.settings.iter().map(|s| s.name.clone()));
            n.extend(p.services.iter().map(|s| s.name.clone()));
            n
        };
        assert_eq!(names(find(&all, "gm").unwrap()), ["Fan"]);
        assert_eq!(names(find(&all, "kart").unwrap()), ["Idle relearn"]);
        assert_eq!(
            names(find(&all, "toyota").unwrap()),
            ["Horn", "Throttle", "Cluster beep"],
            "Toyota keeps everything"
        );
        assert_eq!(problems.len(), 3, "{problems:?}");
        for (what, at) in [
            ("setting \"Door chime\"", "7A4"),
            ("test \"Wiper\"", "7A5"),
            ("service \"Relearn\"", "7A6"),
        ] {
            assert!(
                problems.iter().any(|p| p.contains(what)
                    && p.contains(&format!("what {at} is, is not known"))
                    && p.contains("could be the airbag module")
                    && p.ends_with("(left out)")),
                "{what}: {problems:?}"
            );
        }
        // a new entry (a learned one) for such a module is not added: refused before the user's folder is looked at
        let why = add_setting_to_user_file("gm", &setting("Learned", 0x7A4)).unwrap_err();
        assert!(why.contains("could be the airbag module"), "{why}");
        let _ = std::fs::remove_dir_all(&dir);

        // at the moment of the write: the simulated vehicle answering the new make's VIN
        crate::lock::switch_for_test(&[]);
        crate::fence::fence_for_test(Some(crate::fence::Fence::default()));
        profiles_for_test(Some(all.clone()));
        let log = crate::settings::log_path(&dir);
        let connect = |vin: &str| {
            let mut e =
                crate::elm::Elm::connect(Box::new(crate::sim::SimCar::engine_off().with_vin(vin)))
                    .unwrap();
            e.take_sent();
            e
        };
        let writes = |e: &mut crate::elm::Elm| {
            e.take_sent()
                .into_iter()
                .filter(|(_, _, d)| matches!(d.first(), Some(0x10 | 0x2E | 0x2F | 0x31 | 0x3B)))
                .count()
        };
        let chime = crate::sim::settings().remove(0);
        let off = chime.values["off"].clone();
        let oil = crate::sim::services()
            .into_iter()
            .find(|s| s.name.starts_with("Oil"))
            .unwrap();
        let throttle = crate::sim::tests()
            .into_iter()
            .find(|t| t.name.starts_with("Throttle"))
            .unwrap();
        let mut e = connect("ZZKICARUSKART0001");
        for (what, r) in [
            (
                "changing a setting",
                crate::settings::change(&mut e, &chime, &off, &log).err(),
            ),
            (
                "reading a setting",
                crate::settings::read(&mut e, &chime).err(),
            ),
            (
                "a service routine",
                crate::service::run(&mut e, &oil, true).err(),
            ),
        ] {
            let why = r.unwrap_or_else(|| panic!("{what} went"));
            assert!(
                why.contains("what 7C0 is, is not known")
                    && why.contains("could be the airbag module"),
                "{what}: {why}"
            );
        }
        assert_eq!(writes(&mut e), 0, "no write sent");
        assert!(!log.exists(), "nothing logged as changed");
        // the engine, named in the new make's profile: its test goes
        let mut run = crate::actuator::start(&mut e, &throttle, 30.0).unwrap();
        crate::actuator::stop(&mut e, &mut run, "test").unwrap();
        // Toyota: as before
        let mut e = connect(crate::sim::VIN);
        assert!(crate::settings::change(&mut e, &chime, &off, &log)
            .unwrap()
            .is_some());
        assert!(crate::service::run(&mut e, &oil, true).is_ok());
        let mut run = crate::actuator::start(&mut e, &throttle, 30.0).unwrap();
        crate::actuator::stop(&mut e, &mut run, "test").unwrap();
        profiles_for_test(None);
        crate::fence::fence_for_test(None);
    }

    #[test]
    fn user_files_add_and_replace_and_bad_ones_are_reported() {
        let dir = crate::TestDir::new("vehicles");
        std::fs::write(dir.join("toyota.toml"), "name = \"My Toyota notes\"\nwmi = [\"3TM\"]\n[[module]]\ntx = 0x7B0\nname = \"ABS\"\nchecked = true\n").unwrap();
        std::fs::write(dir.join("kart.toml"), "name = \"Kart\"\nwmi = [\"KRT\"]\n").unwrap();
        std::fs::write(
            dir.join("broken.toml"),
            "name = \"x\"\n[[module]]\ntx = 0x9000\nname = \"too big\"\n",
        )
        .unwrap();
        std::fs::write(dir.join("typo.toml"), "name = \"y\"\nmodul = 1\n").unwrap();
        std::fs::write(dir.join("sneaky.toml"), "name = \"z\"\n[[test]]\nname = \"Seat belt pretensioner\"\nmodule = 0x7E0\nprotocol = \"uds\"\nid = 0x1234\n").unwrap();
        std::fs::write(dir.join("ok-test.toml"), "name = \"w\"\n[[module]]\ntx = 0x7E0\nname = \"engine\"\n[[test]]\nname = \"Radiator fan\"\nmodule = 0x7E0\nprotocol = \"uds\"\nid = 0x1234\nconditions = [\"stationary\"]\n").unwrap();
        let (all, problems) = load(Some(&dir));
        let t = find(&all, "toyota").unwrap();
        assert_eq!(t.name, "My Toyota notes");
        assert!(
            t.wmi.contains(&"JT".to_string()) && t.wmi.contains(&"3TM".to_string()),
            "prefixes add"
        );
        assert!(
            t.modules.iter().any(|m| m.tx == 0x7B0 && m.checked)
                && t.modules.iter().any(|m| m.tx == 0x780),
            "modules merge"
        );
        assert!(t.codes.contains_key("C1241"), "built-in codes stay");
        assert!(find(&all, "kart").is_ok());
        assert_eq!(problems.len(), 3, "{problems:?}");
        assert!(
            problems.iter().any(|p| p.contains("never tested")),
            "an airbag-type test in a user file is refused"
        );
        assert_eq!(
            find(&all, "ok-test").unwrap().tests[0].conditions,
            vec![crate::actuator::Condition::Stationary]
        );
        assert!(problems.iter().any(|p| p.contains("not 11-bit")));
    }

    /// ICA-1: the addresses that answered on a Tacoma are checked there and on no other Toyota, nor with no model known.
    #[test]
    fn an_address_is_checked_on_the_model_it_answered_on() {
        let all = builtin();
        let toyota = all.iter().find(|p| p.id == "toyota").unwrap();
        let checked = |model: Option<&str>| -> Vec<u32> {
            let p = toyota.for_model(model);
            let mut ids: Vec<u32> = p
                .modules
                .iter()
                .filter(|m| m.checked)
                .map(|m| m.tx)
                .collect();
            ids.sort_unstable();
            ids
        };
        let want = [0x700, 0x701, 0x780, 0x7B0, 0x7C0, 0x7C4, 0x7E0, 0x7E1];
        assert_eq!(checked(Some("Tacoma")), want);
        assert_eq!(checked(Some("tacoma TRD 3.5L V6")), want);
        for other in [
            None,
            Some(""),
            Some("Tundra"),
            Some("Corolla Cross"),
            Some("New Tacoma"),
        ] {
            assert!(checked(other).is_empty(), "{other:?}");
        }
        // the addresses asked are the same either way: only the mark differs
        let asked = |p: &Profile| {
            candidates(p)
                .iter()
                .map(|m| (m.tx, m.ext))
                .collect::<Vec<_>>()
        };
        assert_eq!(asked(toyota), asked(&toyota.for_model(Some("Tacoma"))));
        // every address named is one of the profile's modules, in each built-in profile
        for p in &all {
            for a in &p.answered {
                for id in &a.modules {
                    assert!(
                        p.modules.iter().any(|m| m.tx == *id && m.ext.is_none()),
                        "{} {id:X}",
                        p.id
                    );
                }
            }
        }
        // a module behind a gateway's address is not meant by the gateway's own
        let p = parse("x", "test", "name = \"X\"\n[[module]]\ntx = 0x750\next = 0x40\nname = \"body\"\n[[answered]]\nmodel = \"Kart\"\nmodules = [0x750]\n").unwrap();
        assert!(!p.for_model(Some("Kart")).modules[0].checked);
        assert!(parse(
            "x",
            "test",
            "name = \"X\"\n[[answered]]\nmodel = \" \"\nmodules = []\n"
        )
        .is_err());
    }

    #[test]
    fn bus_ids_are_named_from_the_profile() {
        let all = builtin();
        let make = |id: &str| all.iter().find(|p| p.id == id).unwrap();
        let n = bus_names(Some(make("toyota")));
        assert_eq!(n[&0x7DF], "OBD-II request to every module");
        assert_eq!(n[&0x7B0], "request to ABS / VSC / TRC (skid control)");
        assert_eq!(n[&0x7B8], "answer from ABS / VSC / TRC (skid control)");
        // the profile's names win over OBD-II's own
        assert_eq!(n[&0x7E0], "request to engine (ECM)");
        assert_eq!(n[&0x7EF], "OBD-II answer from module 8");
        // what my truck's modules send unasked; the speed and the four wheels are two messages (ICA-268)
        assert_eq!(n[&0x0AA], "wheel speeds (2017 Tacoma)");
        assert!(n[&0x0B4].starts_with("vehicle speed"), "{}", n[&0x0B4]);
        // a gateway's ID carries several modules
        assert!(
            n[&0x750].starts_with("requests to the modules behind 750 ("),
            "{}",
            n[&0x750]
        );
        assert!(
            n[&0x758].starts_with("answers from the modules behind 750 ("),
            "{}",
            n[&0x758]
        );
        // GM's body range, answered 400 higher
        let n = bus_names(Some(make("gm")));
        assert_eq!(n[&0x241], "request to body module 241");
        assert_eq!(n[&0x641], "answer from body module 241");
        // no profile: OBD-II's IDs only
        assert_eq!(bus_names(None).len(), 18);
        // the [bus] table names what modules send unasked, 11-bit or 29-bit; a user file adds to it
        let p = parse(
            "x",
            "test",
            "name = \"X\"\n[bus]\n\"0B4\" = \"wheel speeds\"\n\"18FEF100\" = \"cruise\"\n",
        )
        .unwrap();
        let n = bus_names(Some(&p));
        assert_eq!(
            (n[&0x0B4].as_str(), n[&0x18FE_F100].as_str()),
            ("wheel speeds", "cruise")
        );
        let mut base = make("toyota").clone();
        merge(&mut base, p);
        assert_eq!(bus_names(Some(&base))[&0x0B4], "wheel speeds");
        for bad in [
            "\"B4\" = \"x\"",
            "\"800\" = \"x\"",
            "\"0B4\" = \" \"",
            "\"zz4\" = \"x\"",
            "\"7DF0\" = \"x\"",
        ] {
            let e = parse("x", "test", &format!("name = \"X\"\n[bus]\n{bad}\n")).unwrap_err();
            assert!(e.contains("[bus]"), "{bad}: {e}");
        }
    }
}

#[cfg(test)]
mod behind {
    use super::*;

    /// ICA-275: an entry for a module behind a gateway goes in MAKE.more, never in MAKE.toml, loads from there with its
    /// source, and is held to the same checks as any other.
    #[test]
    fn an_entry_behind_a_gateway_goes_in_the_side_file() {
        let dir = std::env::temp_dir().join(format!("icarus-more-behind-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let test = |name: &str, ext: &str| {
            format!("[[test]]\nname = \"{name}\"\nmodule = 0x750\n{ext}protocol = \"uds\"\nid = 0xF101\n")
        };
        let add = |e: &str| add_entry_in("toyota", e, || Some(dir.clone()));
        let added = add_learned_in(
            "toyota",
            &test("Beeper", "ext = 0x40\n"),
            ("test", "Beeper", "session one"),
            || Some(dir.clone()),
        )
        .unwrap();
        assert_eq!(
            (added.path, added.warning),
            (more_path(&dir, "toyota"), None)
        );
        assert!(!dir.join("toyota.toml").exists());
        add("[[service]]\nname = \"Window relearn\"\nmodule = 0x750\next = 0x40\nroutine = 0x0405\n").unwrap();
        add("[[setting]]\nname = \"Dome light\"\nmodule = 0x750\next = 0x40\nprotocol = \"uds\"\nid = 0xA101\nvalues = { on = [1] }\n").unwrap();
        let (all, problems) = load(Some(&dir));
        assert!(problems.is_empty(), "{problems:?}");
        let p = all.iter().find(|p| p.id == "toyota").unwrap();
        let t = p.tests.iter().find(|t| t.name == "Beeper").unwrap();
        assert_eq!((t.ext, t.source.as_str()), (Some(0x40), "session one"));
        assert!(p.services.iter().any(|s| s.name == "Window relearn"));
        assert!(p.settings.iter().any(|s| s.name == "Dome light"));
        // the same name again, a module nothing names, and the gateway itself: refused, the file as it was
        let before = std::fs::read_to_string(more_path(&dir, "toyota")).unwrap();
        for (entry, why) in [
            (test("beeper", "ext = 0x40\n"), "is taken"),
            (test("Fan", "ext = 0x2A\n"), "could be a key module"),
            (test("Fan", ""), "does not say which"),
        ] {
            let said = add(&entry).unwrap_err();
            assert!(said.contains(why), "{said}");
        }
        assert_eq!(
            std::fs::read_to_string(more_path(&dir, "toyota")).unwrap(),
            before
        );
        // one written in by hand for a module nothing names is left out when the files load, and said
        std::fs::write(
            more_path(&dir, "toyota"),
            format!("{before}\n{}", test("Fan", "ext = 0x2A\n")),
        )
        .unwrap();
        let (all, problems) = load(Some(&dir));
        assert!(problems
            .iter()
            .any(|p| p.contains("\"Fan\"") && p.contains("left out")));
        let p = all.iter().find(|p| p.id == "toyota").unwrap();
        assert!(p.tests.iter().all(|t| t.name != "Fan"));
        assert!(p.tests.iter().any(|t| t.name == "Beeper"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod listed {
    use super::*;

    /// ICA-292: a listed module is a name to show: no scan asks it, no gate or fence counts it as known.
    #[test]
    fn a_listed_module_is_shown_and_never_asked() {
        let all = builtin();
        let p = all.iter().find(|p| p.id == "toyota").unwrap();
        assert_eq!(p.listed.len(), 28);
        let asked = candidates(p);
        let fence = crate::fence::Fence::of(&all);
        let mut seen = std::collections::BTreeSet::new();
        for l in &p.listed {
            assert!(seen.insert((l.tx, l.ext)), "{l:?} twice");
            assert!(!l.models.is_empty() && !l.source.is_empty(), "{l:?}");
            assert_eq!(p.listed_at(l.tx, l.ext), Some(l), "named already");
            assert!(
                !asked.iter().any(|a| a.tx == l.tx && a.ext == l.ext),
                "{l:?}"
            );
            if let Some(e) = l.ext {
                assert!(!fence.names_behind(l.tx, e), "{l:?}");
            }
        }
        // an electric Mitsubishi's: names only, and the make keeps its caution (no airbag address is known on it)
        let m = all.iter().find(|p| p.id == "mitsubishi").unwrap();
        assert_eq!(m.listed_at(0x761, None).unwrap().name, "traction battery");
        assert!(candidates(m).iter().all(|a| a.tx != 0x761));
        let why = crate::moddata::Gates::write_caution(&all, Some("mitsubishi"), 0x761, 0x762);
        assert!(why.is_some());
        // Subaru's second engine and transmission addresses count as the modules they are (ICA-291)
        let s = all.iter().find(|p| p.id == "subaru").unwrap();
        let same = aliases(s);
        assert!(
            same.contains(&(0x7AA, 0x7E8)) && same.contains(&(0x7AB, 0x7E9)),
            "{same:?}"
        );
        // where the profile names the module itself, its name stands
        assert_eq!(p.listed_at(0x750, Some(0x40)), None);
        assert_eq!(
            p.listed_at(0x750, Some(0xB5)).unwrap().says(),
            "listed as smart key (Toyota bZ4X, Subaru Solterra, Lexus RZ; from github.com/kezarjg/etnga-obd)"
        );
    }
}

#[cfg(test)]
mod sources {
    use super::*;
    use crate::garage::Described;

    /// The shape of a user's profile file as an Icarus from before ICA-177 reads it, refusing any field it does not know.
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct OldProfile {
        #[serde(default)]
        name: String,
        #[serde(default)]
        wmi: Vec<String>,
        #[serde(default)]
        notes: String,
        #[serde(default)]
        local_id_maps: bool,
        #[serde(default)]
        module: Vec<OldModule>,
        #[serde(default)]
        range: Vec<toml::Value>,
        #[serde(default)]
        codes: BTreeMap<String, String>,
        #[serde(default)]
        bus: BTreeMap<String, String>,
        #[serde(default)]
        test: Vec<OldTest>,
        #[serde(default)]
        setting: Vec<OldSetting>,
        #[serde(default)]
        service: Vec<OldService>,
    }
    /// Each field an older Icarus knows, of any value: only which fields there are is checked.
    type Any = Option<toml::Value>;
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct OldModule {
        tx: Any,
        rx: Any,
        name: Any,
        ext: Any,
        bus: Any,
        kind: Any,
        checked: Any,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct OldTest {
        name: Any,
        module: Any,
        rx: Any,
        protocol: Any,
        id: Any,
        control: Any,
        on: Any,
        scale: Any,
        conditions: Any,
        max_seconds: Any,
        warning: Any,
        watch: Any,
        checked: Any,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct OldSetting {
        name: Any,
        module: Any,
        rx: Any,
        protocol: Any,
        id: Any,
        values: Any,
        mask: Any,
        extended: Any,
        conditions: Any,
        note: Any,
        checked: Any,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    #[allow(dead_code)]
    struct OldService {
        name: Any,
        module: Any,
        rx: Any,
        routine: Any,
        params: Any,
        extended: Any,
        results: Any,
        conditions: Any,
        max_seconds: Any,
        wired: Any,
        warning: Any,
        checked: Any,
    }

    /// ICA-177 review: a learned test, setting and routine are written to my file in the shape an older Icarus reads
    /// (`OldProfile`, refusing unknown fields as it does), and the session each was learned in to `MAKE.more` beside it,
    /// which this Icarus reads back as each entry's source. An entry with a source or a code with fits is refused for my
    /// file; a side file that does not read is said and left out, and the profile (its key modules with it) loads all the
    /// same.
    #[test]
    fn a_learned_entry_keeps_its_source_beside_my_file_which_an_older_icarus_still_reads() {
        let dir = crate::test_home().join("ica177-more/vehicles");
        let _ = std::fs::remove_dir_all(&dir);
        let folder = || Some(dir.clone());
        let source =
            "learned by watching another tool on 2026-12-01, session learning-2026-12-01-1940.md";
        let mut t = crate::sim::tests()[0].clone();
        t.name = "Learned fan".into();
        t.source = source.into();
        let mut st = crate::sim::settings()[0].clone();
        st.name = "Learned chime".into();
        st.source = source.into();
        let mut sv = crate::sim::services()[0].clone();
        sv.name = "Learned relearn".into();
        sv.source = source.into();
        let first = add_learned_in(
            "toyota",
            &crate::bus::to_toml(&t),
            ("test", &t.name, &t.source),
            folder,
        )
        .unwrap();
        assert_eq!(first.warning, None);
        add_learned_in(
            "toyota",
            &crate::settings::to_toml(&st),
            ("setting", &st.name, &st.source),
            folder,
        )
        .unwrap();
        add_service_in("toyota", &sv, folder).unwrap();
        let main = std::fs::read_to_string(dir.join("toyota.toml")).unwrap();
        assert!(!main.contains("source"), "{main}");
        let old: OldProfile = toml::from_str(&main).expect("an older Icarus still reads my file");
        assert_eq!(
            (old.test.len(), old.setting.len(), old.service.len()),
            (1, 1, 1)
        );
        let side = std::fs::read_to_string(more_path(&dir, "toyota")).unwrap();
        assert_eq!(side.matches(source).count(), 3, "{side}");
        let (all, problems) = load(Some(&dir));
        assert!(problems.is_empty(), "{problems:?}");
        let p = find(&all, "toyota").unwrap();
        let test = p.tests.iter().find(|x| x.name == "Learned fan").unwrap();
        let setting = p
            .settings
            .iter()
            .find(|x| x.name == "Learned chime")
            .unwrap();
        let service = p
            .services
            .iter()
            .find(|x| x.name == "Learned relearn")
            .unwrap();
        assert_eq!(
            (
                test.source.as_str(),
                setting.source.as_str(),
                service.source.as_str()
            ),
            (source, source, source)
        );
        // a source or a code with fits, written for my file by hand, is refused there
        for entry in [
            "[[test]]\nname = \"Hand fan\"\nmodule = 0x7E0\nprotocol = \"uds\"\nid = 0x2002\nsource = \"x\"\n",
            "[codes]\nP1A00 = { meaning = \"m\", engines = [\"ICR-1\"] }\n",
            // a table with only its meaning: an older Icarus reads codes as text alone
            "[codes]\nP1A00 = { meaning = \"m\" }\n",
            "[codes]\nP1A00 = [{ meaning = \"m\" }]\n",
            "[[module]]\ntx = 0x710\nname = \"m\"\nkind = \"body\"\nsame_as = 0x7E0\n",
        ] {
            let why = add_entry_in("toyota", entry, folder).unwrap_err();
            assert!(why.contains("toyota.more"), "{why}");
        }
        assert_eq!(
            std::fs::read_to_string(dir.join("toyota.toml")).unwrap(),
            main
        );
        // the side file's codes and module sources apply to the make's profile, built-in entries included
        std::fs::write(
            more_path(&dir, "toyota"),
            format!(
                "{side}\n[[source]]\nof = \"module\"\ntx = 0x7C0\nsource = \"a made-up manual\"\n\
                 [codes]\nP1A00 = [{{ meaning = \"m\", engines = [\"ICR-1\"] }}]\n"
            ),
        )
        .unwrap();
        let (all, problems) = load(Some(&dir));
        assert!(problems.is_empty(), "{problems:?}");
        let p = find(&all, "toyota").unwrap();
        assert!(p
            .modules
            .iter()
            .any(|m| m.tx == 0x7C0 && m.source == "a made-up manual"));
        assert!(p.codes["P1A00"][0].limited() && p.codes.contains_key("C1241"));
        // a side file that does not read: said, and the profile is as my file and the built-in one make it
        std::fs::write(more_path(&dir, "toyota"), "bogus = 1\n").unwrap();
        let (all, problems) = load(Some(&dir));
        assert!(
            problems.iter().any(|p| p.contains("toyota.more")),
            "{problems:?}"
        );
        let p = find(&all, "toyota").unwrap();
        assert!(p
            .tests
            .iter()
            .any(|x| x.name == "Learned fan" && x.source.is_empty()));
        // a learned entry added beside a side file that does not read: added, its source not kept, said as a warning;
        // the side file left as it was, and the same entry again refused by its name, not added twice
        let mut t2 = t.clone();
        t2.name = "Learned pump".into();
        t2.id = 0xF0F0;
        let entry = crate::bus::to_toml(&t2);
        let added =
            add_learned_in("toyota", &entry, ("test", &t2.name, &t2.source), folder).unwrap();
        assert!(
            added
                .warning
                .as_deref()
                .is_some_and(|w| w.starts_with("its source not kept: ")),
            "{added:?}"
        );
        assert!(std::fs::read_to_string(dir.join("toyota.toml"))
            .unwrap()
            .contains("name = \"Learned pump\""));
        assert_eq!(
            std::fs::read_to_string(more_path(&dir, "toyota")).unwrap(),
            "bogus = 1\n"
        );
        let why =
            add_learned_in("toyota", &entry, ("test", &t2.name, &t2.source), folder).unwrap_err();
        assert!(why.contains("is taken"), "{why}");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    /// A made-up make's profile for these tests: one code with two meanings, each for its own engine and with its own
    /// source, one with a meaning per span of model years, and one as plain text (the form every profile had before).
    const KART: &str = r#"
name = "Kart"
wmi = ["KRT"]

[[module]]
tx = 0x7E0
name = "engine"
source = "a made-up service manual, 2026 edition"

[codes]
P1A00 = [
  { meaning = "fuel pump A circuit", engines = ["ICR-1"], source = "made-up bulletin 00-001" },
  { meaning = "fuel pump B circuit", engines = ["ICR-2"], source = "made-up bulletin 00-002" },
]
P1A01 = [
  { meaning = "early cooling fan relay", years = [[2010, 2015]] },
  { meaning = "late cooling fan relay", years = [[2016, 2030]], models = ["Racer"] },
]
P1A02 = "brake light switch"
"#;

    /// ICA-177: a code with two fits gives each made-up test VIN, as its garage names it, its own meaning and source, and
    /// none to a vehicle whose engine is not known; a span of years is chosen by the VIN's model year, and a model limit
    /// fits only a vehicle whose model is known and matches; a plain meaning fits every vehicle.
    #[test]
    fn a_code_with_two_fits_gives_each_vehicle_its_meaning() {
        let p = parse("kart", "test", KART).unwrap();
        // position 10 is the model year: F 2015, K 2019 (a letter in position 7)
        let (early, late) = ("KRTICARUSFS000001", "KRTICARUSKS000002");
        let fit = |vin: &str, named: &str| {
            VehicleFit::with(
                Some(vin),
                (!named.is_empty())
                    .then(|| Described::parse(named))
                    .as_ref(),
            )
        };
        let text = |code: &str, v: &VehicleFit| {
            crate::dtc::explain_for(code, Some(&p), v)
                .unwrap()
                .text
                .unwrap_or_default()
        };
        let one = fit(early, "Kart Racer 1.0L ICR-1");
        let two = fit(late, "Kart Racer ICR-2");
        let unknown = fit(late, "");
        assert_eq!(
            (
                text("P1A00", &one),
                text("P1A00", &two),
                text("P1A00", &unknown)
            ),
            (
                "fuel pump A circuit".to_string(),
                "fuel pump B circuit".to_string(),
                String::new()
            )
        );
        let i = crate::dtc::explain_for("p1a00", Some(&p), &two).unwrap();
        assert_eq!(i.reference.as_deref(), Some("made-up bulletin 00-002"));
        assert_eq!(i.source, "Kart");
        // an engine named otherwise, or only in part, is no engine of the list
        assert_eq!(text("P1A00", &fit(late, "Kart Racer ICR")), "");
        // by the VIN's model year; the later meaning also needs the model, which an unnamed vehicle does not give
        assert_eq!(text("P1A01", &one), "early cooling fan relay");
        assert_eq!(text("P1A01", &two), "late cooling fan relay");
        assert_eq!(text("P1A01", &unknown), "");
        assert_eq!(text("P1A01", &fit(late, "Kart Sprinter ICR-2")), "");
        // the plain one everywhere, the unknown vehicle included; and `explain` (no vehicle) takes only that
        assert_eq!(text("P1A02", &unknown), "brake light switch");
        assert_eq!(
            crate::dtc::explain("P1A02", Some(&p)).unwrap().reference,
            None
        );
        assert_eq!(crate::dtc::explain("P1A00", Some(&p)).unwrap().text, None);
        assert_eq!(
            p.modules[0].source,
            "a made-up service manual, 2026 edition"
        );
    }

    /// ICA-177 reviews: a model fits when its words begin the vehicle's name after the make, the longest listed model
    /// winning ("Corolla Cross" over "Corolla" for a Corolla Cross, "Corolla" for a Corolla), "Silverado 1500" fits a
    /// "Silverado 1500 5.3L", "Tacoma" a "Tacoma TRD 3.5L", and "F150" and "F-150" are alike; the model year is the VIN's
    /// with the garage's year settling its cycle, so a digit in position 7 does not make a 2017 truck a 1987 one.
    #[test]
    fn a_model_is_matched_from_the_start_the_longest_winning_and_the_named_year_settles_the_vins() {
        let p = parse(
            "t",
            "test",
            "name = \"T\"\n[codes]\nP1A10 = [\n  { meaning = \"cross\", models = [\"Corolla Cross\"] },\n  \
             { meaning = \"sedan\", models = [\"Corolla\"] },\n]\n\
             P1A11 = [{ meaning = \"new\", years = [[2016, 2023]] }, { meaning = \"old\", years = [[1986, 1995]] }]\n\
             P1A12 = [{ meaning = \"truck\", models = [\"Silverado 1500\", \"F150\", \"Tacoma\"] }]\n\
             P1A13 = [{ meaning = \"ford\", models = [\"F-150\"] }]\n",
        )
        .unwrap();
        let text = |code: &str, v: &VehicleFit| {
            crate::dtc::explain_for(code, Some(&p), v)
                .unwrap()
                .text
                .unwrap_or_default()
        };
        let named = |n: &str| VehicleFit::with(None, Some(&Described::parse(n)));
        let cross = named("2022 Toyota Corolla Cross 2.0L");
        assert_eq!(cross.name.as_deref(), Some("Corolla Cross 2.0L"));
        assert_eq!(text("P1A10", &cross), "cross");
        assert_eq!(text("P1A10", &named("2019 Toyota Corolla 1.8L")), "sedan");
        for truck in [
            "2020 Chevrolet Silverado 1500 5.3L",
            "2018 Ford F-150 XLT 5.0L",
            "2017 Toyota Tacoma TRD 3.5L",
        ] {
            assert_eq!(text("P1A12", &named(truck)), "truck", "{truck}");
        }
        assert_eq!(
            text("P1A12", &named("2020 Chevrolet Silverado 2500 6.6L")),
            ""
        );
        assert_eq!(text("P1A12", &named("2019 Toyota Tundra 5.7L")), "");
        assert_eq!(text("P1A13", &named("2018 Ford F150 3.5L")), "ford");
        // the VIN reads 1987 (a digit in position 7); the vehicle named a 2017 is a 2017
        let vin = Some("5TFAZ59N1HX000000");
        let tacoma = Described::parse("2017 Toyota Tacoma");
        assert_eq!(VehicleFit::with(vin, Some(&tacoma)).year, Some(2017));
        assert_eq!(text("P1A11", &VehicleFit::with(vin, Some(&tacoma))), "new");
        assert_eq!(text("P1A11", &VehicleFit::with(vin, None)), "old");
        // not named in the garage: the VIN alone (a test home holds no garage)
        assert_eq!(VehicleFit::of(vin).year, Some(1987));
    }

    /// ICA-177: a profile without the new fields loads as it did (every built-in one, and a user file in the old form);
    /// the new fields read on every entry; a field Icarus does not know is still refused, in a code's meaning too, and a
    /// meaning with no text, years backwards or no meaning at all is refused.
    #[test]
    fn profiles_with_and_without_sources_load_and_unknown_fields_are_refused() {
        let old = "name = \"Old\"\n[[module]]\ntx = 0x7E0\nname = \"engine\"\nchecked = true\n\
                   [[test]]\nname = \"Radiator fan\"\nmodule = 0x7E0\nprotocol = \"uds\"\nid = 0x1234\n\
                   [codes]\nP1234 = \"a meaning\"\n";
        let p = parse("old", "test", old).unwrap();
        assert!(p.modules[0].source.is_empty() && p.tests[0].source.is_empty());
        assert_eq!(p.codes["P1234"][0].meaning, "a meaning");
        assert!(!p.codes["P1234"][0].limited());
        let all = builtin();
        let toyota = find(&all, "toyota").unwrap();
        assert!(toyota.modules.iter().all(|m| !m.source.is_empty()));
        assert_eq!(toyota.codes["C1241"][0].source, "public sources");
        let honda = find(&all, "honda").unwrap();
        assert!(honda.modules[0].source.contains("fl5-can-signals"));
        let one = "name = \"One\"\n[codes]\nP1234 = { meaning = \"a meaning\", models = [\"Racer\"], source = \"x\" }\n";
        assert!(parse("one", "test", one).unwrap().codes["P1234"][0].limited());
        for (bad, says) in [
            ("[[module]]\ntx = 0x7E0\nname = \"e\"\nsorce = \"x\"\n", "sorce"),
            (
                "[[test]]\nname = \"f\"\nmodule = 0x7E0\nprotocol = \"uds\"\nid = 0x1\nsorce = \"x\"\n",
                "sorce",
            ),
            (
                "[codes]\nP1234 = { meaning = \"m\", fits = [] }\n",
                "[codes] P1234",
            ),
            (
                "[codes]\nP1234 = [{ meaning = \"m\" }, { text = \"n\" }]\n",
                "[codes] P1234",
            ),
            ("[codes]\nP1234 = { meaning = \"\" }\n", "no text"),
            (
                "[codes]\nP1234 = { meaning = \"m\", years = [[2020, 2010]] }\n",
                "years",
            ),
            ("[codes]\nP1234 = []\n", "no meaning"),
        ] {
            let e = parse("x", "test", &format!("name = \"X\"\n{bad}")).unwrap_err();
            assert!(e.contains(says), "{bad}: {e}");
        }
    }

    /// ICA-186 review: a numeric setting (`number`, no `values`) in my MAKE.toml would make an older Icarus refuse the
    /// whole file, and lose the key modules it fences. Written in MAKE.toml by hand, this Icarus leaves that setting out
    /// and says it goes in MAKE.more, and loads the rest of the file (its fence among it); `add_entry_in` refuses to
    /// write it there. In MAKE.more it loads, checked and fenced as any setting.
    #[test]
    fn a_numeric_setting_goes_in_make_more_never_in_my_make_toml() {
        let dir = crate::test_home().join("ica186-more/vehicles");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let folder = || Some(dir.clone());
        let numeric = "[[setting]]\nname = \"Cluster: chime volume\"\nmodule = 0x7C0\nprotocol = \"uds\"\n\
                       id = 0xA005\nnumber = { bytes = 1, min = 0.0, max = 7.0, scale = 1.0, unit = \"\" }\n";
        // refused for my file, before it is written
        let why = add_entry_in("toyota", numeric, folder).unwrap_err();
        assert!(why.contains("toyota.more"), "{why}");
        assert!(!dir.join("toyota.toml").exists());
        assert!(old_shape(numeric).is_some());
        // written there by hand: an older Icarus would refuse the file; this one leaves the setting out, says where it
        // goes, and keeps the rest (a key module it fences)
        let mine = format!(
            "[[module]]\ntx = 0x7A2\nname = \"made-up key module\"\nkind = \"smart-key\"\n\n{numeric}"
        );
        std::fs::write(dir.join("toyota.toml"), &mine).unwrap();
        assert!(
            toml::from_str::<OldProfile>(&mine).is_err(),
            "an older Icarus refuses it"
        );
        let (all, problems) = load(Some(&dir));
        assert!(
            problems
                .iter()
                .any(|p| p.contains("Cluster: chime volume") && p.contains("toyota.more")),
            "{problems:?}"
        );
        let p = find(&all, "toyota").unwrap();
        assert!(!p.settings.iter().any(|s| s.name == "Cluster: chime volume"));
        assert!(
            p.modules.iter().any(|m| m.tx == 0x7A2),
            "the rest of the file loads"
        );
        // in MAKE.more: loaded, and checked as any setting
        std::fs::write(
            dir.join("toyota.toml"),
            "[[module]]\ntx = 0x7A2\nname = \"made-up key module\"\nkind = \"smart-key\"\n",
        )
        .unwrap();
        std::fs::write(more_path(&dir, "toyota"), numeric).unwrap();
        let (all, problems) = load(Some(&dir));
        assert!(problems.is_empty(), "{problems:?}");
        let s = find(&all, "toyota")
            .unwrap()
            .settings
            .iter()
            .find(|s| s.name == "Cluster: chime volume")
            .unwrap()
            .clone();
        assert_eq!(s.number.as_ref().map(|n| n.max), Some(7.0));
        // an odometer number in MAKE.more is refused there as anywhere
        std::fs::write(
            more_path(&dir, "toyota"),
            numeric.replace("chime volume", "odometer offset"),
        )
        .unwrap();
        let (all, problems) = load(Some(&dir));
        assert!(
            problems.iter().any(|p| p.contains("odometer")),
            "{problems:?}"
        );
        assert!(!find(&all, "toyota")
            .unwrap()
            .settings
            .iter()
            .any(|s| s.name.contains("odometer")));
        // aimed at the key module my file fences: left out when the profiles load
        std::fs::write(more_path(&dir, "toyota"), numeric.replace("0x7C0", "0x7A2")).unwrap();
        let (all, problems) = load(Some(&dir));
        assert!(!problems.is_empty(), "the fence says so");
        assert!(!find(&all, "toyota")
            .unwrap()
            .settings
            .iter()
            .any(|s| s.name == "Cluster: chime volume"));
    }
}
