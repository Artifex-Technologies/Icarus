//! Which calibration a vehicle ran (ICA-113): each module's calibration IDs and calibration verification numbers (SAE J1979
//! service 09, PIDs 04 and 06: the software it runs, and a checksum of it that changes with any edit), read when Icarus
//! connects, so a drive is tied to the tune that ran it. A recording names them in a `# calibration:` line at the start
//! of each part file (`line`; never the VIN):
//!
//! ```text
//! # calibration: 7E8 ICARUS-SIM-CAL01 (CVN 1CA50F3E); 7E9 ICARUS-SIM-TCM01
//! # calibration: 7E8 MAIN-ID (CVN 0A1B2C3D), SUB-ID (CVN 4E5F6071); 7E9 TRANS-ID (CVN 8293A4B5)
//! # calibration: 7E8 MAIN-ID (CVN not read), SUB-ID (CVN not read); 7E9 (not read)
//! ```
//!
//! Each module by the ID it answers from, its calibration IDs in the order it gives them, each with the verification
//! number at the same place in its list (an engine module may give two, a main and a sub calibration); modules are
//! separated by "; ". The vehicle's folder keeps every set its modules have reported in `calibrations.toml`, a plain
//! file I can read and edit by hand:
//!
//! ```toml
//! [[calibration]]
//! first_seen = "2026-11-29 14:30:05"   # local time, when Icarus first connected to it
//! last_seen = "2026-11-30 08:10:41"    # and last
//! name = "stock"                       # optional, mine: shown beside the IDs
//!
//! [[calibration.module]]
//! module = "7E8"
//! ids = ["ICARUS-SIM-CAL01"]
//! cvns = ["1CA50F3E"]
//! ```
//!
//! **A read can come back in part**: an adapter that gives up on a slow answer says the same "no data" as a module that
//! has nothing to say, so one read may lack a module or the verification numbers. Each request is asked a second time
//! when the first gives nothing, and what was read is then compared with what the folder holds: a calibration is new
//! only when a value it gives *differs* from the set last seen. A read that is only a part of a known set (a module or a
//! number missing, nothing different) moves that set's `last_seen` and adds nothing; the recording's line says what was
//! not read, and the drive is listed with the whole set it is a part of. A read that completes a set kept in part fills
//! that entry in. A set that differs is added, or found again when the vehicle is back on an earlier one, and that is
//! said either way: a flash by another tool or a dealer shows with the day it was first met.
//!
//! Keys Icarus does not know are kept when it saves; a file that does not read is reported and left as it is, never
//! replaced. Only reads: nothing here writes to a module.

use crate::elm::ObdError;
use crate::link::Link;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The history's file in a vehicle's folder.
pub const FILE: &str = "calibrations.toml";
/// How a recording's calibration line begins.
pub const PREFIX: &str = "# calibration: ";
/// What a line says in place of what a read did not get.
const NOT_READ: &str = "(not read)";
const ID_NOT_READ: &str = "(ID not read)";
const CVN_NOT_READ: &str = "not read";

/// One module's calibrations as it reported them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Module {
    /// The ID it answers from ("7E8").
    pub module: String,
    /// Its calibration IDs, in its own order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ids: Vec<String>,
    /// Its calibration verification numbers (eight hex digits each), in its own order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cvns: Vec<String>,
    /// Keys written by hand, kept as they were.
    #[serde(flatten)]
    pub extra: toml::Table,
}

impl Module {
    pub fn new(module: &str, ids: &[&str], cvns: &[&str]) -> Module {
        Module {
            module: module.to_string(),
            ids: ids.iter().map(|s| s.to_string()).collect(),
            cvns: cvns.iter().map(|s| s.to_string()).collect(),
            extra: toml::Table::new(),
        }
    }

    fn is_empty(&self) -> bool {
        self.ids.is_empty() && self.cvns.is_empty()
    }

    /// "7E8 MAIN-ID (CVN 0A1B2C3D), SUB-ID (CVN 4E5F6071)".
    fn text(&self) -> String {
        format!("{} {}", word(&self.module), self.items())
    }

    /// Its IDs, each with the verification number at the same place; a number with no ID beside it stands alone.
    fn items(&self) -> String {
        (0..self.ids.len().max(self.cvns.len()))
            .map(|i| match (self.ids.get(i), self.cvns.get(i)) {
                (Some(id), Some(c)) => format!("{} (CVN {})", word(id), word(c)),
                (Some(id), None) => word(id),
                (None, Some(c)) => format!("(CVN {})", word(c)),
                (None, None) => String::new(),
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// A calibration ID as the line carries it: the characters the line's own punctuation is made of replaced (an ID is
/// letters, digits and dashes on every vehicle I know of; the vehicle's folder keeps it exactly as reported).
fn word(s: &str) -> String {
    s.trim()
        .chars()
        .map(|c| {
            if matches!(c, ',' | ';' | '(' | ')') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect()
}

/// The modules that reported something, in the order of their IDs.
fn sorted(modules: &[Module]) -> Vec<Module> {
    let mut m: Vec<Module> = modules.iter().filter(|m| !m.is_empty()).cloned().collect();
    m.sort_by(|a, b| a.module.cmp(&b.module));
    m
}

/// The set as one text, the modules in the order of their IDs: what a recording's line carries, and what two sets are
/// told apart by.
pub fn label(modules: &[Module]) -> String {
    sorted(modules)
        .iter()
        .map(|m| m.text())
        .collect::<Vec<_>>()
        .join("; ")
}

/// A recording's `# calibration:` line for a set read whole; None when the vehicle gave no calibration (an older
/// vehicle, or one that did not answer): then nothing is written, never a guess.
pub fn line(modules: &[Module]) -> Option<String> {
    let l = label(modules);
    (!l.is_empty()).then(|| format!("{PREFIX}{l}"))
}

/// Whether `part` holds nothing `whole` does not: each of its modules is one of `whole`'s, with no calibration ID and no
/// verification number that module does not have there. A read that lost a module or the numbers is a part of the set
/// it was read from; a set with one value different is not.
pub fn fits(part: &[Module], whole: &[Module]) -> bool {
    let part = sorted(part);
    !part.is_empty()
        && part.iter().all(|p| {
            whole.iter().any(|w| {
                w.module == p.module
                    && p.ids.iter().all(|i| w.ids.contains(i))
                    && p.cvns.iter().all(|c| w.cvns.contains(c))
            })
        })
}

/// What one connection read: the modules' calibrations, and whether a request failed outright.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    pub modules: Vec<Module>,
    /// The request for the calibration IDs (09 04), or for the verification numbers (09 06), ended in an error both
    /// times it was asked: they were not read, which is not the same as the vehicle having none.
    pub ids_failed: bool,
    pub cvns_failed: bool,
}

impl Reading {
    /// A set read whole, as far as the read itself can tell.
    pub fn of(modules: Vec<Module>) -> Reading {
        Reading {
            modules: sorted(&modules),
            ..Default::default()
        }
    }

    /// The line's text for this read by itself: what it holds, and "not read" where a request failed.
    fn text(&self) -> String {
        sorted(&self.modules)
            .iter()
            .map(|m| {
                let items = (0..m.ids.len().max(m.cvns.len()))
                    .map(|i| {
                        let id = match m.ids.get(i) {
                            Some(id) => word(id),
                            None if self.ids_failed => ID_NOT_READ.to_string(),
                            None => String::new(),
                        };
                        let cvn = match m.cvns.get(i) {
                            Some(c) => format!("(CVN {})", word(c)),
                            None if self.cvns_failed => format!("(CVN {CVN_NOT_READ})"),
                            None => String::new(),
                        };
                        [id, cvn]
                            .into_iter()
                            .filter(|p| !p.is_empty())
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("{} {items}", word(&m.module))
            })
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// The line's text for this read as a part of `whole`, a set known for the vehicle: every module and value of the
    /// whole set, "not read" in place of what this read lacks.
    fn text_against(&self, whole: &[Module]) -> String {
        sorted(whole)
            .iter()
            .map(|w| {
                let Some(m) = self.modules.iter().find(|m| m.module == w.module) else {
                    return format!("{} {NOT_READ}", word(&w.module));
                };
                let items = (0..w.ids.len().max(w.cvns.len()))
                    .map(|i| {
                        let id = match w.ids.get(i) {
                            Some(id) if m.ids.contains(id) => word(id),
                            Some(_) => ID_NOT_READ.to_string(),
                            None => String::new(),
                        };
                        let cvn = match w.cvns.get(i) {
                            Some(c) if m.cvns.contains(c) => format!("(CVN {})", word(c)),
                            Some(_) => format!("(CVN {CVN_NOT_READ})"),
                            None => String::new(),
                        };
                        [id, cvn]
                            .into_iter()
                            .filter(|p| !p.is_empty())
                            .collect::<Vec<_>>()
                            .join(" ")
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("{} {items}", word(&w.module))
            })
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// The recording's line for this read by itself (no folder to compare with); None when nothing was read.
    pub fn line(&self) -> Option<String> {
        (!sorted(&self.modules).is_empty()).then(|| format!("{PREFIX}{}", self.text()))
    }
}

/// A request asked once more when the first try gives nothing (an error, or an empty answer: an adapter that gave up
/// on a slow module says "no data" as a module with nothing to say does). The answer, and whether it failed outright:
/// an error both times, or nothing and then an error.
fn twice<T>(mut ask: impl FnMut() -> Result<Vec<T>, ObdError>) -> (Vec<T>, bool) {
    match ask() {
        Ok(v) if !v.is_empty() => (v, false),
        _ => match ask() {
            Ok(v) => (v, false),
            Err(_) => (vec![], true),
        },
    }
}

/// Each module's calibration IDs and verification numbers, read now (service 09 PIDs 04 and 06; each request once
/// more when it gives nothing; reads only). A vehicle that does not answer gives none.
pub fn read(link: &mut dyn Link) -> Reading {
    let (ids, ids_failed) = twice(|| crate::j1979::calibration_ids(link));
    let (cvns, cvns_failed) = twice(|| crate::j1979::cvns(link));
    let mut out: Vec<Module> = vec![];
    for (from, _, ids) in ids {
        match out.iter_mut().find(|m| m.module == from) {
            Some(m) => m.ids.extend(ids),
            None => out.push(Module {
                module: from,
                ids,
                ..Default::default()
            }),
        }
    }
    // every number from that module (older buses send each in its own message)
    for (from, cvns) in cvns {
        match out.iter_mut().find(|m| m.module == from) {
            Some(m) => m.cvns.extend(cvns),
            None => out.push(Module {
                module: from,
                cvns,
                ..Default::default()
            }),
        }
    }
    Reading {
        modules: sorted(&out),
        ids_failed,
        cvns_failed,
    }
}

/// What a recording's `# calibration:` line says.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tag {
    pub modules: Vec<Module>,
    /// The line says something was not read: the set is known in part.
    pub incomplete: bool,
    /// The line's own text, shown as it is for a set known in part.
    text: String,
}

impl Tag {
    /// A set read whole.
    pub fn of(modules: &[Module]) -> Tag {
        Tag {
            modules: sorted(modules),
            incomplete: false,
            text: label(modules),
        }
    }

    /// The set as the line has it: what drives are grouped by.
    pub fn label(&self) -> String {
        if self.incomplete {
            self.text.clone()
        } else {
            label(&self.modules)
        }
    }

    /// As it is shown beside a drive: one module read whole without its ID ("ICARUS-SIM-CAL01 (CVN 1CA50F3E)"),
    /// several, or a set known in part, as the line has them.
    pub fn short(&self) -> String {
        match self.modules.as_slice() {
            [one] if !self.incomplete => one.items(),
            _ => self.label(),
        }
    }
}

/// The set a calibration line's text (after its prefix) names.
fn parse(text: &str) -> Tag {
    let mut incomplete = false;
    let modules = text
        .split(';')
        .filter_map(|part| {
            let (module, rest) = part.trim().split_once(' ')?;
            let mut m = Module {
                module: module.to_string(),
                ..Default::default()
            };
            if rest.trim() == NOT_READ {
                incomplete = true;
                return None;
            }
            for item in rest.split(',') {
                let item = item.trim();
                let (id, cvn) = match item.rsplit_once("(CVN ") {
                    Some((id, c)) => (id.trim(), Some(c.trim_end_matches(')').trim())),
                    None => (item, None),
                };
                if id == ID_NOT_READ {
                    incomplete = true;
                } else if !id.is_empty() {
                    m.ids.push(id.to_string());
                }
                match cvn {
                    Some(CVN_NOT_READ) => incomplete = true,
                    Some(c) if !c.is_empty() => m.cvns.push(c.to_string()),
                    _ => {}
                }
            }
            (!m.is_empty()).then_some(m)
        })
        .collect::<Vec<_>>();
    Tag {
        modules: sorted(&modules),
        incomplete,
        text: text.trim().to_string(),
    }
}

/// The calibration a recording names in its first lines, when it names one.
pub fn of_recording(text: &str) -> Option<Tag> {
    let tag = parse(
        text.lines()
            .take_while(|l| l.starts_with('#'))
            .find_map(|l| l.strip_prefix(PREFIX))?,
    );
    (!tag.modules.is_empty() || tag.incomplete).then_some(tag)
}

/// The calibration a recording file names: only its first lines are read (the `#` lines, a few hundred bytes), so a
/// folder of long drives is sorted without reading them whole.
pub fn of_file(path: &Path) -> Option<Tag> {
    use std::io::BufRead;
    let f = std::io::BufReader::new(std::fs::File::open(path).ok()?);
    let mut head = String::new();
    for l in f.lines().take(40) {
        let l = l.ok()?;
        if !l.starts_with('#') {
            break;
        }
        head.push_str(&l);
        head.push('\n');
    }
    of_recording(&head)
}

/// What a comparison shows under a drive's name: its fuel (`fuel`: "87 E10 tank, blend 88 E8") and the calibration its
/// recording names, either alone when only one is known.
pub fn tagged(fuel: Option<String>, text: &str) -> Option<String> {
    match (
        fuel,
        of_recording(text).map(|t| format!("calibration {}", t.short())),
    ) {
        (Some(f), Some(c)) => Some(format!("{f}; {c}")),
        (f, c) => f.or(c),
    }
}

/// Drives that ran one calibration (`groups`): its label as the recordings carry it (None: they name none), and the
/// drives, in the order given.
#[derive(Clone, Debug, PartialEq)]
pub struct Group<T> {
    pub label: Option<String>,
    pub short: Option<String>,
    pub drives: Vec<T>,
}

impl<T> Group<T> {
    /// The group's heading: "Calibration ICARUS-SIM-CAL01 (CVN 1CA50F3E)", or that the recordings name none.
    pub fn heading(&self) -> String {
        match &self.short {
            Some(s) => format!("Calibration {s}"),
            None => "Calibration not recorded".into(),
        }
    }
}

/// Drives sorted into groups by the calibration each names, the groups in the order their first drive comes (a list
/// newest first gives the newest calibration first) and each group's drives in the order given. A drive whose line
/// holds a set in part (a module or a number not read that time, nothing different: `fits`) goes with the one whole
/// set among the drives it is a part of; where it is a part of two that differ (the same ID with two numbers), which
/// it ran is not known and it keeps a group of its own. No group at all when none of the drives names a calibration:
/// then there is nothing to tell them apart by.
pub fn groups<T>(drives: Vec<(T, Option<Tag>)>) -> Vec<Group<T>> {
    if drives.iter().all(|d| d.1.is_none()) {
        return vec![];
    }
    // the distinct sets the drives name
    let mut sets: Vec<Tag> = vec![];
    for t in drives.iter().filter_map(|d| d.1.as_ref()) {
        if !sets.iter().any(|s| s.label() == t.label()) {
            sets.push(t.clone());
        }
    }
    let part_of = |a: &Tag, b: &Tag| a.label() != b.label() && fits(&a.modules, &b.modules);
    // the whole set a tag belongs with: the only one it is a part of that is itself a part of no other
    let home = |t: &Tag| -> Tag {
        let whole: Vec<&Tag> = sets
            .iter()
            .filter(|b| part_of(t, b) && !sets.iter().any(|c| part_of(b, c)))
            .collect();
        match whole.as_slice() {
            [one] => (*one).clone(),
            _ => t.clone(),
        }
    };
    let mut out: Vec<Group<T>> = vec![];
    for (d, tag) in drives {
        let tag = tag.as_ref().map(home);
        let label = tag.as_ref().map(Tag::label);
        match out.iter_mut().find(|g| g.label == label) {
            Some(g) => g.drives.push(d),
            None => out.push(Group {
                label,
                short: tag.as_ref().map(Tag::short),
                drives: vec![d],
            }),
        }
    }
    out
}

/// Recordings (name, text) pooled by the calibration each names (`groups`: a set read in part goes with its whole
/// set), for `drivelog::compare::compare_pooled`: the calibration whose first drive began earliest comes first (the one
/// the others are measured against: before, then after), by each recording's `# began:` line, a recording without one
/// after those with one. With them, the names of the recordings left out because they name no calibration.
pub fn by_calibration(
    recordings: Vec<(String, String)>,
) -> (Vec<crate::drivelog::compare::Pool>, Vec<String>) {
    let mut unknown = vec![];
    let mut tagged = vec![];
    for (name, text) in recordings {
        match of_recording(&text) {
            Some(t) => {
                let hashes: Vec<String> = text
                    .lines()
                    .take_while(|l| l.starts_with('#'))
                    .map(str::to_string)
                    .collect();
                let began = crate::maintenance::began_of(&hashes);
                tagged.push((began, name, text, t));
            }
            None => unknown.push(name),
        }
    }
    // oldest first; no `# began:` line sorts last, by name
    tagged.sort_by(|a, b| (a.0.is_none(), a.0, &a.1).cmp(&(b.0.is_none(), b.0, &b.1)));
    let pools = groups(
        tagged
            .into_iter()
            .map(|(_, name, text, t)| ((name, text), Some(t)))
            .collect(),
    )
    .into_iter()
    .map(|g| (g.short.unwrap_or_default(), g.drives))
    .collect();
    (pools, unknown)
}

/// One set of calibrations the vehicle's modules reported, and when.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Seen {
    /// Local time, "YYYY-MM-DD HH:MM:SS": when Icarus first connected to the vehicle running it, and last.
    pub first_seen: String,
    pub last_seen: String,
    /// A name of my own ("stock", "after the TSB reflash"), written by hand.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, rename = "module")]
    pub modules: Vec<Module>,
    #[serde(flatten)]
    pub extra: toml::Table,
}

impl Seen {
    /// "ICARUS-SIM-CAL01 (CVN 1CA50F3E), first seen 2026-11-29 14:30:05, last 2026-11-30 08:10:41", with its name
    /// when it has one.
    pub fn words(&self) -> String {
        let name = if self.name.trim().is_empty() {
            String::new()
        } else {
            format!("{}: ", self.name.trim())
        };
        format!(
            "{name}{}, first seen {}, last {}",
            Tag::of(&self.modules).short(),
            self.first_seen,
            self.last_seen
        )
    }
}

/// A vehicle's calibrations over time, oldest first; top-level keys Icarus does not know are kept in `extra`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct History {
    #[serde(default, rename = "calibration")]
    pub seen: Vec<Seen>,
    #[serde(flatten)]
    pub extra: toml::Table,
}

const HEAD: &str = "# Icarus: the calibrations this vehicle's modules have reported (calibration IDs and verification numbers, CVNs:\n\
# OBD-II service 09), each set with when Icarus first and last connected to it. A new set means the module was flashed\n\
# (a tune, a dealer update). name = \"...\" is yours to add; keys of your own are kept when Icarus saves, comments other\n\
# than these lines are not. On this computer only.\n";

impl History {
    /// Where the set last connected to is (the later entry when two were last seen at the same moment).
    fn latest_at(&self) -> Option<usize> {
        (0..self.seen.len()).max_by(|a, b| {
            self.seen[*a]
                .last_seen
                .cmp(&self.seen[*b].last_seen)
                .then(a.cmp(b))
        })
    }

    /// The entry of the set last connected to.
    pub fn latest(&self) -> Option<&Seen> {
        self.latest_at().map(|i| &self.seen[i])
    }

    /// The name I gave the set with this label, when I gave it one.
    pub fn name_of(&self, set: &str) -> Option<&str> {
        self.seen
            .iter()
            .find(|s| label(&s.modules) == set)
            .map(|s| s.name.trim())
            .filter(|n| !n.is_empty())
    }
}

/// The history in a vehicle's folder (none yet: empty). A file that does not read says where and why, never taken as
/// empty: a set added over it would lose the others.
pub fn load(dir: &Path) -> Result<History, String> {
    let p = dir.join(FILE);
    let text = match std::fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(History::default()),
        Err(e) => return Err(format!("{}: {e}", p.display())),
    };
    toml::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))
}

/// What keeping a connection's calibrations found.
#[derive(Clone, Debug, PartialEq)]
pub struct Kept {
    pub path: PathBuf,
    /// This set was not in the folder before.
    pub new: bool,
    /// The read was only a part of the set it was taken for (a module or a number not read): nothing was added.
    pub incomplete: bool,
    /// The set last connected to before this one, when this read is of another set (a new one, or an earlier one the
    /// vehicle is back on): the module was flashed in between.
    pub before: Option<Seen>,
    /// The set as kept.
    pub now: Seen,
    /// The recording's line for this read: the set, with what was not read said.
    pub line: String,
}

impl Kept {
    /// What to say when the calibration is not the one last seen: nothing for the same set again, a part of it, or the
    /// first one met.
    pub fn changed(&self) -> Option<String> {
        let b = self.before.as_ref()?;
        Some(format!(
            "The calibration changed: now {}; it was {} when last seen ({}). Kept in the vehicle's {FILE}.",
            self.line.strip_prefix(PREFIX).unwrap_or(&self.line),
            label(&b.modules),
            b.last_seen
        ))
    }

    /// The modules whose calibration is not the one they had in the set last seen (each by the ID it answers from):
    /// none when the set is that one, or a part of it.
    pub fn changed_modules(&self) -> Vec<&str> {
        let Some(b) = &self.before else {
            return vec![];
        };
        self.now
            .modules
            .iter()
            .filter(|m| {
                !b.modules
                    .iter()
                    .any(|o| o.module == m.module && o.ids == m.ids && o.cvns == m.cvns)
            })
            .map(|m| m.module.as_str())
            .collect()
    }
}

/// The request ID of the OBD-II module that answers from `answer`: 7E0-7E7 for 7E8-7EF, 18DAxxF1 for 18DAF1xx.
fn request_id(answer: &str) -> Option<u32> {
    let rx = u32::from_str_radix(answer.trim(), 16).ok()?;
    match rx {
        0x7E8..=0x7EF => Some(rx - 8),
        r if r & 0xFFFF_FF00 == 0x18DA_F100 => Some(0x18DA_00F1 | (r & 0xFF) << 8),
        _ => None,
    }
}

/// Keeps what a connection read at `at` ("YYYY-MM-DD HH:MM:SS", local time) in the history in `dir`, the folder locked
/// (flock) from reading the file to writing it, so the window and the command line connecting at once lose nothing.
///
/// The read is taken for, in this order: the set last seen, when it is that set or a part of it (`fits`); another set
/// kept, when it is that set, or a part of that one alone; the set last seen filled in, when that one is a part of this
/// read (it was kept from a read in part); else a new set. Only a set other than the one last seen is a change. A
/// history that does not read is refused, not replaced.
pub fn keep_in(dir: &Path, read: &Reading, at: &str) -> Result<Kept, String> {
    use std::os::unix::io::AsRawFd;
    // a guest's vehicle leaves nothing (ICA-172): asked before the folder is even made
    crate::guest::writes("the calibration history")?;
    let modules = sorted(&read.modules);
    let set = label(&modules);
    if set.is_empty() {
        return Err("the vehicle gave no calibration".into());
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let held = std::fs::File::open(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if unsafe { libc::flock(held.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(format!(
            "{}: {}",
            dir.display(),
            std::io::Error::last_os_error()
        ));
    }
    let mut h = load(dir)?;
    let latest = h.latest_at();
    let before = latest.map(|i| h.seen[i].clone());
    let same = |s: &Seen| label(&s.modules) == set;
    let part = |s: &Seen| !same(s) && fits(&modules, &s.modules);
    let others = |want: &dyn Fn(&Seen) -> bool| -> Vec<usize> {
        (0..h.seen.len())
            .filter(|i| Some(*i) != latest && want(&h.seen[*i]))
            .collect()
    };
    // (the entry, the read is only a part of it, the entry is filled in from the read)
    let found: Option<(usize, bool, bool)> = match latest {
        Some(l) if same(&h.seen[l]) => Some((l, false, false)),
        Some(l) if part(&h.seen[l]) => Some((l, true, false)),
        _ => match (others(&same).as_slice(), others(&part).as_slice(), latest) {
            ([i, ..], _, _) => Some((*i, false, false)),
            ([], [i], _) => Some((*i, true, false)),
            ([], _, Some(l)) if fits(&h.seen[l].modules, &modules) => Some((l, false, true)),
            _ => None,
        },
    };
    let moved = |s: &mut Seen| {
        if s.last_seen.as_str() < at {
            s.last_seen = at.to_string();
        }
    };
    let (at_entry, new, incomplete) = match found {
        Some((i, incomplete, fill)) => {
            if fill {
                // hand-written keys of a module stay with it
                let old = std::mem::take(&mut h.seen[i].modules);
                h.seen[i].modules = modules
                    .iter()
                    .map(|m| Module {
                        extra: old
                            .iter()
                            .find(|o| o.module == m.module)
                            .map(|o| o.extra.clone())
                            .unwrap_or_default(),
                        ..m.clone()
                    })
                    .collect();
            }
            moved(&mut h.seen[i]);
            (i, false, incomplete)
        }
        None => {
            h.seen.push(Seen {
                first_seen: at.to_string(),
                last_seen: at.to_string(),
                name: String::new(),
                modules: modules.clone(),
                extra: toml::Table::new(),
            });
            (h.seen.len() - 1, true, false)
        }
    };
    let now = h.seen[at_entry].clone();
    let line = format!(
        "{PREFIX}{}",
        if incomplete {
            read.text_against(&now.modules)
        } else if new {
            // a set not known before: what this read holds, a failed request said
            read.text()
        } else {
            label(&now.modules)
        }
    );
    let body = toml::to_string(&h).map_err(|e| e.to_string())?;
    let path = dir.join(FILE);
    // whole or not at all (a file of this process's own, synced, renamed over the history)
    crate::vehicles::write_replacing(&path, &format!("{HEAD}\n{body}"))?;
    drop(held);
    Ok(Kept {
        path,
        new,
        incomplete,
        before: before.filter(|_| Some(at_entry) != latest),
        now,
        line,
    })
}

/// Where a vehicle's calibration history is kept: its garage folder (made when missing), or Icarus's state folder for
/// the simulated vehicle, as its record is.
pub fn folder(vin: &str) -> Result<PathBuf, String> {
    crate::record::path(vin)?
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| "no folder".into())
}

/// Keeps what a connection read in the vehicle's folder (`keep_in`, now). Nothing is kept, and nothing is an error,
/// for a vehicle that gave none or whose VIN did not read (a folder is by VIN), for a replayed capture (its VIN is
/// masked) or a VIN that names no vehicle (`garage::storable`), and in a guest session.
pub fn keep(vin: Option<&str>, read: &Reading) -> Result<Option<Kept>, String> {
    // a guest session keeps nothing (ICA-172), and says nothing of it: this runs at every connect, where a refusal
    // would only be noise, as for the code history
    if crate::guest::on() {
        return Ok(None);
    }
    let Some(vin) = vin
        .map(str::trim)
        .filter(|v| *v == crate::sim::VIN || crate::garage::storable(v))
    else {
        return Ok(None);
    };
    if label(&read.modules).is_empty() {
        return Ok(None);
    }
    keep_in(&folder(vin)?, read, &crate::fuel::now(true)).map(Some)
}

/// What a connection has of the vehicle's calibration: the line for a recording made on it, and what to say.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Connected {
    /// The `# calibration:` line (`drive::Plan::calibration`); None when the vehicle gave none.
    pub line: Option<String>,
    /// That the calibration is not the one last seen, or why it could not be kept.
    pub said: Option<String>,
}

/// The calibrations read from the vehicle now and kept in its folder: what a connection does once (the window,
/// `icarus record`); a recording started on that connection takes the line from here and does not ask again.
///
/// A module whose calibration changed (a reflash, another module) may answer now what it refused before (ICA-229):
/// what the vehicle's record keeps it refused for good is asked again, from this connection on (`Link::forget`) and on
/// the next ones (`record::ask_again`), once; refused again, it is spared again.
pub fn read_and_keep(link: &mut dyn Link, vin: Option<&str>) -> Connected {
    let read = read(link);
    match keep(vin, &read) {
        Ok(Some(k)) => {
            let places: Vec<(u32, Option<u8>)> = k
                .changed_modules()
                .into_iter()
                .filter_map(request_id)
                .map(|tx| (tx, None))
                .collect();
            for (tx, ext) in &places {
                link.forget(*tx, *ext);
            }
            let kept = match vin {
                Some(v) if !places.is_empty() => crate::record::ask_again(v, &places),
                _ => Ok(0),
            };
            let again = match kept {
                Ok(0) => None,
                Ok(n) => Some(format!(
                    " The {n} read(s) it refused before are asked again."
                )),
                Err(e) => Some(format!(
                    " What it refused before is asked again on this connection; the vehicle's record was not \
                     updated: {e}"
                )),
            };
            Connected {
                said: k.changed().map(|s| s + again.as_deref().unwrap_or("")),
                line: Some(k.line),
            }
        }
        Ok(None) => Connected {
            line: read.line(),
            said: None,
        },
        Err(e) => Connected {
            line: read.line(),
            said: Some(format!("The calibration was not kept: {e}")),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The simulated vehicle's calibrations as a recording's line carries them.
    const SIM: &str = "7E8 ICARUS-SIM-CAL01 (CVN 1CA50F3E); 7E9 ICARUS-SIM-TCM01";

    fn dir(tag: &str) -> PathBuf {
        let d = crate::test_home().join(format!("calibration-{tag}"));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A made-up vehicle's whole set: an engine module with a main and a sub calibration, and a transmission module.
    fn whole() -> Vec<Module> {
        vec![
            Module::new(
                "7E8",
                &["MADE-UP-MAIN", "MADE-UP-SUB"],
                &["0A1B2C3D", "4E5F6071"],
            ),
            Module::new("7E9", &["MADE-UP-TRANS"], &["8293A4B5"]),
        ]
    }

    /// ICA-113: the simulated vehicle's calibration read as a connection reads it, written as a recording's line and read
    /// back from it.
    #[test]
    fn the_simulated_vehicles_calibration_as_a_line_and_back() {
        let mut elm = crate::elm::Elm::connect(Box::new(crate::sim::SimCar::new())).unwrap();
        let r = read(&mut elm);
        assert!(!r.ids_failed && !r.cvns_failed);
        // the engine module gives an ID and its verification number, the transmission module an ID alone
        assert_eq!(
            r.modules,
            [
                Module::new("7E8", &["ICARUS-SIM-CAL01"], &["1CA50F3E"]),
                Module::new("7E9", &["ICARUS-SIM-TCM01"], &[]),
            ]
        );
        let l = line(&r.modules).unwrap();
        assert_eq!(l, format!("# calibration: {SIM}"));
        assert_eq!(r.line(), Some(l.clone()));
        let tag = of_recording(&format!("# adapter: x\n{l}\ntime_s,\"a\"\n0,1\n")).unwrap();
        assert_eq!(tag.modules, r.modules);
        assert!(!tag.incomplete);
        assert_eq!(tag.short(), SIM);
        // one module alone is shown without its ID
        assert_eq!(
            Tag::of(&r.modules[..1]).short(),
            "ICARUS-SIM-CAL01 (CVN 1CA50F3E)"
        );
        assert_eq!(
            line(&[]),
            None,
            "no calibration read: no line, never a guess"
        );
        assert_eq!(Reading::default().line(), None);
        assert_eq!(of_recording("# adapter: x\ntime_s\n"), None);
        // a line after the header's rows is not a header line
        assert_eq!(of_recording(&format!("time_s\n{l}\n")), None);
    }

    /// An engine module with a main and a sub calibration and a second module: each ID with its own number, in order,
    /// whatever order the modules were read in; a number without an ID and an ID without a number are kept as they are.
    #[test]
    fn two_calibrations_a_module_and_two_modules() {
        let m = vec![whole()[1].clone(), whole()[0].clone()];
        let l = line(&m).unwrap();
        assert_eq!(
            l,
            "# calibration: 7E8 MADE-UP-MAIN (CVN 0A1B2C3D), MADE-UP-SUB (CVN 4E5F6071); 7E9 MADE-UP-TRANS (CVN 8293A4B5)"
        );
        let tag = of_recording(&format!("{l}\ntime_s\n")).unwrap();
        assert_eq!(tag.modules, whole());
        assert_eq!(tag.label(), label(&m));
        assert_eq!(tag.short(), tag.label(), "several modules keep their IDs");
        let odd = vec![Module::new("7E8", &["ONE", "TWO"], &["AAAA0000"])];
        assert_eq!(label(&odd), "7E8 ONE (CVN AAAA0000), TWO");
        assert_eq!(parse(&label(&odd)).modules, odd);
        let lone = vec![Module::new("7E8", &[], &["AAAA0000"])];
        assert_eq!(label(&lone), "7E8 (CVN AAAA0000)");
        assert_eq!(parse(&label(&lone)).modules, lone);
        // an ID holding the line's own punctuation cannot break the line
        let l = line(&[Module::new("7E8", &["A,B;C(D)"], &[])]).unwrap();
        assert_eq!(l, "# calibration: 7E8 A_B_C_D_");
    }

    /// Each request is asked once more when the first try gives nothing, and a request that fails outright is told
    /// from a vehicle that has nothing to give.
    #[test]
    fn a_request_is_asked_once_more_when_it_gives_nothing() {
        let asks = std::cell::Cell::new(0);
        let answers = |script: &'static [Result<&'static [u8], ()>]| {
            asks.set(0);
            twice(|| {
                let k = asks.get();
                asks.set(k + 1);
                match script[k] {
                    Ok(v) => Ok(v.to_vec()),
                    Err(()) => Err(ObdError::Timeout("made up".into())),
                }
            })
        };
        // answered the first time: not asked again
        assert_eq!(answers(&[Ok(&[1])]), (vec![1], false));
        assert_eq!(asks.get(), 1);
        // a timeout, or "no data" from an adapter that gave up, then the answer
        assert_eq!(answers(&[Err(()), Ok(&[2])]), (vec![2], false));
        assert_eq!(answers(&[Ok(&[]), Ok(&[3])]), (vec![3], false));
        assert_eq!(asks.get(), 2);
        // nothing both times: the vehicle gives none, and that is not a failure
        assert_eq!(answers(&[Ok(&[]), Ok(&[])]), (vec![], false));
        assert_eq!(answers(&[Err(()), Ok(&[])]), (vec![], false));
        // an error both times, or nothing and then an error: not read
        assert_eq!(answers(&[Err(()), Err(())]), (vec![], true));
        assert_eq!(answers(&[Ok(&[]), Err(())]), (vec![], true));
        // a read whose request for the numbers failed says so in its line, by itself
        let r = Reading {
            modules: vec![Module::new("7E8", &["MADE-UP-MAIN", "MADE-UP-SUB"], &[])],
            cvns_failed: true,
            ..Default::default()
        };
        assert_eq!(
            r.line().unwrap(),
            "# calibration: 7E8 MADE-UP-MAIN (CVN not read), MADE-UP-SUB (CVN not read)"
        );
        let r = Reading {
            modules: vec![Module::new("7E8", &[], &["0A1B2C3D"])],
            ids_failed: true,
            ..Default::default()
        };
        assert_eq!(
            r.line().unwrap(),
            "# calibration: 7E8 (ID not read) (CVN 0A1B2C3D)"
        );
    }

    /// The vehicle's folder keeps each set once: seen again, only its last day moves; a new set is added and said, with
    /// the one before it; a name and keys written by hand survive; a file that does not read is refused and left alone.
    #[test]
    fn the_folder_keeps_each_set_with_when_it_was_seen() {
        let d = dir("history");
        let stock = Reading::of(vec![Module::new("7E8", &["MADE-UP-STOCK"], &["11112222"])]);
        let k = keep_in(&d, &stock, "2026-11-01 08:00:00").unwrap();
        assert!(k.new && k.before.is_none() && k.changed().is_none());
        assert_eq!(k.line, "# calibration: 7E8 MADE-UP-STOCK (CVN 11112222)");
        let k = keep_in(&d, &stock, "2026-11-05 17:30:00").unwrap();
        assert!(!k.new && !k.incomplete && k.changed().is_none());
        let h = load(&d).unwrap();
        assert_eq!(h.seen.len(), 1);
        assert_eq!(
            (h.seen[0].first_seen.as_str(), h.seen[0].last_seen.as_str()),
            ("2026-11-01 08:00:00", "2026-11-05 17:30:00")
        );
        // named by hand, with a key of my own on the entry, one on its module and one at the top
        let text = std::fs::read_to_string(d.join(FILE)).unwrap();
        assert!(text.starts_with("# Icarus: the calibrations"), "{text}");
        let text = text
            .replace(
                "first_seen =",
                "name = \"stock\"\nflashed_by = \"the factory\"\nfirst_seen =",
            )
            .replace("module = \"7E8\"", "module = \"7E8\"\npart = \"made-up\"");
        std::fs::write(d.join(FILE), format!("owner_note = \"mine\"\n{text}")).unwrap();
        // the same CALID with another CVN is another calibration: an edit of the same software
        let tuned = Reading::of(vec![Module::new("7E8", &["MADE-UP-STOCK"], &["33334444"])]);
        let k = keep_in(&d, &tuned, "2026-11-20 09:15:00").unwrap();
        assert!(k.new);
        let said = k.changed().unwrap();
        assert!(
            said.contains("now 7E8 MADE-UP-STOCK (CVN 33334444)")
                && said.contains(
                    "it was 7E8 MADE-UP-STOCK (CVN 11112222) when last seen (2026-11-05 17:30:00)"
                ),
            "{said}"
        );
        let text = std::fs::read_to_string(d.join(FILE)).unwrap();
        for kept in [
            "owner_note = \"mine\"",
            "flashed_by = \"the factory\"",
            "part = \"made-up\"",
            "name = \"stock\"",
        ] {
            assert!(text.contains(kept), "{kept} lost:\n{text}");
        }
        let h = load(&d).unwrap();
        assert_eq!(h.seen.len(), 2);
        assert_eq!(h.name_of(&label(&stock.modules)), Some("stock"));
        assert_eq!(h.name_of(&label(&tuned.modules)), None);
        assert_eq!(h.latest().unwrap().modules, tuned.modules);
        assert_eq!(
            h.seen[0].words(),
            "stock: MADE-UP-STOCK (CVN 11112222), first seen 2026-11-01 08:00:00, last 2026-11-05 17:30:00"
        );
        // a file that does not read is reported and left as it is
        std::fs::write(d.join(FILE), "[[calibration]\nbroken").unwrap();
        let e = keep_in(&d, &stock, "2026-11-26 10:00:00").unwrap_err();
        assert!(e.contains(FILE), "{e}");
        assert_eq!(
            std::fs::read_to_string(d.join(FILE)).unwrap(),
            "[[calibration]\nbroken"
        );
        assert!(keep_in(&d, &Reading::default(), "2026-11-26 10:00:00").is_err());
    }

    /// Stock, a tune, and stock again: the change is said both times, back on the earlier set as well, and the earlier
    /// set's own entry is the one found again (nothing added); the same set again after that is no change.
    #[test]
    fn going_back_to_an_earlier_calibration_is_said() {
        let d = dir("back");
        let stock = Reading::of(vec![Module::new("7E8", &["MADE-UP-STOCK"], &["11112222"])]);
        let tuned = Reading::of(vec![Module::new("7E8", &["MADE-UP-TUNE"], &["33334444"])]);
        assert_eq!(
            keep_in(&d, &stock, "2026-11-01 08:00:00")
                .unwrap()
                .changed(),
            None
        );
        let k = keep_in(&d, &tuned, "2026-11-10 08:00:00").unwrap();
        assert!(k.new && k.changed().unwrap().contains("now 7E8 MADE-UP-TUNE"));
        let k = keep_in(&d, &stock, "2026-11-20 08:00:00").unwrap();
        assert!(!k.new);
        let said = k.changed().unwrap();
        assert!(
            said.contains("now 7E8 MADE-UP-STOCK (CVN 11112222)")
                && said.contains(
                    "it was 7E8 MADE-UP-TUNE (CVN 33334444) when last seen (2026-11-10 08:00:00)"
                ),
            "{said}"
        );
        let h = load(&d).unwrap();
        assert_eq!(h.seen.len(), 2);
        assert_eq!(h.latest().unwrap().modules, stock.modules);
        assert_eq!(
            (h.seen[0].first_seen.as_str(), h.seen[0].last_seen.as_str()),
            ("2026-11-01 08:00:00", "2026-11-20 08:00:00")
        );
        // on stock again: no change
        assert_eq!(
            keep_in(&d, &stock, "2026-11-21 08:00:00")
                .unwrap()
                .changed(),
            None
        );
        // and the tune again: said, and its entry found again
        let k = keep_in(&d, &tuned, "2026-11-22 08:00:00").unwrap();
        assert!(!k.new && k.changed().is_some());
        assert_eq!(load(&d).unwrap().seen.len(), 2);
    }

    /// A read that comes back in part (the numbers not answered in time, or a module late) is the set last seen, not a
    /// new calibration: nothing is added and no change is said, its `last_seen` moves, and the recording's line says
    /// what was not read.
    #[test]
    fn a_read_in_part_is_not_a_new_calibration() {
        let d = dir("part");
        keep_in(&d, &Reading::of(whole()), "2026-11-01 08:00:00").unwrap();
        // the request for the numbers timed out: the adapter says "no data", as for a vehicle with none
        let no_cvns = Reading::of(vec![
            Module::new("7E8", &["MADE-UP-MAIN", "MADE-UP-SUB"], &[]),
            Module::new("7E9", &["MADE-UP-TRANS"], &[]),
        ]);
        let k = keep_in(&d, &no_cvns, "2026-11-02 08:00:00").unwrap();
        assert!(!k.new && k.incomplete && k.changed().is_none(), "{k:?}");
        assert_eq!(
            k.line,
            "# calibration: 7E8 MADE-UP-MAIN (CVN not read), MADE-UP-SUB (CVN not read); 7E9 MADE-UP-TRANS (CVN not read)"
        );
        // the transmission module answered late: it is missing from both answers
        let no_module = Reading::of(vec![whole()[0].clone()]);
        let k = keep_in(&d, &no_module, "2026-11-03 08:00:00").unwrap();
        assert!(!k.new && k.incomplete && k.changed().is_none(), "{k:?}");
        assert_eq!(
            k.line,
            "# calibration: 7E8 MADE-UP-MAIN (CVN 0A1B2C3D), MADE-UP-SUB (CVN 4E5F6071); 7E9 (not read)"
        );
        // one of the engine module's two numbers
        let one_cvn = Reading::of(vec![
            Module::new("7E8", &["MADE-UP-MAIN", "MADE-UP-SUB"], &["4E5F6071"]),
            whole()[1].clone(),
        ]);
        let k = keep_in(&d, &one_cvn, "2026-11-04 08:00:00").unwrap();
        assert!(k.incomplete);
        assert_eq!(
            k.line,
            "# calibration: 7E8 MADE-UP-MAIN (CVN not read), MADE-UP-SUB (CVN 4E5F6071); 7E9 MADE-UP-TRANS (CVN 8293A4B5)"
        );
        let h = load(&d).unwrap();
        assert_eq!(h.seen.len(), 1, "{h:?}");
        assert_eq!(h.seen[0].modules, whole());
        assert_eq!(
            (h.seen[0].first_seen.as_str(), h.seen[0].last_seen.as_str()),
            ("2026-11-01 08:00:00", "2026-11-04 08:00:00")
        );
        // each of those lines reads back as a part of the whole set, marked as known in part
        for l in [
            "# calibration: 7E8 MADE-UP-MAIN (CVN not read), MADE-UP-SUB (CVN not read); 7E9 MADE-UP-TRANS (CVN not read)",
            "# calibration: 7E8 MADE-UP-MAIN (CVN 0A1B2C3D), MADE-UP-SUB (CVN 4E5F6071); 7E9 (not read)",
            "# calibration: 7E8 MADE-UP-MAIN (CVN not read), MADE-UP-SUB (CVN 4E5F6071); 7E9 MADE-UP-TRANS (CVN 8293A4B5)",
        ] {
            let tag = of_recording(&format!("{l}\ntime_s\n")).unwrap();
            assert!(tag.incomplete && fits(&tag.modules, &whole()), "{l}");
            assert_eq!(format!("{PREFIX}{}", tag.label()), l);
        }
        // a part with one value that differs is another calibration: the same ID, a new number, the module late
        let flashed = Reading::of(vec![Module::new(
            "7E8",
            &["MADE-UP-MAIN", "MADE-UP-SUB"],
            &["FFFF0000", "4E5F6071"],
        )]);
        let k = keep_in(&d, &flashed, "2026-11-05 08:00:00").unwrap();
        assert!(k.new && !k.incomplete && k.changed().is_some());
        assert_eq!(load(&d).unwrap().seen.len(), 2);
        assert!(!fits(&flashed.modules, &whole()));
        assert!(fits(&no_cvns.modules, &whole()) && !fits(&whole(), &no_cvns.modules));
        assert!(!fits(&[], &whole()));
    }

    /// The first read of a vehicle came back in part: the whole read that follows fills that entry in (one set, its
    /// first day kept, a key written by hand on its module kept), and is no change.
    #[test]
    fn a_whole_read_fills_in_a_set_kept_in_part() {
        let d = dir("fill");
        let first = Reading::of(vec![Module::new(
            "7E8",
            &["MADE-UP-MAIN", "MADE-UP-SUB"],
            &[],
        )]);
        let k = keep_in(&d, &first, "2026-11-01 08:00:00").unwrap();
        assert!(k.new && !k.incomplete);
        assert_eq!(k.line, "# calibration: 7E8 MADE-UP-MAIN, MADE-UP-SUB");
        let text = std::fs::read_to_string(d.join(FILE))
            .unwrap()
            .replace("module = \"7E8\"", "module = \"7E8\"\npart = \"made-up\"");
        std::fs::write(d.join(FILE), text).unwrap();
        let k = keep_in(&d, &Reading::of(whole()), "2026-11-02 08:00:00").unwrap();
        assert!(!k.new && !k.incomplete && k.changed().is_none(), "{k:?}");
        assert_eq!(k.line, format!("{PREFIX}{}", label(&whole())));
        let h = load(&d).unwrap();
        assert_eq!(h.seen.len(), 1);
        assert_eq!(label(&h.seen[0].modules), label(&whole()));
        assert_eq!(
            (h.seen[0].first_seen.as_str(), h.seen[0].last_seen.as_str()),
            ("2026-11-01 08:00:00", "2026-11-02 08:00:00")
        );
        assert!(std::fs::read_to_string(d.join(FILE))
            .unwrap()
            .contains("part = \"made-up\""));
        // and a read in part after that is a part of it again
        let k = keep_in(&d, &first, "2026-11-03 08:00:00").unwrap();
        assert!(!k.new && k.incomplete);
        assert_eq!(load(&d).unwrap().seen.len(), 1);
    }

    /// ICA-229 review: a calibration's module is named by the ID it answers from; the request ID its refusals are kept
    /// under is the OBD-II pairing's, and nothing else is taken for one.
    #[test]
    fn the_request_id_of_a_calibrations_module() {
        assert_eq!(request_id("7E8"), Some(0x7E0));
        assert_eq!(request_id("7EF"), Some(0x7E7));
        assert_eq!(request_id("18DAF110"), Some(0x18DA_10F1));
        for not in ["7E0", "700", "758", "7F0", "18DA10F1", "", "not an ID"] {
            assert_eq!(request_id(not), None, "{not:?}");
        }
    }

    /// ICA-229's done on the simulated vehicle (a made-up VIN, its folder in the test home): the reads the engine
    /// computer refused for good are spared on the next connection; once it reads another calibration at connect (a
    /// reflash), they are asked again, the software version it has now is answered, and what it still refuses is spared
    /// again on the connection after.
    #[test]
    fn a_reflashed_module_is_asked_again_what_it_refused_before() {
        const VIN: &str = "ZZFICARUSRFLSH001";
        let folder = folder(VIN).unwrap();
        assert!(folder.starts_with(crate::test_home()), "{folder:?}");
        let _ = std::fs::remove_dir_all(&folder);
        // as the window connects: the record remembered, the calibration read and kept; then the software version
        // (22 F189) by itself, before anything else of the module is read, and the engine's identity
        let connect = |car: crate::sim::SimCar| {
            let mut elm = crate::elm::Elm::connect(Box::new(car.with_vin(VIN))).unwrap();
            elm.remember(&crate::record::load_in(&crate::record::path(VIN).unwrap()));
            let c = read_and_keep(&mut elm, Some(VIN));
            let version = crate::uds::read_data(&mut elm, 0x7E0, 0x7E8, 0x22, 0xF189).unwrap();
            let spared = elm.spared;
            crate::uds::module_identity_notes(&mut elm, 0x7E0, 0x7E8).unwrap();
            crate::record::merge(VIN, &elm.take_outcomes(), "sim", "CAN").unwrap();
            (c.said, (version, spared), elm.spared)
        };
        let refused = crate::uds::DataAnswer::Refused(0x31);
        let (said, (version, _), spared) = connect(crate::sim::SimCar::new());
        assert_eq!(
            (said, version, spared),
            (None, refused.clone(), 0),
            "the first connection asks everything"
        );
        let (said, version, before) = connect(crate::sim::SimCar::new());
        assert_eq!((said, version), (None, (refused, 1)), "spared");
        let (said, version, spared) = connect(crate::sim::SimCar::new().reflashed());
        let said = said.unwrap_or_default();
        assert!(
            said.contains("The calibration changed") && said.contains("asked again"),
            "{said}"
        );
        assert_eq!(
            version,
            (crate::uds::DataAnswer::Data(b"2.0".to_vec()), 0),
            "asked again once the calibration was read, and answered"
        );
        assert_eq!(spared, 0, "every read it refused is asked again");
        let (said, _, spared) = connect(crate::sim::SimCar::new().reflashed());
        assert!(
            said.is_none() && spared > 0 && spared < before,
            "asked once: what it still refuses is spared again ({spared} of {before})"
        );
        let _ = std::fs::remove_dir_all(&folder);
    }

    /// ICA-113's done: connecting to the simulated vehicle leaves its calibration in its folder (the state folder's `sim`,
    /// as its record is), and a vehicle whose VIN did not read keeps nothing.
    #[test]
    fn the_simulated_vehicles_folder_holds_them_after_connecting() {
        let mut elm = crate::elm::Elm::connect(Box::new(crate::sim::SimCar::new())).unwrap();
        let vin = crate::j1979::vin(&mut elm).unwrap();
        assert_eq!(vin.as_deref(), Some(crate::sim::VIN));
        let c = read_and_keep(&mut elm, vin.as_deref());
        assert_eq!(c.said, None);
        assert_eq!(c.line, Some(format!("{PREFIX}{SIM}")));
        let d = folder(crate::sim::VIN).unwrap();
        assert!(d.starts_with(crate::test_home()), "{d:?}");
        let h = load(&d).unwrap();
        assert!(
            h.seen.iter().any(|s| label(&s.modules) == SIM),
            "the folder holds the sim's calibration: {h:?}"
        );
        // no VIN: nothing kept, the line still written from the read
        let c = read_and_keep(&mut elm, None);
        assert_eq!((c.line, c.said), (Some(format!("{PREFIX}{SIM}")), None));
        assert_eq!(keep(None, &read(&mut elm)), Ok(None));
        assert_eq!(keep(Some(crate::sim::VIN), &Reading::default()), Ok(None));
    }

    /// Drives sorted by the calibration each names: the groups in the order of their first drive, the drives that name
    /// none in a group of their own, and no groups when none names one.
    #[test]
    fn drives_group_by_calibration() {
        let tag = |cvn: &str| Some(Tag::of(&[Module::new("7E8", &["MADE-UP"], &[cvn])]));
        let g = groups(vec![
            ("d5", tag("BBBB0000")),
            ("d4", tag("BBBB0000")),
            ("d3", None),
            ("d2", tag("AAAA0000")),
            ("d1", tag("BBBB0000")),
        ]);
        assert_eq!(
            g.iter()
                .map(|g| (g.heading(), g.drives.clone()))
                .collect::<Vec<_>>(),
            [
                (
                    "Calibration MADE-UP (CVN BBBB0000)".to_string(),
                    vec!["d5", "d4", "d1"]
                ),
                ("Calibration not recorded".to_string(), vec!["d3"]),
                ("Calibration MADE-UP (CVN AAAA0000)".to_string(), vec!["d2"]),
            ]
        );
        assert!(groups(vec![("a", None), ("b", None)]).is_empty());
        assert!(groups::<&str>(vec![]).is_empty());
    }

    /// A drive whose line holds a set in part is listed with the whole set it is a part of, not under a calibration of
    /// its own; where it could be a part of two sets that differ, it keeps its own group.
    #[test]
    fn a_drive_read_in_part_groups_with_its_whole_set() {
        let of = |l: &str| of_recording(&format!("# calibration: {l}\ntime_s\n"));
        let full = label(&whole());
        let g = groups(vec![
            (
                "late-module",
                of("7E8 MADE-UP-MAIN (CVN 0A1B2C3D), MADE-UP-SUB (CVN 4E5F6071); 7E9 (not read)"),
            ),
            ("whole", of(&full)),
            (
                "no-numbers",
                of("7E8 MADE-UP-MAIN (CVN not read), MADE-UP-SUB (CVN not read); 7E9 MADE-UP-TRANS (CVN not read)"),
            ),
            // recorded before the folder knew the whole set: a part with nothing saying so
            ("first-ever", of("7E8 MADE-UP-MAIN, MADE-UP-SUB")),
        ]);
        assert_eq!(g.len(), 1, "{g:?}");
        assert_eq!(g[0].label.as_deref(), Some(full.as_str()));
        assert_eq!(
            g[0].drives,
            ["late-module", "whole", "no-numbers", "first-ever"]
        );
        // the same ID under two numbers: a drive with the number not read could be either
        let g = groups(vec![
            ("stock", of("7E8 MADE-UP (CVN AAAA0000)")),
            ("tuned", of("7E8 MADE-UP (CVN BBBB0000)")),
            ("which", of("7E8 MADE-UP (CVN not read)")),
        ]);
        assert_eq!(
            g.iter().map(|g| g.heading()).collect::<Vec<_>>(),
            [
                "Calibration MADE-UP (CVN AAAA0000)",
                "Calibration MADE-UP (CVN BBBB0000)",
                "Calibration 7E8 MADE-UP (CVN not read)",
            ]
        );
        // pooled for a comparison the same way: the part with its whole set
        let rec = |began: &str, l: &str| {
            format!("# adapter: x\n# began: {began}\n# calibration: {l}\ntime_s,\"a\"\n0,1\n")
        };
        let (pools, unknown) = by_calibration(vec![
            (
                "b.csv".into(),
                rec("2026-11-02 08:00:00", "7E8 MADE-UP (CVN not read); 7E9 T"),
            ),
            (
                "a.csv".into(),
                rec("2026-11-01 08:00:00", "7E8 MADE-UP (CVN AAAA0000); 7E9 T"),
            ),
            (
                "c.csv".into(),
                rec("2026-11-03 08:00:00", "7E8 OTHER (CVN CCCC0000); 7E9 T"),
            ),
        ]);
        assert!(unknown.is_empty());
        assert_eq!(pools.len(), 2);
        assert_eq!(pools[0].0, "7E8 MADE-UP (CVN AAAA0000); 7E9 T");
        assert_eq!(
            pools[0].1.iter().map(|r| r.0.as_str()).collect::<Vec<_>>(),
            ["a.csv", "b.csv"]
        );
    }

    /// Pooled for a comparison: the calibration that ran first is the one the others are measured against, by when each
    /// drive began, and a drive naming none is left out and named.
    #[test]
    fn pooled_oldest_calibration_first() {
        let rec = |began: &str, cvn: Option<&str>| {
            let cal = cvn
                .map(|c| format!("# calibration: 7E8 MADE-UP (CVN {c})\n"))
                .unwrap_or_default();
            format!("# adapter: x\n# began: {began}\n{cal}time_s,\"a\"\n0,1\n")
        };
        let (pools, unknown) = by_calibration(vec![
            (
                "new-2.csv".into(),
                rec("2026-11-22 08:00:00", Some("BBBB0000")),
            ),
            (
                "old-1.csv".into(),
                rec("2026-11-02 08:00:00", Some("AAAA0000")),
            ),
            ("none.csv".into(), rec("2026-11-03 08:00:00", None)),
            (
                "new-1.csv".into(),
                rec("2026-11-21 08:00:00", Some("BBBB0000")),
            ),
        ]);
        assert_eq!(unknown, ["none.csv"]);
        let names = |p: &crate::drivelog::compare::Pool| {
            p.1.iter().map(|r| r.0.clone()).collect::<Vec<_>>()
        };
        assert_eq!(pools.len(), 2);
        assert_eq!(pools[0].0, "MADE-UP (CVN AAAA0000)");
        assert_eq!(names(&pools[0]), ["old-1.csv"]);
        assert_eq!(pools[1].0, "MADE-UP (CVN BBBB0000)");
        assert_eq!(names(&pools[1]), ["new-1.csv", "new-2.csv"]);
        assert_eq!(
            tagged(Some("87 E10 tank, blend 88 E8".into()), &pools[0].1[0].1).as_deref(),
            Some("87 E10 tank, blend 88 E8; calibration MADE-UP (CVN AAAA0000)")
        );
        assert_eq!(
            tagged(None, &pools[0].1[0].1).as_deref(),
            Some("calibration MADE-UP (CVN AAAA0000)")
        );
        assert_eq!(tagged(None, "time_s\n"), None);
    }

    #[test]
    fn a_files_calibration_from_its_first_lines_only() {
        let d = dir("of-file");
        let p = d.join("drive.csv");
        std::fs::write(
            &p,
            "# adapter: x\n# calibration: 7E8 MADE-UP (CVN AAAA0000)\ntime_s,\"a\"\n0,1\n",
        )
        .unwrap();
        assert_eq!(of_file(&p).unwrap().short(), "MADE-UP (CVN AAAA0000)");
        std::fs::write(&p, "time_s,\"a\"\n0,1\n").unwrap();
        assert_eq!(of_file(&p), None);
        assert_eq!(of_file(&d.join("missing.csv")), None);
    }
}
