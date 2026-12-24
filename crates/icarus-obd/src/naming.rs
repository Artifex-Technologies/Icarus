//! Naming a module's unknown values by matching them against the standard values (ICA-7, ICA-128). While Icarus reads
//! OBD-II's standard values and a module's identifiers in turn, every field of the answers that no named value covers is
//! compared with every standard value. A field is a byte or a pair of bytes read six ways (`Field`): unsigned or signed,
//! and a pair high byte first or low byte first; every suggestion names the way it was read. A capture's placeholders (a
//! value whose note says "not named") count as unknown.
//!
//! Three passes, each a guess of its own kind:
//!
//! - **By how it moves.** A field that rises and falls with a standard value (Pearson's r of at least `MIN_R` over at
//!   least `MIN_READS` reads, both taking at least three different values) is suggested as that value, with the scale
//!   and offset that turn the raw number into its units; a fitted scale within 3 % of a common factor (`FACTORS`) is
//!   shown as that factor with the fit beside it. A standard value that hardly moved is left out of this pass and named
//!   as not moving enough: one whose 10th to 90th percentile range is under its unit's minimum (`MIN_SPREAD`: 600 rpm,
//!   15 km/h, 6 °C, 15 kPa), since a correlation over a few steps of a slow value is no evidence.
//! - **By scaling.** A field that J1979's own scaling of a standard value (`SCALINGS`: A-40, A*100/255, A/2-64,
//!   (A*256+B)/4 and the like) turns into that value, to within a median error of one step of the scaling or 2 % of the
//!   value's range, whichever is more, is suggested "by scaling", even where the value moved too little for the first
//!   pass: a module that keeps a value the standard's way gives it away by the number itself.
//! - **Per-cylinder sets.** `SET_SIZES` neighboring fields of one kind, each following one standard value with an offset
//!   of its own (r of at least `SET_R`), are one guessed set: one value a cylinder, perhaps (timing, or a knock
//!   correction by cylinder). A run of another length (five, seven) is not taken; a set is said as a guess, never as
//!   what it is.
//!
//! The bytes nothing matched are put in classes (`ByteClass`: constant, counter, a few bits, analog), which say what
//! kind of thing to look for next; `icarus data SET --sample` gives the same classes over a request's sample answers.
//!
//! The reads are not simultaneous: each answer is compared with the standard value as it stood at that moment, drawn
//! between the reads before and after it. Several runs pool their reads (`suggest` takes sessions), each compared only
//! within its own time line, so short runs on several days add up. Each live run's timed reads are kept in the
//! vehicle's Logs folder (`keep`) as a transcript `read_file` reads again, beside a capture's transcript CSV. A
//! suggestion is a guess to check on the vehicle (and in another tool), with how strong it is said (`Strength`), and is
//! never written into a definition by itself.
//!
//! Values that change with something done (a door, the brake pedal, the lights) are found by marks (ICA-89): the person
//! says what they are doing as they do it, and a bit (or a whole byte) that changed near every mark of one name
//! (`MARK_BEFORE` seconds before it to `MARK_AFTER` after) and at no time no mark explains is suggested as that.
//!
//! Every module request goes through module data's gates and pacer (`moddata::fetch_request`): reading services only, no
//! airbag module, no session, at least 50 ms between requests. Matching the reads sends nothing.

use crate::j1979;
use crate::link::Link;
use crate::moddata::{self, Gates, Outcome, Pacer, Scope};
use icarus_core::moddata::{ModuleDef, RequestDef};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// The standard values compared: the ones that move while a vehicle runs (load, coolant, fuel trims, manifold pressure,
/// engine speed, road speed, timing, intake air, air flow, throttle, fuel level, barometric pressure, voltage, ambient air,
/// oil temperature). Only those the vehicle gives are read.
pub const PIDS: &[u8] = &[
    0x04, 0x05, 0x06, 0x07, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F, 0x10, 0x11, 0x2F, 0x33, 0x42, 0x46, 0x5C,
];
/// The fewest reads compared for a suggestion.
pub const MIN_READS: usize = 20;
/// The least correlation (either way) for a suggestion.
pub const MIN_R: f64 = 0.98;
/// The least correlation of each field of a per-cylinder set (all the same way).
pub const SET_R: f64 = 0.9;
/// The lengths a run of neighboring fields is taken at as a per-cylinder set. Odd lengths are left out, so a three- or
/// five-cylinder engine gets no set: a run of three or five is as likely a few unrelated values that sit together. A run
/// of seven or more that is no such length gives its best stretch of the longest length under it (a stray neighbor at
/// one end); a run of five gives none.
pub const SET_SIZES: &[usize] = &[4, 6, 8, 10, 12];
/// Each field of a set has its fitted scale within this share of the set's median scale.
pub const SET_SCALE_WITHIN: f64 = 0.10;
/// The least correlation (within each run) of a match by scaling.
pub const SCALING_R: f64 = 0.9;
/// No value is drawn between two reads further apart than this, in seconds.
pub const MAX_GAP: f64 = 3.0;
/// How old (s) the standard values may get within a pass before they are read again: a set of a hundred requests takes ten
/// seconds and more to go through, and read once a pass its standard values would lie further apart than `MAX_GAP`, so
/// nothing could be compared.
const STANDARD_EVERY: f64 = 1.0;
/// The bytes of an answer compared, from its start (a field past them is not tried).
pub const MAX_COMPARED: usize = 128;
/// The furthest first byte a named span may give (ISO-TP's longest message), as a file of timed reads says it.
const MAX_SPAN_START: usize = 4095;
/// How far a standard value must move, in its own units, between its 10th and 90th percentile, to be matched by how it
/// moves. A unit not listed needs only three different values.
pub const MIN_SPREAD: &[(&str, f64)] =
    &[("rpm", 600.0), ("km/h", 15.0), ("°C", 6.0), ("kPa", 15.0)];
/// A fitted scale within this share of a common factor is shown as that factor.
pub const FACTOR_WITHIN: f64 = 0.03;
/// The common factors a fitted scale is put beside (value, as written).
pub const FACTORS: &[(f64, &str)] = &[
    (0.001, "0.001"),
    (0.005, "0.005"),
    (0.01, "0.01"),
    (0.0625, "0.0625"),
    (0.1, "0.1"),
    (0.125, "0.125"),
    (0.25, "0.25"),
    (100.0 / 255.0, "100/255"),
    (0.5, "0.5"),
    (100.0 / 128.0, "100/128"),
    (1.0, "1"),
    (2.0, "2"),
    (3.0, "3"),
    (4.0, "4"),
    (10.0, "10"),
    (100.0, "100"),
];

/// How a field's bytes are read as a number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    U8,
    S8,
    U16HighFirst,
    U16LowFirst,
    S16HighFirst,
    S16LowFirst,
}

impl Field {
    /// Every way, the plainest first: where two read the same, the plainer is kept.
    pub const ALL: [Field; 6] = [
        Field::U8,
        Field::S8,
        Field::U16HighFirst,
        Field::U16LowFirst,
        Field::S16HighFirst,
        Field::S16LowFirst,
    ];

    pub fn width(self) -> usize {
        match self {
            Field::U8 | Field::S8 => 1,
            _ => 2,
        }
    }

    pub fn signed(self) -> bool {
        matches!(self, Field::S8 | Field::S16HighFirst | Field::S16LowFirst)
    }

    /// The number at `at` in `d`; None past its end.
    pub fn raw(self, d: &[u8], at: usize) -> Option<f64> {
        let b = d.get(at..at + self.width())?;
        Some(match self {
            Field::U8 => b[0] as f64,
            Field::S8 => b[0] as i8 as f64,
            Field::U16HighFirst => u16::from_be_bytes([b[0], b[1]]) as f64,
            Field::U16LowFirst => u16::from_le_bytes([b[0], b[1]]) as f64,
            Field::S16HighFirst => i16::from_be_bytes([b[0], b[1]]) as f64,
            Field::S16LowFirst => i16::from_le_bytes([b[0], b[1]]) as f64,
        })
    }

    /// "u8", "s16, low byte first".
    pub fn word(self) -> &'static str {
        match self {
            Field::U8 => "u8",
            Field::S8 => "s8",
            Field::U16HighFirst => "u16, high byte first",
            Field::U16LowFirst => "u16, low byte first",
            Field::S16HighFirst => "s16, high byte first",
            Field::S16LowFirst => "s16, low byte first",
        }
    }

    /// "byte 3 (s8)", "bytes 1-2 (u16, low byte first)".
    pub fn at(self, byte: usize) -> String {
        if self.width() == 1 {
            format!("byte {byte} ({})", self.word())
        } else {
            format!("bytes {}-{} ({})", byte, byte + 1, self.word())
        }
    }

    fn rank(self) -> usize {
        Field::ALL.iter().position(|f| *f == self).unwrap_or(0)
    }
}

/// One of J1979's scalings: standard value = raw x `mul` + `add`, over a byte or a pair (A, B: J1979's names for the
/// data bytes), tried only against the PIDs it belongs to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scaling {
    pub formula: &'static str,
    pub pids: &'static [u8],
    pub width: usize,
    pub mul: f64,
    pub add: f64,
}

/// J1979's scalings of the standard values compared (`PIDS`), each tried by the second pass only against its own PIDs.
/// Written from memory of SAE J1979 as it is generally known (the formulas OBD-II tools and tables repeat), not from a
/// copy of the standard opened for this; a test holds each to `j1979::pid`'s decoder for its PIDs: temperatures A-40
/// (coolant, intake air, ambient, oil), percentages A*100/255 (load, throttle, fuel level) and (A-128)*100/128 (fuel
/// trims), timing A/2-64, engine speed (A*256+B)/4, air flow (A*256+B)/100, the control module's voltage
/// (A*256+B)/1000, pressures A (manifold, barometric) and road speed A.
pub const SCALINGS: &[Scaling] = &[
    Scaling {
        formula: "A-40",
        pids: &[0x05, 0x0F, 0x46, 0x5C],
        width: 1,
        mul: 1.0,
        add: -40.0,
    },
    Scaling {
        formula: "A*100/255",
        pids: &[0x04, 0x11, 0x2F],
        width: 1,
        mul: 100.0 / 255.0,
        add: 0.0,
    },
    Scaling {
        formula: "(A-128)*100/128",
        pids: &[0x06, 0x07],
        width: 1,
        mul: 100.0 / 128.0,
        add: -100.0,
    },
    Scaling {
        formula: "A/2-64",
        pids: &[0x0E],
        width: 1,
        mul: 0.5,
        add: -64.0,
    },
    Scaling {
        formula: "(A*256+B)/4",
        pids: &[0x0C],
        width: 2,
        mul: 0.25,
        add: 0.0,
    },
    Scaling {
        formula: "(A*256+B)/100",
        pids: &[0x10],
        width: 2,
        mul: 0.01,
        add: 0.0,
    },
    Scaling {
        formula: "(A*256+B)/1000",
        pids: &[0x42],
        width: 2,
        mul: 0.001,
        add: 0.0,
    },
    Scaling {
        formula: "A",
        pids: &[0x0B, 0x0D, 0x33],
        width: 1,
        mul: 1.0,
        add: 0.0,
    },
];

/// One standard value's reads: seconds from the start, and the value.
#[derive(Clone, Debug, Default)]
pub struct Standard {
    pub pid: u8,
    pub name: String,
    pub unit: String,
    pub reads: Vec<(f64, f64)>,
}

/// One request's answers (seconds from the start, the data after the echo), and the bytes its named values cover.
#[derive(Clone, Debug, Default)]
pub struct Unknown {
    /// The module's label ("700", "750.2A").
    pub module: String,
    /// The request ("22 1F06").
    pub request: String,
    /// (first byte, byte count) of each named value.
    pub named: Vec<(usize, usize)>,
    pub reads: Vec<(f64, Vec<u8>)>,
}

/// One run's reads on one time line: the standard values, the module answers and the marks given (seconds from the
/// start, the name said).
#[derive(Clone, Debug, Default)]
pub struct Session {
    pub standard: Vec<Standard>,
    pub unknown: Vec<Unknown>,
    pub marks: Vec<(f64, String)>,
}

/// How strong a suggestion is, from what it rests on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Strength {
    /// Follows to r 0.995 or more, both ways, over at least twice the fewest reads.
    Strong,
    Fair,
    /// Only one way while compared, or fewer than twice the fewest reads.
    Weak,
}

impl Strength {
    pub fn word(self) -> &'static str {
        match self {
            Strength::Strong => "strong",
            Strength::Fair => "fair",
            Strength::Weak => "weak",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Suggestion {
    pub module: String,
    pub request: String,
    /// The field: its first byte in the data after the echo, and how it is read.
    pub byte: usize,
    pub field: Field,
    pub pid: u8,
    pub name: String,
    pub unit: String,
    /// Pearson's r over the reads compared (beside a scaling too).
    pub r: f64,
    /// standard value = raw x mul + add
    pub mul: f64,
    pub add: f64,
    pub reads: usize,
    /// Both only rose (or only fell) while compared: a counter or a slow drift fits that as well.
    pub one_way: bool,
    /// Found by one of J1979's scalings (`SCALINGS`): its formula, and the median error in the value's units.
    pub scaling: Option<(&'static str, f64)>,
}

impl Suggestion {
    pub fn strength(&self) -> Strength {
        if self.one_way || self.reads < 2 * MIN_READS {
            Strength::Weak
        } else if self.scaling.is_none() && self.r.abs() >= 0.995 {
            Strength::Strong
        } else {
            Strength::Fair
        }
    }

    /// The suggestion in words; a scaling's error in US units first when `us`.
    pub fn text(&self, us: bool) -> String {
        let name = mid_sentence(&self.name);
        let how = match self.scaling {
            None => format!(
                "{} {name} (r {:.3} over {} reads, {})",
                if self.r < 0.0 { "falls as" } else { "follows" },
                self.r,
                self.reads,
                self.strength().word()
            ),
            Some((formula, err)) => format!(
                "{name} by a J1979 scaling (from memory: {formula}; median error {}, r {:.3} over {} reads, {})",
                range_text(&self.unit, err, us),
                self.r,
                self.reads,
                self.strength().word()
            ),
        };
        format!(
            "{} {}, {}: {how}: {name} = raw x {}{}{}",
            self.module,
            self.request,
            self.field.at(self.byte),
            scale_text(self.mul),
            offset_text(self.add, &self.unit),
            if self.one_way {
                "; both only went one way, so a counter or a slow drift fits too: compare again while it rises and falls"
            } else {
                ""
            }
        )
    }
}

/// "Engine speed" mid-sentence, an acronym ("MAF ...") as it is.
fn mid_sentence(name: &str) -> String {
    let mut c = name.chars();
    match (c.next(), c.next()) {
        (Some(a), Some(b)) if a.is_uppercase() && b.is_lowercase() => {
            a.to_lowercase().chain(name.chars().skip(1)).collect()
        }
        _ => name.to_string(),
    }
}

/// " + 2.5 rpm", " - 40 °C".
fn offset_text(add: f64, unit: &str) -> String {
    format!(
        " {} {} {unit}",
        if add < 0.0 { '-' } else { '+' },
        round(add.abs())
    )
    .trim_end()
    .to_string()
}

/// The common factor a fitted scale is within `FACTOR_WITHIN` of, with its sign: ("0.25", 0.25).
pub fn common_factor(mul: f64) -> Option<(String, f64)> {
    let (sign, m) = if mul < 0.0 { ("-", -mul) } else { ("", mul) };
    FACTORS
        .iter()
        .filter(|(f, _)| (m / f - 1.0).abs() <= FACTOR_WITHIN)
        .min_by(|a, b| (m / a.0 - 1.0).abs().total_cmp(&(m / b.0 - 1.0).abs()))
        .map(|(f, w)| (format!("{sign}{w}"), if mul < 0.0 { -f } else { *f }))
}

/// "0.25 (fitted 0.2497)" for a fitted scale near a common factor, "0.25" when it is that factor to four digits,
/// otherwise the fit alone.
pub fn scale_text(mul: f64) -> String {
    match common_factor(mul) {
        Some((w, f)) if round(f) == round(mul) => w,
        Some((w, _)) => format!("{w} (fitted {})", round(mul)),
        None => round(mul),
    }
}

/// Four significant digits, without trailing zeros.
fn round(x: f64) -> String {
    if x == 0.0 {
        return "0".into();
    }
    let digits = (3 - x.abs().log10().floor() as i32).max(0) as usize;
    let s = format!("{x:.digits$}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

/// Neighboring fields of one kind, each following one standard value with an offset of its own: one value a cylinder,
/// perhaps. Always a guess.
#[derive(Clone, Debug, PartialEq)]
pub struct CylinderSet {
    pub module: String,
    pub request: String,
    /// The first field's first byte; the fields follow one another.
    pub byte: usize,
    pub field: Field,
    pub count: usize,
    pub pid: u8,
    pub name: String,
    pub unit: String,
    /// The weakest and the strongest field's r.
    pub r: (f64, f64),
    /// The fields' scale (their mean), and each field's offset in order.
    pub mul: f64,
    pub adds: Vec<f64>,
    /// The fewest reads any field was compared over.
    pub reads: usize,
}

impl CylinderSet {
    pub fn strength(&self) -> Strength {
        if self.r.0.abs() >= MIN_R && self.reads >= 2 * MIN_READS {
            Strength::Fair
        } else {
            Strength::Weak
        }
    }

    pub fn text(&self) -> String {
        let name = mid_sentence(&self.name);
        let last = self.byte + self.count * self.field.width() - 1;
        let adds: Vec<String> = self.adds.iter().map(|a| round(*a)).collect();
        format!(
            "{} {}, bytes {}-{last}: a guessed set of {} ({} each), one value a cylinder perhaps: each {} {name} with an \
             offset of its own (r {:.3} to {:.3} over {} reads, {}): {name} = raw x {} + offset ({}) {}. A guess: check it \
             against a tool that names each cylinder's value",
            self.module,
            self.request,
            self.byte,
            self.count,
            self.field.word(),
            if self.r.0 < 0.0 { "falls as" } else { "follows" },
            self.r.0,
            self.r.1,
            self.reads,
            self.strength().word(),
            scale_text(self.mul),
            adds.join(", "),
            self.unit
        )
    }
}

/// A standard value left out of the first pass because it hardly moved.
#[derive(Clone, Debug, PartialEq)]
pub struct Still {
    pub pid: u8,
    pub name: String,
    pub unit: String,
    /// Its range between the 10th and 90th percentile, and the least it needed (`MIN_SPREAD`), in `unit`.
    pub spread: f64,
    pub least: f64,
}

impl Still {
    /// In US units first when `us` (a range of temperature in °F is 1.8 times the °C one, with no 32 added).
    pub fn text(&self, us: bool) -> String {
        format!(
            "{} did not move enough to be matched by how it moves: {} between its 10th and 90th percentile, {} needed",
            mid_sentence(&self.name),
            range_text(&self.unit, self.spread, us),
            range_text(&self.unit, self.least, us)
        )
    }
}

/// A range (a difference, not a reading) in `unit`, with the US one first when `us`.
fn range_text(unit: &str, v: f64, us: bool) -> String {
    let us_form = if unit == "°C" {
        Some((v * 1.8, "°F"))
    } else {
        crate::units::customary(unit, v)
    };
    match us_form.filter(|_| us) {
        Some((c, cu)) => format!("{c:.1} {cu} ({v:.1} {unit})"),
        None => format!("{v:.1} {unit}"),
    }
}

/// What a byte nothing matched looks like over its reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ByteClass {
    /// One value throughout.
    Constant(u8),
    /// Changed at every read, always the same way round, with the same step (given) or wrapping past 255 or 0: a
    /// message counter. Over a set's sample answers (each a different answer) a value that rose one step each time cannot
    /// be told from one.
    Counter(Option<i8>),
    /// Only these bits (a mask) ever changed: switches, a state.
    FewBits(u8),
    /// Anything else: a number that moves.
    Analog,
}

impl ByteClass {
    pub fn text(&self) -> String {
        match self {
            ByteClass::Constant(v) => format!("constant ({v:02X})"),
            ByteClass::Counter(Some(s)) => format!("counter ({s:+} each time)"),
            ByteClass::Counter(None) => "counter".into(),
            ByteClass::FewBits(m) => format!("a few bits (mask {m:02X})"),
            ByteClass::Analog => "analog".into(),
        }
    }
}

/// The class of a byte from its values, one run of reads after another (a step is counted only within a run); None
/// without a value.
pub fn classify(runs: &[Vec<u8>]) -> Option<ByteClass> {
    let all: Vec<u8> = runs.iter().flatten().copied().collect();
    let first = *all.first()?;
    if all.iter().all(|v| *v == first) {
        return Some(ByteClass::Constant(first));
    }
    let steps: Vec<(u8, u8)> = runs
        .iter()
        .flat_map(|r| r.windows(2).map(|w| (w[0], w[1])))
        .collect();
    if all.len() >= 4 && !steps.is_empty() {
        let diffs: Vec<u8> = steps.iter().map(|(a, b)| b.wrapping_sub(*a)).collect();
        let up = diffs.iter().all(|d| (1..=127).contains(d));
        let down = diffs.iter().all(|d| *d >= 129);
        let same = diffs.iter().all(|d| *d == diffs[0]);
        let wrapped = steps.iter().any(|(a, b)| if up { b < a } else { b > a });
        if (up || down) && (same || wrapped) {
            return Some(ByteClass::Counter(same.then_some(diffs[0] as i8)));
        }
    }
    let mask = all.iter().fold(0u8, |m, v| m | (v ^ first));
    let mut distinct = all.clone();
    distinct.sort_unstable();
    distinct.dedup();
    // a small number in the lowest bits (0-3, 0-7) moving through its values is a number, not switches
    let low_number = mask & mask.wrapping_add(1) == 0 && distinct.len() >= 3;
    Some(if mask.count_ones() <= 3 && !low_number {
        ByteClass::FewBits(mask)
    } else {
        ByteClass::Analog
    })
}

/// "0 constant (5A), 1 counter (+1 each time), 3 analog".
pub fn classes_text(classes: &[(usize, ByteClass)]) -> String {
    classes
        .iter()
        .map(|(b, c)| format!("{b} {}", c.text()))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The classes of the bytes of one request that nothing matched.
#[derive(Clone, Debug, PartialEq)]
pub struct Classes {
    pub module: String,
    pub request: String,
    pub bytes: Vec<(usize, ByteClass)>,
}

/// What `suggest` found.
#[derive(Clone, Debug, Default)]
pub struct Found {
    /// By how it moves and by scaling, the best first within each request.
    pub suggestions: Vec<Suggestion>,
    pub sets: Vec<CylinderSet>,
    /// The standard values that moved too little to be matched by how they move, and that no scaling found either.
    pub still: Vec<Still>,
    pub classes: Vec<Classes>,
}

impl Found {
    /// Whether a suggestion or a set takes byte `b` of this module's request.
    pub fn covers(&self, module: &str, request: &str, b: usize) -> bool {
        self.suggestions.iter().any(|s| {
            s.module == module
                && s.request == request
                && (s.byte..s.byte + s.field.width()).contains(&b)
        }) || self.sets.iter().any(|s| {
            s.module == module
                && s.request == request
                && (s.byte..s.byte + s.count * s.field.width()).contains(&b)
        })
    }
}

/// The value as it stood at `t`, drawn between the reads before and after it; None outside the reads, and None between
/// two reads more than `MAX_GAP` apart (nothing is known of what it did meanwhile).
fn at(reads: &[(f64, f64)], t: f64) -> Option<f64> {
    let i = reads.partition_point(|(rt, _)| *rt < t);
    if i < reads.len() && reads[i].0 == t {
        return Some(reads[i].1);
    }
    if i == 0 || i == reads.len() {
        return None;
    }
    let ((t0, v0), (t1, v1)) = (reads[i - 1], reads[i]);
    if t1 - t0 > MAX_GAP {
        return None;
    }
    Some(v0 + (v1 - v0) * (t - t0) / (t1 - t0))
}

/// At least three different values.
fn moves(values: impl Iterator<Item = f64>) -> bool {
    let mut seen: Vec<f64> = Vec::new();
    for v in values {
        if !seen.contains(&v) {
            seen.push(v);
            if seen.len() >= 3 {
                return true;
            }
        }
    }
    false
}

/// At least three different values within one run: a value that only stepped from one run to the next does not move.
fn moves_in_a_run(runs: &[Vec<f64>]) -> bool {
    runs.iter().any(|r| moves(r.iter().copied()))
}

fn one_way(v: impl Iterator<Item = f64> + Clone) -> bool {
    let pairs = || v.clone().zip(v.clone().skip(1));
    pairs().all(|(a, b)| b >= a) || pairs().all(|(a, b)| b <= a)
}

fn mean(v: &[f64]) -> f64 {
    v.iter().sum::<f64>() / v.len().max(1) as f64
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    let n = v.len();
    if n == 0 {
        f64::INFINITY
    } else if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

/// Each run's values with the run's own mean taken out: how far a value moved within its run, never from one run to the
/// next.
fn within_runs(runs: &[Vec<f64>]) -> Vec<f64> {
    runs.iter()
        .flat_map(|r| {
            let m = mean(r);
            r.iter().map(move |v| v - m)
        })
        .collect()
}

/// The range between the 10th and 90th percentile.
fn spread(values: &[f64]) -> f64 {
    let mut v: Vec<f64> = values.iter().copied().filter(|x| x.is_finite()).collect();
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(f64::total_cmp);
    let q = |p: f64| v[((v.len() - 1) as f64 * p).round() as usize];
    q(0.9) - q(0.1)
}

/// The median absolute deviation, each run from its own median: how far guessing the value constant (each run's
/// median) is off.
fn mad(runs: &[Vec<f64>]) -> f64 {
    median(
        runs.iter()
            .flat_map(|r| {
                let m = median(r.clone());
                r.iter().map(move |v| (v - m).abs())
            })
            .collect(),
    )
}

/// Pearson's r over (x, y) pairs; None when either does not vary.
fn pearson(p: &[(f64, f64)]) -> Option<f64> {
    let n = p.len() as f64;
    let (mx, my) = (
        p.iter().map(|q| q.0).sum::<f64>() / n,
        p.iter().map(|q| q.1).sum::<f64>() / n,
    );
    let (mut sxy, mut sxx, mut syy) = (0.0, 0.0, 0.0);
    for (x, y) in p {
        sxy += (x - mx) * (y - my);
        sxx += (x - mx) * (x - mx);
        syy += (y - my) * (y - my);
    }
    (sxx > 0.0 && syy > 0.0).then(|| sxy / (sxx * syy).sqrt())
}

/// How a field follows a value over several runs, each run's own means of both taken out first, so that what is
/// measured is how they move together within a run and never how the runs differ (a byte steady at 20, 25 and 30 on
/// three days and coolant steady at 60, 75 and 90 follow each other in nothing): Pearson's r, the least-squares scale
/// over those movements, the offset that goes with it over every pair, and how many pairs.
fn within(per: &[Vec<(f64, f64)>]) -> Option<(f64, f64, f64, usize)> {
    let centered: Vec<(f64, f64)> = per
        .iter()
        .filter(|p| !p.is_empty())
        .flat_map(|p| {
            let n = p.len() as f64;
            let mx = p.iter().map(|q| q.0).sum::<f64>() / n;
            let my = p.iter().map(|q| q.1).sum::<f64>() / n;
            p.iter().map(move |(x, y)| (x - mx, y - my))
        })
        .collect();
    let r = pearson(&centered)?;
    let sxy: f64 = centered.iter().map(|(x, y)| x * y).sum();
    let sxx: f64 = centered.iter().map(|(x, _)| x * x).sum();
    let mul = sxy / sxx;
    let all: Vec<f64> = per.iter().flatten().map(|(x, y)| y - mul * x).collect();
    Some((r, mul, mean(&all), centered.len()))
}

/// One standard value pooled over the sessions: its reads in each session (by index), how far it moved within its runs
/// (10th to 90th percentile, and the median absolute deviation), and whether that is enough for the first pass.
struct Pooled<'a> {
    pid: u8,
    name: &'a str,
    unit: &'a str,
    per: Vec<Option<&'a [(f64, f64)]>>,
    spread: f64,
    mad: f64,
    least: Option<f64>,
    moving: bool,
    /// Three values or more within a run: compared by scaling at all.
    stirs: bool,
}

/// Where a field is in a request's answer, and how it is read.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Spot {
    byte: usize,
    field: Field,
}

impl Spot {
    fn range(self) -> (usize, usize) {
        (self.byte, self.byte + self.field.width())
    }

    /// Its raw numbers in each session (seconds, raw), worked out when asked rather than kept, so the memory stays one
    /// field's however many fields an answer has.
    fn raws(self, per: &[Option<&Unknown>]) -> Vec<Vec<(f64, f64)>> {
        per.iter()
            .map(|u| {
                u.map(|u| {
                    u.reads
                        .iter()
                        .filter_map(|(t, d)| self.field.raw(d, self.byte).map(|x| (*t, x)))
                        .collect()
                })
                .unwrap_or_default()
            })
            .collect()
    }
}

/// The pairs (raw, standard value at that moment) in each session.
fn pairs(raws: &[Vec<(f64, f64)>], s: &Pooled) -> Vec<Vec<(f64, f64)>> {
    raws.iter()
        .zip(&s.per)
        .map(|(xs, ys)| match ys {
            Some(ys) => xs
                .iter()
                .filter_map(|(t, x)| at(ys, *t).map(|y| (*x, y)))
                .collect(),
            None => Vec::new(),
        })
        .collect()
}

/// Only one way in every session that has pairs (each compared within its own time line).
fn one_way_in_each(per: &[Vec<(f64, f64)>]) -> bool {
    per.iter()
        .filter(|p| !p.is_empty())
        .all(|p| one_way(p.iter().map(|q| q.0)) && one_way(p.iter().map(|q| q.1)))
}

/// Whether the field changed when the value did: between reads in a row (within a run) where the value moved by half
/// a step of `step` or more, the field moved the same way (`mul`'s sign) at least twice and in a third of them or more.
fn changes_with(per: &[Vec<(f64, f64)>], step: f64, mul: f64) -> bool {
    let (mut moved, mut with) = (0usize, 0usize);
    for p in per {
        for w in p.windows(2) {
            let (dx, dy) = (w[1].0 - w[0].0, w[1].1 - w[0].1);
            if dy.abs() >= step / 2.0 {
                moved += 1;
                if dx != 0.0 && (dx * mul > 0.0) == (dy > 0.0) {
                    with += 1;
                }
            }
        }
    }
    with >= 2 && 3 * with >= moved
}

/// A field's fit against one standard value (pooled over the sessions).
struct Fit {
    spot: Spot,
    standard: usize,
    r: f64,
    mul: f64,
    add: f64,
    reads: usize,
    one_way: bool,
}

fn overlaps(taken: &[(usize, usize)], (a, b): (usize, usize)) -> bool {
    taken.iter().any(|(x, y)| a < *y && *x < b)
}

/// Whether a named span (first byte, count) covers byte `b`, whatever numbers a file gave it.
fn covers(span: &(usize, usize), b: usize) -> bool {
    span.0 <= b && b < span.0.saturating_add(span.1)
}

/// Whether neighboring fits make one per-cylinder set: their scales within `SET_SCALE_WITHIN` of their median, and
/// their offsets no further apart than the value moves within a run.
fn agree(run: &[&Fit], spread: f64) -> bool {
    let m = median(run.iter().map(|x| x.mul).collect());
    let adds = run.iter().map(|x| x.add);
    let (lo, hi) = adds.fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), a| {
        (l.min(a), h.max(a))
    });
    m != 0.0
        && run
            .iter()
            .all(|x| (x.mul / m - 1.0).abs() <= SET_SCALE_WITHIN)
        && hi - lo <= spread
}

/// Every suggestion over one session or several (their reads pooled, each compared within its own time line): by how a
/// field moves, by J1979's scalings, per-cylinder sets, the standard values that moved too little, and the classes of
/// the bytes nothing matched. A field is suggested once (as the value it fits best), a field overlapping a better one is
/// left out (a byte next to a constant one fits as well alone: the narrower is kept), and of two ways of reading that fit
/// alike the plainer is kept.
pub fn suggest(sessions: &[Session]) -> Found {
    let mut found = Found::default();
    // the standard values, pooled by PID
    let mut standards: Vec<Pooled> = Vec::new();
    for s in sessions.iter().flat_map(|x| &x.standard) {
        if standards.iter().any(|p| p.pid == s.pid) {
            continue;
        }
        let per: Vec<Option<&[(f64, f64)]>> = sessions
            .iter()
            .map(|x| {
                x.standard
                    .iter()
                    .find(|y| y.pid == s.pid)
                    .map(|y| y.reads.as_slice())
            })
            .collect();
        let runs: Vec<Vec<f64>> = per
            .iter()
            .flatten()
            .map(|r| r.iter().map(|q| q.1).collect())
            .collect();
        let least = MIN_SPREAD
            .iter()
            .find(|(u, _)| *u == s.unit)
            .map(|(_, l)| *l);
        let spread = spread(&within_runs(&runs));
        let stirs = moves_in_a_run(&runs);
        standards.push(Pooled {
            pid: s.pid,
            name: &s.name,
            unit: &s.unit,
            moving: stirs && least.is_none_or(|l| spread >= l),
            mad: mad(&runs),
            per,
            spread,
            least,
            stirs,
        });
    }
    // the requests, pooled by module and request
    let mut keys: Vec<(&str, &str)> = Vec::new();
    for u in sessions.iter().flat_map(|x| &x.unknown) {
        if !keys.contains(&(u.module.as_str(), u.request.as_str())) {
            keys.push((&u.module, &u.request));
        }
    }
    for (module, request) in keys {
        let per: Vec<Option<&Unknown>> = sessions
            .iter()
            .map(|x| {
                x.unknown
                    .iter()
                    .find(|u| u.module == module && u.request == request)
            })
            .collect();
        let Some(len) = per
            .iter()
            .flatten()
            .flat_map(|u| u.reads.iter().map(|(_, d)| d.len()))
            .min()
            .map(|l| l.min(MAX_COMPARED))
        else {
            continue;
        };
        let named: Vec<(usize, usize)> =
            per.iter().flatten().flat_map(|u| u.named.clone()).collect();
        let free = |b: usize| b < len && !named.iter().any(|s| covers(s, b));
        // every field that moves within a run
        let mut spots: Vec<Spot> = Vec::new();
        for byte in 0..len {
            for field in Field::ALL {
                let spot = Spot { byte, field };
                if !(byte..byte + field.width()).all(free) {
                    continue;
                }
                let runs: Vec<Vec<f64>> = spot
                    .raws(&per)
                    .into_iter()
                    .map(|r| r.into_iter().map(|q| q.1).collect())
                    .collect();
                if moves_in_a_run(&runs) {
                    spots.push(spot);
                }
            }
        }
        // each against each standard value that moved enough
        let mut fits: Vec<Fit> = Vec::new();
        for &spot in &spots {
            let raws = spot.raws(&per);
            for (si, s) in standards.iter().enumerate().filter(|(_, s)| s.moving) {
                let per = pairs(&raws, s);
                let Some((r, mul, add, n)) = within(&per) else {
                    continue;
                };
                if n < MIN_READS || r.abs() < SET_R {
                    continue;
                }
                fits.push(Fit {
                    spot,
                    standard: si,
                    r,
                    mul,
                    add,
                    reads: n,
                    one_way: one_way_in_each(&per),
                });
            }
        }
        // each field's best close match, which no set may take for another value
        let best = |spot: Spot| {
            fits.iter()
                .filter(|x| x.spot == spot && x.r.abs() >= MIN_R)
                .max_by(|a, b| a.r.abs().total_cmp(&b.r.abs()))
        };
        let mut taken: Vec<(usize, usize)> = Vec::new();
        // per-cylinder sets: runs of neighboring fields of one kind (aligned to its width), each following one value
        // the same way, with scales and offsets that agree
        let mut runs: Vec<Vec<&Fit>> = Vec::new();
        for field in Field::ALL {
            let w = field.width();
            for (si, s) in standards.iter().enumerate() {
                for phase in 0..w {
                    let mut mine: Vec<&Fit> = fits
                        .iter()
                        .filter(|x| {
                            x.standard == si
                                && x.spot.field == field
                                && x.spot.byte % w == phase
                                && best(x.spot).is_none_or(|b| b.standard == si)
                        })
                        .collect();
                    mine.sort_by_key(|x| x.spot.byte);
                    let mut chains: Vec<Vec<&Fit>> = Vec::new();
                    for x in mine {
                        match chains.last_mut() {
                            Some(c)
                                if c.last().is_some_and(|l| {
                                    l.spot.byte + w == x.spot.byte && (l.r > 0.0) == (x.r > 0.0)
                                }) =>
                            {
                                c.push(x)
                            }
                            _ => chains.push(vec![x]),
                        }
                    }
                    for c in chains {
                        let size = if SET_SIZES.contains(&c.len()) {
                            c.len()
                        } else if c.len() >= 7 {
                            match SET_SIZES.iter().rev().find(|n| **n < c.len()) {
                                Some(n) => *n,
                                None => continue,
                            }
                        } else {
                            continue;
                        };
                        runs.extend(
                            c.windows(size)
                                .filter(|win| agree(win, s.spread))
                                .map(|win| win.to_vec()),
                        );
                    }
                }
            }
        }
        let mean_r = |r: &[&Fit]| r.iter().map(|x| x.r.abs()).sum::<f64>() / r.len() as f64;
        runs.sort_by(|a, b| {
            let (fa, fb) = (a[0].spot.field, b[0].spot.field);
            (fa.width(), fa.rank())
                .cmp(&(fb.width(), fb.rank()))
                .then(mean_r(b).total_cmp(&mean_r(a)))
        });
        for run in runs {
            let range = (run[0].spot.byte, run[run.len() - 1].spot.range().1);
            if overlaps(&taken, range) {
                continue;
            }
            taken.push(range);
            let s = &standards[run[0].standard];
            let rs: Vec<f64> = run.iter().map(|x| x.r).collect();
            found.sets.push(CylinderSet {
                module: module.to_string(),
                request: request.to_string(),
                byte: range.0,
                field: run[0].spot.field,
                count: run.len(),
                pid: s.pid,
                name: s.name.to_string(),
                unit: s.unit.to_string(),
                r: (
                    rs.iter()
                        .copied()
                        .min_by(|a, b| a.abs().total_cmp(&b.abs()))
                        .unwrap_or(0.0),
                    rs.iter()
                        .copied()
                        .max_by(|a, b| a.abs().total_cmp(&b.abs()))
                        .unwrap_or(0.0),
                ),
                mul: median(run.iter().map(|x| x.mul).collect()),
                adds: run.iter().map(|x| x.add).collect(),
                reads: run.iter().map(|x| x.reads).min().unwrap_or(0),
            });
        }
        // one field, one value: by how it moves
        let mut close: Vec<&Fit> = fits.iter().filter(|x| x.r.abs() >= MIN_R).collect();
        // a pair is taken over a byte inside it that follows the same value only when it leaves less than half of what
        // the byte leaves unexplained: a value's byte beside a noisy one fits about as well read as a pair
        let unexplained = |x: &Fit| 1.0 - x.r * x.r;
        let outdone: Vec<bool> = close
            .iter()
            .map(|w| {
                let (a, b) = w.spot.range();
                b - a > 1
                    && close.iter().any(|n| {
                        n.spot.field.width() == 1
                            && n.standard == w.standard
                            && (a..b).contains(&n.spot.byte)
                            && 2.0 * unexplained(w) > unexplained(n)
                    })
            })
            .collect();
        let mut keep = outdone.iter().map(|o| !o);
        close.retain(|_| keep.next().unwrap_or(true));
        // equal fits (to 1e-9) keep the narrower field, then the plainer way of reading it
        close.sort_by_key(|x| {
            (
                std::cmp::Reverse((x.r.abs() * 1e9).round() as i64),
                x.spot.field.width(),
                x.spot.field.rank(),
            )
        });
        for x in close {
            if overlaps(&taken, x.spot.range()) {
                continue;
            }
            taken.push(x.spot.range());
            let s = &standards[x.standard];
            found.suggestions.push(Suggestion {
                module: module.to_string(),
                request: request.to_string(),
                byte: x.spot.byte,
                field: x.spot.field,
                pid: s.pid,
                name: s.name.to_string(),
                unit: s.unit.to_string(),
                r: x.r,
                mul: x.mul,
                add: x.add,
                reads: x.reads,
                one_way: x.one_way,
                scaling: None,
            });
        }
        // by J1979's scalings, each against its own PIDs, even where the value moved too little for the first pass;
        // only where the scaled field beats guessing the value constant by far, follows it within each run, and
        // changes when it changes
        let mut scaled: Vec<(f64, Suggestion)> = Vec::new();
        for &spot in spots
            .iter()
            .filter(|s| !s.field.signed() && !overlaps(&taken, s.range()))
        {
            let raws = spot.raws(&per);
            for s in standards.iter().filter(|s| s.stirs) {
                for sc in SCALINGS
                    .iter()
                    .filter(|sc| sc.pids.contains(&s.pid) && sc.width == spot.field.width())
                {
                    let per = pairs(&raws, s);
                    let Some((r, _, _, n)) = within(&per) else {
                        continue;
                    };
                    let tol = (sc.mul.abs() / 2.0).max(0.02 * s.spread);
                    if n < MIN_READS || r < SCALING_R || s.mad <= tol {
                        continue;
                    }
                    let err = median(
                        per.iter()
                            .flatten()
                            .map(|(x, y)| (x * sc.mul + sc.add - y).abs())
                            .collect(),
                    );
                    if err > tol || err > 0.5 * s.mad || !changes_with(&per, sc.mul.abs(), sc.mul) {
                        continue;
                    }
                    scaled.push((
                        err / tol,
                        Suggestion {
                            module: module.to_string(),
                            request: request.to_string(),
                            byte: spot.byte,
                            field: spot.field,
                            pid: s.pid,
                            name: s.name.to_string(),
                            unit: s.unit.to_string(),
                            r,
                            mul: sc.mul,
                            add: sc.add,
                            reads: n,
                            one_way: one_way_in_each(&per),
                            scaling: Some((sc.formula, err)),
                        },
                    ));
                }
            }
        }
        scaled.sort_by(|a, b| {
            a.0.total_cmp(&b.0).then(
                (a.1.field.width(), a.1.field.rank()).cmp(&(b.1.field.width(), b.1.field.rank())),
            )
        });
        for (_, s) in scaled {
            let range = (s.byte, s.byte + s.field.width());
            if overlaps(&taken, range) {
                continue;
            }
            taken.push(range);
            found.suggestions.push(s);
        }
        // what the rest looks like
        let bytes: Vec<(usize, ByteClass)> = (0..len)
            .filter(|b| free(*b) && !overlaps(&taken, (*b, b + 1)))
            .filter_map(|b| {
                let runs: Vec<Vec<u8>> = per
                    .iter()
                    .flatten()
                    .map(|u| {
                        u.reads
                            .iter()
                            .filter_map(|(_, d)| d.get(b).copied())
                            .collect()
                    })
                    .collect();
                classify(&runs).map(|c| (b, c))
            })
            .collect();
        if !bytes.is_empty() {
            found.classes.push(Classes {
                module: module.to_string(),
                request: request.to_string(),
                bytes,
            });
        }
    }
    // every value that moved too little is said so, whatever a scaling found
    found.still = standards
        .iter()
        .filter(|s| !s.moving)
        .filter_map(|s| {
            s.least.filter(|l| s.spread < *l).map(|least| Still {
                pid: s.pid,
                name: s.name.to_string(),
                unit: s.unit.to_string(),
                spread: s.spread,
                least,
            })
        })
        .collect();
    found
}

/// A mark's window: a change counts from this long before the mark (said a little late)...
pub const MARK_BEFORE: f64 = 2.0;
/// ...to this long after it (said first, then done).
pub const MARK_AFTER: f64 = 5.0;

/// (name, how many marks, the value before and after the change nearest its first mark), for each name every one of whose
/// marks had a change near it.
pub type MarkHits = Vec<(String, usize, u8, u8)>;

/// A bit (or a whole byte) of an unnamed byte that changed near every mark of one name or more, and at no time no mark
/// explains.
#[derive(Clone, Debug, PartialEq)]
pub struct MarkSuggestion {
    pub module: String,
    pub request: String,
    pub byte: usize,
    /// None: the whole byte (several of its bits changed, differently from mark to mark).
    pub bit: Option<u8>,
    /// Each name every one of whose marks had a change near it: (name, how many marks, the value before and after the
    /// change near its first mark).
    pub marks: MarkHits,
}

impl MarkSuggestion {
    pub fn text(&self) -> String {
        let field = match self.bit {
            Some(b) => format!("byte {} bit {b}", self.byte),
            None => format!("byte {}", self.byte),
        };
        let what: Vec<String> = self
            .marks
            .iter()
            .map(|(l, n, a, b)| match self.bit {
                Some(_) => format!("\"{l}\" ({n} of {n}, {a} to {b})"),
                None => format!("\"{l}\" ({n} of {n}, {a:02X} to {b:02X})"),
            })
            .collect();
        let once = self.marks.iter().all(|m| m.1 == 1);
        format!(
            "{} {}, {field}: changed with {} and at no other time{}",
            self.module,
            self.request,
            what.join(", "),
            if once {
                "; marked once: do it and mark it again to be sure"
            } else {
                ""
            }
        )
    }
}

/// Every bit or byte that changed with marks (`marks`: seconds from the start, the name said). A byte of which one bit fits
/// is suggested as that bit (a switch); one of which several bits fit, or none alone, as the whole byte when it fits. The
/// bytes `matched` already gives to a standard value or a set are left out: a slow value can cross a bit's edge near a
/// mark.
pub fn suggest_marks(
    unknown: &[Unknown],
    marks: &[(f64, String)],
    matched: &Found,
) -> Vec<MarkSuggestion> {
    let mut out = Vec::new();
    let mut labels: Vec<&str> = Vec::new();
    for (_, l) in marks {
        if !labels.contains(&l.as_str()) {
            labels.push(l);
        }
    }
    let near = |t: f64, m: f64| t >= m - MARK_BEFORE && t <= m + MARK_AFTER;
    for u in unknown {
        let len = u.reads.iter().map(|(_, d)| d.len()).min().unwrap_or(0);
        let free = |b: usize| {
            b < len
                && !u.named.iter().any(|s| covers(s, b))
                && !matched.covers(&u.module, &u.request, b)
        };
        let check = |val: &dyn Fn(&[u8]) -> u8| -> Option<MarkHits> {
            // (when, before, after) of each change between two reads in a row
            let changes: Vec<(f64, u8, u8)> = u
                .reads
                .windows(2)
                .filter_map(|w| {
                    let (a, b) = (val(&w[0].1), val(&w[1].1));
                    (a != b).then_some((w[1].0, a, b))
                })
                .collect();
            // a switch changes once a mark (twice, if it bounces); a value that keeps changing is not one, however many
            // marks there are around it
            if changes.is_empty()
                || changes.len() > 2 * marks.len()
                || !changes
                    .iter()
                    .all(|c| marks.iter().any(|(m, _)| near(c.0, *m)))
            {
                return None;
            }
            let mut got = Vec::new();
            for l in &labels {
                let ms: Vec<f64> = marks
                    .iter()
                    .filter(|(_, x)| x == l)
                    .map(|(t, _)| *t)
                    .collect();
                // the change nearest each mark (marks close together share their windows)
                let hits: Vec<&(f64, u8, u8)> = ms
                    .iter()
                    .filter_map(|m| {
                        changes
                            .iter()
                            .filter(|c| near(c.0, *m))
                            .min_by(|a, b| (a.0 - m).abs().total_cmp(&(b.0 - m).abs()))
                    })
                    .collect();
                if hits.len() == ms.len() {
                    got.push((l.to_string(), ms.len(), hits[0].1, hits[0].2));
                }
            }
            (!got.is_empty()).then_some(got)
        };
        for byte in (0..len).filter(|b| free(*b)) {
            let bits: Vec<(u8, MarkHits)> = (0..8u8)
                .filter_map(|k| check(&|d: &[u8]| (d[byte] >> k) & 1).map(|g| (k, g)))
                .collect();
            let at = |bit, marks| MarkSuggestion {
                module: u.module.clone(),
                request: u.request.clone(),
                byte,
                bit,
                marks,
            };
            // one bit: a switch; several, or none alone: a value of several bits (a gear, a position), whole when it fits
            let whole = if bits.len() == 1 {
                None
            } else {
                check(&|d: &[u8]| d[byte])
            };
            match whole {
                Some(g) => out.push(at(None, g)),
                None => out.extend(bits.into_iter().map(|(k, g)| at(Some(k), g))),
            }
        }
    }
    out
}

/// What `sample` read (one session, with the marks given while it read), and the requests it could not use (with why).
#[derive(Debug, Default)]
pub struct Sampled {
    pub session: Session,
    pub left_out: Vec<(String, String)>,
    pub passes: usize,
}

/// Reads the standard values (`pids`, those the vehicle gives) and every request of `modules`, in turn, until `done` says
/// to stop (it is given the seconds since `start`), the standard values at the start of each pass and again within it
/// once they are `STANDARD_EVERY` old, taking the marks `marks` gives at the start of each pass (when each
/// was said, and its name). A request whose first answer has no byte left unnamed is not asked again; one the gates or the
/// vehicle refuse is listed once in `left_out`.
#[allow(clippy::too_many_arguments)]
pub fn sample(
    link: &mut dyn Link,
    pacer: &mut Pacer,
    gates: &Gates,
    modules: &[ModuleDef],
    scope: &Scope,
    pids: &[u8],
    now: &dyn Fn() -> Instant,
    done: &mut dyn FnMut(f64) -> bool,
    marks: &mut dyn FnMut() -> Vec<(Instant, String)>,
) -> Sampled {
    let start = now();
    let secs = |t: Instant| t.duration_since(start).as_secs_f64();
    let mut out = Sampled::default();
    let s = &mut out.session;
    // the vehicle's own list of what it gives, when it says
    let given: Vec<u8> = match j1979::supported(link) {
        Ok(per) => {
            let all: Vec<u8> = per.into_iter().flat_map(|(_, _, p)| p).collect();
            pids.iter().copied().filter(|p| all.contains(p)).collect()
        }
        Err(_) => pids.to_vec(),
    };
    for &p in &given {
        if let Some(d) = j1979::pid(p) {
            s.standard.push(Standard {
                pid: p,
                name: d.name.into(),
                unit: d.unit.into(),
                reads: Vec::new(),
            });
        }
    }
    let mut asks: Vec<(&ModuleDef, &RequestDef, usize)> = Vec::new();
    for m in modules {
        for r in &m.requests {
            if identity_read(r.service, r.ident) {
                out.left_out.push((
                    format!("{} {}", m.module.label(), r.label()),
                    "an identity read (a serial number, the VIN and their like): not compared, not kept".into(),
                ));
                continue;
            }
            s.unknown.push(Unknown {
                module: m.module.label(),
                request: r.label(),
                named: named_bytes(r),
                reads: Vec::new(),
            });
            asks.push((m, r, s.unknown.len() - 1));
        }
    }
    let mut dropped = vec![false; asks.len()];
    loop {
        if done(secs(now())) {
            break;
        }
        out.passes += 1;
        for (at, name) in marks() {
            s.marks.push((secs(at.max(start)), name));
        }
        read_standard(link, &given, &mut s.standard, &|| secs(now()));
        let mut standard_at = secs(now());
        for (k, (m, r, u)) in asks.iter().enumerate() {
            if dropped[k] {
                continue;
            }
            if secs(now()) - standard_at >= STANDARD_EVERY {
                read_standard(link, &given, &mut s.standard, &|| secs(now()));
                standard_at = secs(now());
            }
            match moddata::fetch_request(link, pacer, gates, m, r, scope) {
                Ok(d) => {
                    let t = secs(now());
                    let unk = &mut s.unknown[*u];
                    let covered = |b: usize| unk.named.iter().any(|s| covers(s, b));
                    if unk.reads.is_empty() && (0..d.len()).all(covered) {
                        dropped[k] = true;
                        continue;
                    }
                    unk.reads.push((t, d));
                }
                Err(Outcome::NotDue) => {}
                // one that has answered is asked again after a passing failure (a lost answer, a busy module): the pacer
                // says when to stop (`Skipped`: a refusal that lasts, too many failures in a row, a module gone silent)
                Err(o) if !matches!(o, Outcome::Skipped(_)) && !s.unknown[*u].reads.is_empty() => {}
                Err(o) => {
                    dropped[k] = true;
                    out.left_out.push((
                        format!("{} {}", s.unknown[*u].module, s.unknown[*u].request),
                        o.describe(),
                    ));
                }
            }
            if done(secs(now())) {
                break;
            }
        }
    }
    s.unknown.retain(|u| !u.reads.is_empty());
    out
}

/// The standard values `given` read once, each kept with the time (`secs`) its answer was in.
fn read_standard(
    link: &mut dyn Link,
    given: &[u8],
    standard: &mut [Standard],
    secs: &dyn Fn() -> f64,
) {
    let Ok(read) = j1979::read_many(link, given) else {
        return;
    };
    let t = secs();
    for (p, readings) in read {
        // the engine module's (7E8) when several answer
        let r = readings
            .iter()
            .find(|r| r.from.eq_ignore_ascii_case("7E8"))
            .or(readings.first());
        if let (Some(r), Some(st)) = (r, standard.iter_mut().find(|st| st.pid == p)) {
            st.reads.push((t, r.value));
        }
    }
}

/// The bytes a request's named values cover: (first byte, count). A capture's placeholder (`capture::placeholder`) names
/// nothing.
pub fn named_bytes(r: &RequestDef) -> Vec<(usize, usize)> {
    r.values
        .iter()
        .filter(|v| !icarus_core::moddata::capture::placeholder(v))
        .map(|v| {
            let bits = v.bit as usize + v.bits as usize;
            (v.byte, bits.div_ceil(8).max(1))
        })
        .collect()
}

/// The first line of a file of one run's timed reads.
const READS_HEAD: &str = "# Icarus: the timed reads of one icarus obd suggest run";
/// The columns of a capture's transcript (`capture::transcript_csv`), which a file of timed reads shares.
const COLUMNS: &str = "time_s,clock_utc,module,service,request,answer";
/// The most of a file `read_file` reads.
pub const MAX_FROM_BYTES: u64 = 32 << 20;
/// The longest module answer taken from a file (ISO-TP's longest message); a longer one is passed over.
const MAX_ANSWER: usize = 4095;

/// Whether a request reads a module's identity rather than a live value: KWP2000's `1A` (its serial number is 1A 89)
/// and UDS's identification identifiers F180-F1FF (the VIN F190, the serial number F18C, part numbers). Such a read is
/// neither compared nor kept, nor taken from a file.
pub fn identity_read(service: u8, ident: u16) -> bool {
    service == 0x1A || (service == 0x22 && (0xF180..=0xF1FF).contains(&ident))
}

/// A request's bytes from its label ("22 1F06", "21 A7").
fn label_bytes(label: &str) -> Option<Vec<u8>> {
    let (s, id) = label.split_once(' ')?;
    let service = u8::from_str_radix(s, 16).ok()?;
    let id = u16::from_str_radix(id, 16).ok()?;
    Some(if service == 0x22 {
        vec![service, (id >> 8) as u8, id as u8]
    } else {
        vec![service, u8::try_from(id).ok()?]
    })
}

fn hex(b: &[u8]) -> String {
    b.iter()
        .map(|x| format!("{x:02X}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn parse_hex(s: &str) -> Option<Vec<u8>> {
    let v: Option<Vec<u8>> = s
        .split_whitespace()
        .map(|t| {
            (t.len() == 2)
                .then(|| u8::from_str_radix(t, 16).ok())
                .flatten()
        })
        .collect();
    v.filter(|v| !v.is_empty())
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// A CSV line's fields, quotes as `csv_field` writes them.
fn csv_fields(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => out.push(std::mem::take(&mut cur)),
            c => cur.push(c),
        }
    }
    out.push(cur);
    out
}

/// One run's timed reads as text `read_reads` reads back: the transcript's columns (`COLUMNS`), each standard value a
/// service 01 request and its answer as the vehicle gave it (the value encoded back to its bytes), each module answer as
/// it came (a VIN-like run in it masked, as a recorded session masks one), and `#` lines for what the columns do not
/// hold: the set, each request's named bytes, and the marks.
pub fn reads_text(s: &Session, set: &str) -> String {
    let mut o =
        format!("{READS_HEAD} (set {set}); icarus obd suggest --from FILE reads it again\n");
    for u in s.unknown.iter().filter(|u| !u.named.is_empty()) {
        let named: Vec<String> = u.named.iter().map(|(b, n)| format!("{b}+{n}")).collect();
        o += &format!(
            "# named: {} {}: {}\n",
            u.module,
            u.request,
            named.join(", ")
        );
    }
    for (t, name) in &s.marks {
        o += &format!("# mark: {t:.3} {name}\n");
    }
    o += COLUMNS;
    o.push('\n');
    let mut rows: Vec<(f64, String)> = Vec::new();
    let service = |b: u8| csv_field(icarus_core::diag::service_name(b));
    for st in &s.standard {
        let (Some(p), Some(n)) = (j1979::pid(st.pid), j1979::data_len(st.pid)) else {
            continue;
        };
        for (t, v) in &st.reads {
            if let Some(b) = p.encode(*v, &vec![0; n]) {
                let mut answer = vec![0x41, st.pid];
                answer.extend(b);
                rows.push((
                    *t,
                    format!(
                        "{t:.3},,7DF,{},{},{}",
                        service(0x01),
                        hex(&[0x01, st.pid]),
                        hex(&answer)
                    ),
                ));
            }
        }
    }
    for u in &s.unknown {
        let Some(req) = label_bytes(&u.request) else {
            continue;
        };
        let ident = req[1..].iter().fold(0u16, |a, b| (a << 8) | *b as u16);
        if identity_read(req[0], ident) {
            continue;
        }
        for (t, d) in &u.reads {
            let mut data = d.clone();
            icarus_core::moddata::capture::mask_vin_runs(&mut data);
            let mut answer = vec![req[0].wrapping_add(0x40)];
            answer.extend(&req[1..]);
            answer.extend(data);
            rows.push((
                *t,
                format!(
                    "{t:.3},,{},{},{},{}",
                    csv_field(&u.module),
                    service(req[0]),
                    hex(&req),
                    hex(&answer)
                ),
            ));
        }
    }
    rows.sort_by(|a, b| a.0.total_cmp(&b.0));
    for (_, r) in rows {
        o += &r;
        o.push('\n');
    }
    o
}

/// A session read back from a file, and how many of its lines were not read (not a row, or a row of nothing compared).
#[derive(Debug, Default)]
pub struct ReadBack {
    /// The module-data set the run was read with, as its first line says ("" for a capture's transcript).
    pub set: String,
    pub session: Session,
    pub skipped: usize,
}

/// Reads a file of timed reads (`reads_text`) or a capture's transcript CSV (`icarus import btlog|buslog --transcript`):
/// the standard values from service 01 answers (several PIDs to a request too; the engine module's answer, 7E8, where
/// several modules answered), the module answers to single `21` and `22` reads, and the named bytes and marks of a file
/// of timed reads. Anything else (another service, a refusal, a masked or malformed line) is counted and passed over.
pub fn read_reads(text: &str) -> Result<ReadBack, String> {
    let mut out = ReadBack::default();
    let s = &mut out.session;
    let mut header = false;
    // (module, request, the spans its `# named:` line gives)
    type Named = (String, String, Vec<(usize, usize)>);
    let mut named: Vec<Named> = Vec::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(c) = line.strip_prefix('#') {
            let c = c.trim();
            if let Some(set) = line
                .strip_prefix(READS_HEAD)
                .and_then(|r| r.strip_prefix(" (set ")?.split_once(')'))
                .map(|r| r.0)
                .filter(|n| icarus_core::moddata::check_set_name(n).is_ok())
            {
                out.set = set.to_string();
            } else if let Some(n) = c.strip_prefix("named:") {
                if let Some((who, list)) = n.trim().rsplit_once(": ") {
                    if let Some((m, r)) = who.split_once(' ') {
                        let spans: Vec<(usize, usize)> = list
                            .split(", ")
                            .filter_map(|x| {
                                let (b, n) = x.trim().split_once('+')?;
                                let b = b.parse::<usize>().ok()?;
                                (b <= MAX_SPAN_START).then_some(())?;
                                Some((b, n.parse::<usize>().ok()?.min(64)))
                            })
                            .collect();
                        named.push((m.to_string(), r.trim().to_string(), spans));
                    }
                }
            } else if let Some(m) = c.strip_prefix("mark:") {
                if let Some((t, name)) = m.trim().split_once(' ') {
                    if let Some(t) = t.parse::<f64>().ok().filter(|t| t.is_finite()) {
                        s.marks.push((t, name.chars().take(60).collect()));
                    }
                }
            }
            continue;
        }
        if line.trim().is_empty() {
            continue;
        }
        if !header {
            if line.trim() == COLUMNS {
                header = true;
                continue;
            }
            return Err(format!(
                "neither a file of timed reads nor a capture's transcript: its columns are not {COLUMNS}"
            ));
        }
        if !read_row(line, s) {
            out.skipped += 1;
        }
    }
    if !header {
        return Err(format!("no {COLUMNS} line: not a file of timed reads"));
    }
    for (m, r, spans) in named {
        if let Some(u) = s
            .unknown
            .iter_mut()
            .find(|u| u.module == m && u.request == r)
        {
            u.named.extend(spans);
        }
    }
    for st in &mut s.standard {
        st.reads.sort_by(|a, b| a.0.total_cmp(&b.0));
    }
    for u in &mut s.unknown {
        u.reads.sort_by(|a, b| a.0.total_cmp(&b.0));
    }
    if s.standard.is_empty() && s.unknown.is_empty() {
        return Err("no standard value and no module answer to compare in it".into());
    }
    Ok(out)
}

/// One row into `s`; false when it held nothing compared.
fn read_row(line: &str, s: &mut Session) -> bool {
    let f = csv_fields(line);
    if f.len() < 6 {
        return false;
    }
    let Some(t) = f[0].trim().parse::<f64>().ok().filter(|t| t.is_finite()) else {
        return false;
    };
    let Some(req) = parse_hex(&f[4]) else {
        return false;
    };
    // the answers, each with the label of the module that sent it where the row names one ("7E8: 41 0C ...")
    let answers: Vec<(Option<&str>, Vec<u8>)> = f[5]
        .split("; ")
        .filter_map(|part| {
            let part = part.trim();
            match part.split_once(": ") {
                Some((l, rest)) if !l.contains(' ') => parse_hex(rest).map(|b| (Some(l), b)),
                _ => parse_hex(part).map(|b| (None, b)),
            }
        })
        .collect();
    match req.as_slice() {
        [0x01, pids @ ..] if !pids.is_empty() => {
            let ok: Vec<&(Option<&str>, Vec<u8>)> = answers
                .iter()
                .filter(|a| a.1.first() == Some(&0x41))
                .collect();
            let Some((_, d)) = ok
                .iter()
                .find(|a| a.0.is_some_and(|l| l.eq_ignore_ascii_case("7E8")))
                .or(ok.first())
            else {
                return false;
            };
            let mut any = false;
            let mut i = 1;
            while i < d.len() {
                let p = d[i];
                let Some(n) = j1979::data_len(p) else {
                    break;
                };
                let Some(bytes) = d.get(i + 1..i + 1 + n) else {
                    break;
                };
                if let (true, Some(def)) = (PIDS.contains(&p), j1979::pid(p)) {
                    if let Some(v) = def.decode(bytes) {
                        match s.standard.iter_mut().find(|x| x.pid == p) {
                            Some(x) => x.reads.push((t, v)),
                            None => s.standard.push(Standard {
                                pid: p,
                                name: def.name.into(),
                                unit: def.unit.into(),
                                reads: vec![(t, v)],
                            }),
                        }
                        any = true;
                    }
                }
                i += 1 + n;
            }
            any
        }
        [0x22, hi, lo] if identity_read(0x22, u16::from_be_bytes([*hi, *lo])) => false,
        [0x21, _] | [0x22, _, _] => {
            let module = f[2].split('/').next().unwrap_or("").trim();
            if module.is_empty() || module.contains(' ') {
                // every module at once, or the adapter's default: not one module's answer
                return false;
            }
            let Some((_, d)) = answers.iter().find(|a| {
                a.1.first() == Some(&(req[0] + 0x40)) && a.1.get(1..req.len()) == Some(&req[1..])
            }) else {
                return false;
            };
            let request = if req[0] == 0x22 {
                format!("22 {:02X}{:02X}", req[1], req[2])
            } else {
                format!("21 {:02X}", req[1])
            };
            let data = d[req.len()..].to_vec();
            if data.len() > MAX_ANSWER {
                return false;
            }
            match s
                .unknown
                .iter_mut()
                .find(|u| u.module == module && u.request == request)
            {
                Some(u) => u.reads.push((t, data)),
                None => s.unknown.push(Unknown {
                    module: module.to_string(),
                    request,
                    named: Vec::new(),
                    reads: vec![(t, data)],
                }),
            }
            true
        }
        _ => false,
    }
}

/// Reads the one file named (`read_reads`): a regular file of at most `MAX_FROM_BYTES`, as text. Nothing else is looked
/// for or opened.
pub fn read_file(path: &Path) -> Result<ReadBack, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("not a regular file".into());
    }
    let too_big = || format!("larger than {} MiB: not read", MAX_FROM_BYTES >> 20);
    if meta.len() > MAX_FROM_BYTES {
        return Err(too_big());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_FROM_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_FROM_BYTES {
        return Err(too_big());
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| "not text".to_string())?;
    read_reads(text)
}

/// Where a run's timed reads went.
#[derive(Debug, PartialEq)]
pub enum Kept {
    File(PathBuf),
    /// Not kept, and why.
    Not(&'static str),
}

/// Keeps a run's timed reads (`reads_text`) in the vehicle's Logs folder, under the per-vehicle file rules: only for a
/// VIN that names a vehicle (`garage::no_vehicle`: not the simulated vehicle, a replayed capture's masked VIN or a blank
/// one), and nothing in a guest session.
pub fn keep(vin: Option<&str>, text: &str) -> Result<Kept, String> {
    if crate::guest::on() {
        return Ok(Kept::Not("a guest session keeps nothing of the vehicle"));
    }
    let Some(vin) = vin.filter(|v| !crate::garage::no_vehicle(v)) else {
        return Ok(Kept::Not(
            "no vehicle's VIN (the simulated vehicle, a replayed capture, or a VIN that was blank or not read)",
        ));
    };
    let dir = crate::garage::logs_dir(Some(vin))?;
    keep_in(&dir, text).map(Kept::File)
}

/// Writes `text` into `dir` as a new `suggest-DATE-TIME.txt` (`-2`, `-3`... beside one of the same minute): whole or
/// not at all (written to a hidden file first, then linked to its name, which replaces nothing). Not `.csv`: the Logs
/// page takes every CSV in a Logs folder for a drive.
pub fn keep_in(dir: &Path, text: &str) -> Result<PathBuf, String> {
    crate::guest::writes("an obd suggest run's timed reads")?;
    std::fs::create_dir_all(dir).map_err(|x| format!("{}: {x}", dir.display()))?;
    let stamp: String = crate::report::now()
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '-' || *c == ' ')
        .collect::<String>()
        .replace(' ', "-");
    let tmp = dir.join(format!(".suggest-{stamp}-{}.tmp", std::process::id()));
    std::fs::write(&tmp, text).map_err(|x| format!("{}: {x}", tmp.display()))?;
    let mut n = 1;
    let result = loop {
        let p = if n == 1 {
            dir.join(format!("suggest-{stamp}.txt"))
        } else {
            dir.join(format!("suggest-{stamp}-{n}.txt"))
        };
        match std::fs::hard_link(&tmp, &p) {
            Ok(()) => break Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 1000 => n += 1,
            Err(e) => break Err(format!("{}: {e}", p.display())),
        }
    };
    let _ = std::fs::remove_file(&tmp);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A standard value read every half second for 30 s (made-up values).
    fn standard(pid: u8, f: impl Fn(f64) -> f64) -> Standard {
        standard_over(pid, 60, f)
    }

    fn standard_over(pid: u8, n: usize, f: impl Fn(f64) -> f64) -> Standard {
        let d = j1979::pid(pid).unwrap();
        Standard {
            pid,
            name: d.name.into(),
            unit: d.unit.into(),
            reads: (0..n).map(|i| i as f64 * 0.5).map(|t| (t, f(t))).collect(),
        }
    }

    /// A request's answers a quarter second after each standard read, `n` of them, as `answer` gives them.
    fn unknown(n: usize, mut answer: impl FnMut(usize, f64) -> Vec<u8>) -> Unknown {
        Unknown {
            module: "7E0".into(),
            request: "21 A7".into(),
            named: vec![],
            reads: (0..n)
                .map(|i| {
                    let t = 0.25 + i as f64 * 0.5;
                    (t, answer(i, t))
                })
                .collect(),
        }
    }

    fn one(standard: Vec<Standard>, unknown: Vec<Unknown>) -> Vec<Session> {
        vec![Session {
            standard,
            unknown,
            marks: vec![],
        }]
    }

    /// The made-up drive: engine speed rises and falls; an answer carries it as a 16-bit number (x 2), a byte of road
    /// speed's double, a constant byte and a counter. Engine speed and only that is suggested for the pair, the counter
    /// for nothing, and the named byte is left alone.
    #[test]
    fn a_pair_that_follows_engine_speed_is_suggested_as_engine_speed() {
        let rpm = |t: f64| 800.0 + 600.0 * (t * 0.3).sin();
        let u = Unknown {
            module: "700".into(),
            request: "22 1F06".into(),
            named: vec![(4, 1)],
            ..unknown(58, |i, t| {
                let raw = (rpm(t) * 2.0) as u16;
                vec![0x5A, (raw >> 8) as u8, raw as u8, i as u8, 7]
            })
        };
        let got = suggest(&one(vec![standard(0x0C, rpm)], vec![u])).suggestions;
        assert_eq!(got.len(), 1, "{got:#?}");
        let s = &got[0];
        assert_eq!((s.byte, s.field, s.pid), (1, Field::U16HighFirst, 0x0C));
        assert!(
            s.r > 0.999 && (s.mul - 0.5).abs() < 0.01 && s.add.abs() < 5.0 && !s.one_way,
            "{s:?}"
        );
        assert!(
            s.text(false).starts_with(
                "700 22 1F06, bytes 1-2 (u16, high byte first): follows engine speed (r 1.000 over 58 reads, strong)"
            ),
            "{}",
            s.text(false)
        );
    }

    /// A byte next to a constant one fits as well alone, and is suggested alone; a value that only rose is marked.
    #[test]
    fn the_narrower_field_and_a_one_way_value() {
        let warm = |t: f64| 20.0 + t;
        let u = unknown(58, |_, t| vec![0, (warm(t) + 40.0) as u8]);
        let got = suggest(&one(vec![standard(0x05, warm)], vec![u])).suggestions;
        assert_eq!(got.len(), 1, "{got:#?}");
        assert_eq!((got[0].byte, got[0].field), (1, Field::U8));
        assert!(
            got[0].one_way && (got[0].add + 40.0).abs() < 0.6,
            "{:?}",
            got[0]
        );
        assert_eq!(got[0].strength(), Strength::Weak);
    }

    /// ICA-128: timing advance kept as a signed byte (x 2), negative at idle, and engine speed as a 16-bit number low
    /// byte first (x 4) are each suggested with the way it is read; the counter beside them gets nothing and is said to
    /// be a counter, the constant byte a constant.
    #[test]
    fn timing_as_s8_and_rpm_low_byte_first_are_named_with_their_type() {
        let timing = |t: f64| 12.0 - 18.0 * (t * 0.4).cos();
        let rpm = |t: f64| 1400.0 + 900.0 * (t * 0.23).sin();
        assert!(timing(0.0) < 0.0);
        let u = unknown(58, |i, t| {
            let adv = (timing(t) * 2.0).round() as i8;
            let raw = ((rpm(t) * 4.0).round() as u16).to_le_bytes();
            vec![i as u8, adv as u8, raw[0], raw[1], 7]
        });
        let found = suggest(&one(
            vec![standard(0x0E, timing), standard(0x0C, rpm)],
            vec![u],
        ));
        let mut got = found.suggestions.clone();
        got.sort_by_key(|s| s.byte);
        assert_eq!(
            got.iter()
                .map(|s| (s.byte, s.field, s.pid))
                .collect::<Vec<_>>(),
            [(1, Field::S8, 0x0E), (2, Field::U16LowFirst, 0x0C)],
            "{got:#?}"
        );
        let text: Vec<String> = got.iter().map(|s| s.text(false)).collect();
        assert!(
            text[0].starts_with("7E0 21 A7, byte 1 (s8): follows timing advance"),
            "{text:?}"
        );
        assert!(text[0].contains("= raw x 0.5 (fitted"), "{text:?}");
        assert!(
            text[1].starts_with("7E0 21 A7, bytes 2-3 (u16, low byte first): follows engine speed"),
            "{text:?}"
        );
        assert!(found.sets.is_empty() && found.still.is_empty());
        assert_eq!(
            found.classes,
            [Classes {
                module: "7E0".into(),
                request: "21 A7".into(),
                bytes: vec![
                    (0, ByteClass::Counter(Some(1))),
                    (4, ByteClass::Constant(7))
                ],
            }]
        );
    }

    /// ICA-128: coolant that moved only 2 °C (85 to 87; the module keeping it in half degrees) is not suggested though
    /// the byte rises with it, and is said not to have moved enough, in °F first where the units are US.
    #[test]
    fn coolant_moving_two_degrees_is_said_not_to_move_enough() {
        let coolant = |t: f64| (85.0 + ((t - 5.0) / 10.0).clamp(0.0, 2.0)).floor();
        let u = unknown(58, |_, t| vec![((coolant(t) + 40.0) * 2.0) as u8, 0]);
        let std = standard(0x05, coolant);
        let values: Vec<f64> = std.reads.iter().map(|r| r.1).collect();
        assert_eq!((values[0], values[values.len() - 1]), (85.0, 87.0));
        // the byte does rise and fall with it: only the minimum keeps it from being suggested
        let pairs: Vec<(f64, f64)> = u
            .reads
            .iter()
            .map(|(t, d)| (d[0] as f64, coolant(*t)))
            .collect();
        assert!(pearson(&pairs).unwrap() > MIN_R);
        let found = suggest(&one(vec![std], vec![u]));
        assert!(found.suggestions.is_empty(), "{:#?}", found.suggestions);
        assert_eq!(found.still.len(), 1);
        assert_eq!(
            found.still[0].text(true),
            "coolant temperature did not move enough to be matched by how it moves: 3.6 °F (2.0 °C) between its 10th \
             and 90th percentile, 10.8 °F (6.0 °C) needed"
        );
        assert!(found.still[0].text(false).contains(": 2.0 °C between"));
    }

    /// ICA-128: engine speed kept as a 16-bit number of 0.2497 rpm steps is shown at the common factor beside the fit.
    #[test]
    fn a_fitted_scale_near_a_common_factor_is_shown_beside_it() {
        let rpm = |t: f64| 1800.0 + 1000.0 * (t * 0.3).sin();
        // read with the standard value each time, so the fit is the module's own scale
        let u = Unknown {
            reads: (0..60)
                .map(|i| i as f64 * 0.5)
                .map(|t| (t, ((rpm(t) / 0.2497).round() as u16).to_be_bytes().to_vec()))
                .collect(),
            ..unknown(0, |_, _| vec![])
        };
        let got = suggest(&one(vec![standard(0x0C, rpm)], vec![u])).suggestions;
        assert_eq!(got.len(), 1, "{got:#?}");
        assert!(
            got[0]
                .text(false)
                .contains("engine speed = raw x 0.25 (fitted 0.2497)"),
            "{}",
            got[0].text(false)
        );
        assert_eq!(scale_text(0.5), "0.5");
        assert_eq!(scale_text(-0.3921), "-100/255 (fitted -0.3921)");
        assert_eq!(scale_text(0.7), "0.7");
    }

    /// ICA-128: two short runs written as a vehicle's Logs keep them and read back: neither alone has the reads a
    /// suggestion needs, both together do; the named byte and the mark come back with them.
    #[test]
    fn two_saved_short_sessions_together_find_what_neither_finds_alone() {
        let short = |phase: f64, mark: bool| -> Session {
            let rpm = move |t: f64| 1600.0 + 1000.0 * (t * 0.9 + phase).sin();
            let mut u = unknown(12, |_, t| {
                let raw = ((rpm(t) * 2.0).round() as u16).to_be_bytes();
                vec![raw[0], raw[1], 0x33]
            });
            u.named = vec![(2, 1)];
            Session {
                standard: vec![standard_over(0x0C, 13, rpm)],
                unknown: vec![u],
                marks: if mark {
                    vec![(2.5, "brake pressed".into())]
                } else {
                    vec![]
                },
            }
        };
        let back = |s: &Session| {
            let text = reads_text(s, "truck");
            assert!(text.starts_with(READS_HEAD), "{text}");
            read_reads(&text).unwrap()
        };
        let (a, b) = (back(&short(0.0, true)), back(&short(2.0, false)));
        assert_eq!((a.skipped, b.skipped), (0, 0));
        let a = a.session;
        assert_eq!(a.marks, [(2.5, "brake pressed".to_string())]);
        assert_eq!(a.unknown[0].named, [(2, 1)]);
        assert_eq!(
            (a.standard[0].reads.len(), a.unknown[0].reads.len()),
            (13, 12)
        );
        let alone = |s: &Session| suggest(std::slice::from_ref(s)).suggestions;
        assert!(alone(&a).is_empty() && alone(&b.session).is_empty());
        let both = suggest(&[a, b.session]).suggestions;
        assert_eq!(both.len(), 1, "{both:#?}");
        assert_eq!(
            (both[0].byte, both[0].field, both[0].pid, both[0].reads),
            (0, Field::U16HighFirst, 0x0C, 24)
        );
        assert!(
            both[0].text(false).contains("= raw x 0.5"),
            "{}",
            both[0].text(false)
        );
    }

    /// ICA-128: coolant kept as J1979 keeps it (A-40) and rising only 3 °C (85 to 88) is too little for the first pass,
    /// and is found by scaling, as a weak suggestion (it only rose), its error in °F first; it is still listed as not
    /// moving enough, since a scaling never takes a value off that list.
    #[test]
    fn coolant_as_a_minus_40_rising_three_degrees_is_found_by_scaling() {
        let coolant = |t: f64| (85.0 + t / 9.5).floor();
        let u = unknown(58, |_, t| vec![0x10, (coolant(t) + 40.0) as u8]);
        let std = standard(0x05, coolant);
        assert_eq!((std.reads[0].1, std.reads[59].1), (85.0, 88.0));
        let found = suggest(&one(vec![std], vec![u]));
        assert_eq!(found.suggestions.len(), 1, "{:#?}", found.suggestions);
        let s = &found.suggestions[0];
        assert_eq!((s.byte, s.field, s.pid), (1, Field::U8, 0x05));
        assert_eq!(s.scaling.map(|x| x.0), Some("A-40"));
        assert_eq!(s.strength(), Strength::Weak);
        assert!(
            s.text(true).starts_with(
                "7E0 21 A7, byte 1 (u8): coolant temperature by a J1979 scaling (from memory: A-40; median error \
                 0.0 °F (0.0 °C), r 0.9"
            ) && s.text(true).contains("coolant temperature = raw x 1 - 40 °C"),
            "{}",
            s.text(true)
        );
        assert_eq!(
            found.still.iter().map(|s| s.pid).collect::<Vec<_>>(),
            [0x05]
        );
    }

    /// Made-up noise, the same every run: a number from 0 to 1 at each call.
    fn noise(seed: u64) -> impl FnMut() -> f64 {
        let mut x = seed;
        move || {
            x = x
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (x >> 33) as f64 / (1u64 << 31) as f64
        }
    }

    /// ICA-128 review: a made-up drive stopped 60 % of the time (road speed 0, trims near 0 %, coolant hovering at
    /// 88 °C) beside 16 bytes of noise that has nothing to do with it, half mostly 0 and half hovering at 80 (88 °C as
    /// A-40): nothing is suggested by either pass and no set is guessed; coolant stays listed as not moving enough.
    #[test]
    fn noise_near_a_value_that_hardly_moves_is_suggested_as_nothing() {
        let mut n = noise(7);
        let stopped = |t: f64| t % 25.0 < 15.0;
        let speed = |t: f64| {
            if stopped(t) {
                0.0
            } else {
                (50.0 + 20.0 * (t * 0.7).sin()).round()
            }
        };
        let reads = 240;
        let times: Vec<f64> = (0..reads).map(|i| i as f64 * 0.5).collect();
        // now and then a step either way, mostly none
        let mut wobble = || -> f64 {
            match n() {
                r if r < 0.08 => -1.0,
                r if r < 0.16 => 1.0,
                r if r < 0.18 => 2.0,
                _ => 0.0,
            }
        };
        let trim: Vec<(f64, f64)> = times
            .iter()
            .map(|t| (*t, wobble() * 100.0 / 128.0))
            .collect();
        let coolant: Vec<(f64, f64)> = times.iter().map(|t| (*t, 88.0 + wobble())).collect();
        let mut std = vec![
            standard_over(0x0D, reads, speed),
            standard_over(0x06, reads, |_| 0.0),
            standard_over(0x05, reads, |_| 0.0),
            standard_over(0x0C, reads, |t| {
                if stopped(t) {
                    700.0
                } else {
                    1500.0 + 800.0 * (t * 0.7).sin()
                }
            }),
        ];
        std[1].reads = trim;
        std[2].reads = coolant;
        let mut m = noise(11);
        let u = unknown(reads - 2, |_, _| {
            (0..16)
                .map(|k| {
                    let r = m();
                    let base = if k < 8 { 0u8 } else { 0x80 };
                    match r {
                        r if r < 0.9 => base,
                        r if r < 0.95 => base + 1 + (r * 100.0) as u8 % 3,
                        _ => base.saturating_sub(1),
                    }
                })
                .collect()
        });
        let found = suggest(&one(std, vec![u]));
        assert!(found.suggestions.is_empty(), "{:#?}", found.suggestions);
        assert!(found.sets.is_empty(), "{:#?}", found.sets);
        assert!(
            found.still.iter().any(|s| s.pid == 0x05),
            "{:?}",
            found.still
        );
    }

    /// ICA-128 review: three runs on three days with coolant steady at 60, 75 and 90 °C (a degree either way) and a byte
    /// steady at 20, 25 and 30 (one either way, on its own) follow each other in nothing within a run: no suggestion, and
    /// coolant did not move enough.
    #[test]
    fn a_step_between_days_is_no_match() {
        let day = |(c, b): (f64, u8), seed: u64| {
            let mut n = noise(seed);
            let mut std = standard(0x05, |_| 0.0);
            for r in &mut std.reads {
                r.1 = c + (n() * 3.0).floor() - 1.0;
            }
            let u = unknown(58, |_, _| vec![b + (n() * 3.0) as u8 - 1, 0x33]);
            Session {
                standard: vec![std],
                unknown: vec![u],
                marks: vec![],
            }
        };
        let days = [day((60.0, 20), 1), day((75.0, 25), 2), day((90.0, 30), 3)];
        let found = suggest(&days);
        assert!(found.suggestions.is_empty(), "{:#?}", found.suggestions);
        assert_eq!(
            found.still.iter().map(|s| s.pid).collect::<Vec<_>>(),
            [0x05]
        );
    }

    /// ICA-128: six neighboring bytes each following timing with an offset of its own (and some retard of their own, so
    /// none follows closely enough alone) are one guessed set of six; five such bytes give no set and nothing else; seven
    /// give the best six of them.
    #[test]
    fn six_bytes_following_timing_are_one_set_and_five_are_none() {
        let timing = |t: f64| 15.0 + 15.0 * (t * 0.3).sin();
        let bytes = |n: usize| {
            unknown(78, move |i, t| {
                let mut v: Vec<u8> = (0..n)
                    .map(|k| {
                        let retard = if (i * 7 + k * 3) % 4 == 0 { 16.0 } else { 0.0 };
                        (timing(t) * 2.0 + 60.0 - 3.0 * k as f64 - retard).round() as u8
                    })
                    .collect();
                v.push(0xA5);
                v
            })
        };
        let six = suggest(&one(vec![standard_over(0x0E, 80, timing)], vec![bytes(6)]));
        assert!(six.suggestions.is_empty(), "{:#?}", six.suggestions);
        assert_eq!(six.sets.len(), 1, "{:#?}", six.sets);
        let set = &six.sets[0];
        assert_eq!(
            (set.byte, set.field, set.count, set.pid),
            (0, Field::U8, 6, 0x0E)
        );
        assert!(set.r.0 >= SET_R && set.r.0 < MIN_R, "{set:?}");
        assert!(
            set.text().starts_with(
                "7E0 21 A7, bytes 0-5: a guessed set of 6 (u8 each), one value a cylinder perhaps"
            ),
            "{}",
            set.text()
        );
        assert_eq!(set.strength(), Strength::Weak);
        let five = suggest(&one(vec![standard_over(0x0E, 80, timing)], vec![bytes(5)]));
        assert!(
            five.sets.is_empty() && five.suggestions.is_empty(),
            "{five:#?}"
        );
        let seven = suggest(&one(vec![standard_over(0x0E, 80, timing)], vec![bytes(7)]));
        assert_eq!(
            seven
                .sets
                .iter()
                .map(|s| (s.field, s.count))
                .collect::<Vec<_>>(),
            [(Field::U8, 6)],
            "{seven:#?}"
        );
    }

    /// ICA-128 review: six 16-bit values high byte first, each engine speed with an offset of its own (one a cylinder),
    /// are one set of six fields two bytes wide; the single bytes inside them that follow engine speed too are not
    /// suggested apart from it.
    #[test]
    fn six_sixteen_bit_values_are_one_set() {
        let rpm = |t: f64| 1400.0 + 900.0 * (t * 0.23).sin();
        let u = unknown(58, |_, t| {
            (0..6)
                .flat_map(|k| (((rpm(t) - 50.0 * k as f64) * 4.0).round() as u16).to_be_bytes())
                .collect()
        });
        let found = suggest(&one(vec![standard(0x0C, rpm)], vec![u]));
        assert_eq!(
            found
                .sets
                .iter()
                .map(|s| (s.byte, s.field, s.count))
                .collect::<Vec<_>>(),
            [(0, Field::U16HighFirst, 6)],
            "{found:#?}"
        );
        assert!(found.suggestions.is_empty(), "{:#?}", found.suggestions);
        assert!(
            found.sets[0].text().starts_with(
                "7E0 21 A7, bytes 0-11: a guessed set of 6 (u16, high byte first each)"
            ),
            "{}",
            found.sets[0].text()
        );
    }

    /// ICA-128 review: four neighboring bytes that all rise with engine speed, but at their own scales (engine speed / 32,
    /// and three load-, pressure- and throttle-like values), are no set: the engine speed byte is suggested on its own.
    #[test]
    fn bytes_at_different_scales_are_no_set() {
        let rpm = |t: f64| 1400.0 + 900.0 * (t * 0.23).sin();
        let mut n = noise(5);
        let u = unknown(58, |_, t| {
            let r = rpm(t);
            let mut jitter = |w: f64| (n() - 0.5) * w;
            vec![
                (r / 32.0).round() as u8,
                (r / 40.0 + 30.0 + jitter(20.0)).round() as u8,
                (r / 25.0 + 10.0 + jitter(30.0)).round() as u8,
                (r / 20.0 + 5.0 + jitter(40.0)).round() as u8,
            ]
        });
        let found = suggest(&one(vec![standard(0x0C, rpm)], vec![u]));
        assert!(found.sets.is_empty(), "{:#?}", found.sets);
        assert_eq!(
            found
                .suggestions
                .iter()
                .map(|s| (s.byte, s.field, s.pid))
                .collect::<Vec<_>>(),
            [(0, Field::U8, 0x0C)],
            "{:#?}",
            found.suggestions
        );
        assert!((found.suggestions[0].mul - 32.0).abs() < 1.0);
    }

    /// Every scaling tried is the one `j1979::pid` decodes its PIDs with.
    #[test]
    fn each_scaling_is_its_pids_own() {
        for sc in SCALINGS {
            for &p in sc.pids {
                assert!(PIDS.contains(&p), "{p:02X}");
                let d = j1979::pid(p).unwrap();
                for raw in [0u16, 1, 64, 128, 200, 255, 4000, 65535] {
                    let bytes = if sc.width == 1 {
                        match u8::try_from(raw) {
                            Ok(b) => vec![b],
                            Err(_) => continue,
                        }
                    } else {
                        raw.to_be_bytes().to_vec()
                    };
                    let want = d.decode(&bytes).unwrap();
                    let got = raw as f64 * sc.mul + sc.add;
                    assert!((want - got).abs() < 1e-9, "{} {p:02X} {raw}", sc.formula);
                }
            }
        }
    }

    /// ICA-128 review: identity reads (the serial number, the VIN and their like) are neither kept in a file of timed
    /// reads nor taken from one.
    #[test]
    fn identity_reads_are_not_kept() {
        assert!(
            identity_read(0x22, 0xF18C) && identity_read(0x22, 0xF190) && identity_read(0x1A, 0x89)
        );
        assert!(!identity_read(0x22, 0x1F06) && !identity_read(0x21, 0x89));
        let session = Session {
            standard: vec![],
            unknown: vec![
                Unknown {
                    request: "22 F18C".into(),
                    ..unknown(3, |_, _| b"SN0001".to_vec())
                },
                unknown(3, |_, _| vec![1, 2]),
            ],
            marks: vec![],
        };
        let text = reads_text(&session, "truck");
        assert!(!text.contains("F1 8C") && text.contains("21 A7"), "{text}");
        let back = read_reads(&format!(
            "{COLUMNS}\n1,,7E0,x,22 F1 8C,62 F1 8C 53 4E\n2,,7E0,x,22 1F 06,62 1F 06 01\n"
        ))
        .unwrap();
        assert_eq!(back.skipped, 1);
        assert_eq!(back.session.unknown.len(), 1);
    }
    /// ICA-128: a constant byte, a counter that wraps, a byte of which two bits toggle and a moving byte are each put in
    /// their class; a small number in the lowest bits is a number.
    #[test]
    fn byte_classes() {
        let c = |v: &[u8]| classify(&[v.to_vec()]).unwrap();
        assert_eq!(c(&[0x5A, 0x5A, 0x5A, 0x5A]), ByteClass::Constant(0x5A));
        assert_eq!(c(&[0xFE, 0xFF, 0x00, 0x01]), ByteClass::Counter(Some(1)));
        assert_eq!(c(&[0xF0, 0xF8, 0x02, 0x0C]), ByteClass::Counter(None));
        assert_eq!(c(&[0x10, 0x11, 0x50, 0x51, 0x10]), ByteClass::FewBits(0x41));
        assert_eq!(c(&[0x20, 0x35, 0x5A, 0x41]), ByteClass::Analog);
        assert_eq!(c(&[0, 1, 3, 2, 1]), ByteClass::Analog);
        assert_eq!(classify(&[vec![], vec![]]), None);
        // a counter's steps are counted within a run, never across two
        assert_eq!(
            classify(&[vec![1, 2, 3], vec![200, 201, 202]]),
            Some(ByteClass::Counter(Some(1)))
        );
        assert_eq!(
            classes_text(&[
                (0, ByteClass::Constant(0x5A)),
                (1, ByteClass::Counter(Some(1))),
                (2, ByteClass::FewBits(0x41)),
                (3, ByteClass::Analog)
            ]),
            "0 constant (5A), 1 counter (+1 each time), 2 a few bits (mask 41), 3 analog"
        );
    }

    /// ICA-128: a capture's transcript CSV is read for what it can compare: the engine module's answer to a read of
    /// two standard values at once, a module's answer to a 22 read; a refusal, a read of every module and a line that is
    /// no row are passed over and counted.
    #[test]
    fn a_capture_transcript_is_read() {
        let text = "time_s,clock_utc,module,service,request,answer\n\
            0.100,,7DF (every module)/7E8+7E9,current data,01 0C 0D,7E9: 41 0C 00 00; 7E8: 41 0C 1A F8 0D 20\n\
            0.200,2026-11-19T14:03:05.123Z,7E0/7E8,read data by identifier,22 1F 06,62 1F 06 01 02 03\n\
            0.300,,7E0/7E8,read data by identifier,22 1F 07,\"7F 22 31 (refused: request out of range, here)\"\n\
            0.400,,7DF (every module),read data by identifier,22 1F 06,62 1F 06 09 09 09\n\
            not a row at all \"\n\
            0.500,,750.2A/758.2A,read data (KWP2000 local ID),21 A7,61 A7 10 20\n";
        let r = read_reads(text).unwrap();
        assert_eq!(r.skipped, 3);
        let s = r.session;
        let std: Vec<(u8, Vec<(f64, f64)>)> = s
            .standard
            .iter()
            .map(|x| (x.pid, x.reads.clone()))
            .collect();
        assert_eq!(
            std,
            [(0x0C, vec![(0.1, 1726.0)]), (0x0D, vec![(0.1, 32.0)])]
        );
        let unk: Vec<String> = s
            .unknown
            .iter()
            .map(|u| format!("{} {} {:?}", u.module, u.request, u.reads))
            .collect();
        assert_eq!(
            unk,
            [
                "7E0 22 1F06 [(0.2, [1, 2, 3])]",
                "750.2A 21 A7 [(0.5, [16, 32])]"
            ]
        );
        assert!(read_reads("time_s,something,else\n1,2,3").is_err());
        assert!(read_reads("time_s,clock_utc,module,service,request,answer\n").is_err());
    }

    /// ICA-128: no malformed file makes the reader panic; each gives a result or a reason.
    #[test]
    fn a_malformed_file_never_panics() {
        let head = "time_s,clock_utc,module,service,request,answer\n";
        let rows = [
            "",
            ",,,,,",
            "\u{0},\u{0},,,,",
            "1e400,,7E0,x,22 1F 06,62 1F 06 01",
            "NaN,,7E0,x,22 1F 06,62 1F 06 01",
            "1,,7E0,x,22 1F 06,62 1F",
            "1,,7E0,x,22 1F 06,62 1F 07 01",
            "1,,7E0,x,01,41",
            "1,,7E0,x,01 0C,41 0C 1A",
            "1,,7E0,x,01 0C,41",
            "1,,7E0,x,01 0C,41 FF 00 0C",
            "1,,7E0,x,21,61",
            "1,,7E0,x,ZZ,61 01",
            "1,,7E0,x,22 1F 06,\"62 1F 06 01",
            "1,,/,x,22 1F 06,62 1F 06 01",
            "1,,7E0,x,22 1F 06,7E8: ; : ;;",
            "-5,,7E0,x,22 1F 06,62 1F 06 FF FF FF FF FF FF FF FF FF FF FF FF FF FF FF FF FF FF FF FF",
        ];
        // what reads back is compared too, a span past every byte included
        let compare = |text: String| {
            if let Ok(r) = read_reads(&text) {
                let found = suggest(std::slice::from_ref(&r.session));
                let _ = suggest_marks(&r.session.unknown, &r.session.marks, &found);
            }
        };
        for r in rows {
            compare(format!("{head}{r}\n"));
            compare(r.to_string());
            compare(format!(
                "# named: 7E0 22 1F06: 99999999999+99999999999, x+\n# mark: inf x\n{head}{r}"
            ));
            compare(format!(
                "# named: 7E0 22 1F06: 18446744073709551615+5, 4095+64\n# mark: 1 x\n{head}{r}\n{r}\n{r}"
            ));
        }
        let named = read_reads(&format!(
            "# named: 7E0 22 1F06: 0+99999\n{head}1,,7E0,x,22 1F 06,62 1F 06 01 02\n"
        ))
        .unwrap();
        assert_eq!(named.session.unknown[0].named, [(0, 64)]);
    }

    /// ICA-128: `--from` reads only a regular text file of a bounded size, and says why it reads nothing else.
    #[test]
    fn a_file_named_is_read_only_when_it_is_a_small_text_file() {
        let dir = crate::TestDir::new("naming-from");
        assert_eq!(read_file(&dir).unwrap_err(), "not a regular file");
        assert!(read_file(&dir.join("missing")).is_err());
        std::fs::write(dir.join("binary"), [0xFF, 0xFE, 0x00]).unwrap();
        assert_eq!(read_file(&dir.join("binary")).unwrap_err(), "not text");
        let big = dir.join("big");
        std::fs::File::create(&big)
            .unwrap()
            .set_len(MAX_FROM_BYTES + 1)
            .unwrap();
        assert!(read_file(&big)
            .unwrap_err()
            .starts_with("larger than 32 MiB"));
        let ok = dir.join("ok.txt");
        std::fs::write(&ok, format!("{COLUMNS}\n1,,7E0,x,22 1F 06,62 1F 06 01\n")).unwrap();
        assert_eq!(read_file(&ok).unwrap().session.unknown.len(), 1);
    }

    /// ICA-128: a run's timed reads are kept in the vehicle's Logs folder only for a VIN that names a vehicle: not for the
    /// simulated vehicle, a replayed capture, no VIN, or in a guest session. Each kept run is a new file (one of the same
    /// minute is not replaced), not a CSV the Logs page would take for a drive, with no temporary file left.
    #[test]
    fn a_run_is_kept_only_for_a_real_vehicle() {
        const VIN: &str = "1NAMINGTEST000001";
        for vin in [
            None,
            Some(crate::sim::VIN),
            Some(crate::replay::MASKED_VIN),
            Some("00000000000000000"),
        ] {
            assert!(matches!(keep(vin, "x"), Ok(Kept::Not(_))), "{vin:?}");
        }
        crate::guest::switch(true);
        assert!(matches!(keep(Some(VIN), "x"), Ok(Kept::Not(_))));
        crate::guest::switch(false);
        let Ok(Kept::File(first)) = keep(Some(VIN), "one") else {
            panic!("not kept")
        };
        let dir = first.parent().unwrap().to_path_buf();
        assert!(dir.ends_with("Logs") && dir.starts_with(std::env::temp_dir()));
        let second = keep_in(&dir, "two").unwrap();
        assert_ne!(first, second);
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "one");
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "two");
        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains("suggest"))
            .collect();
        assert!(
            names.len() == 2
                && names
                    .iter()
                    .all(|n| n.starts_with("suggest-") && n.ends_with(".txt")),
            "{names:?}"
        );
        assert!(crate::drivelog::list(std::slice::from_ref(&dir)).is_empty());
        // the made-up vehicle's folder goes with the test
        let vehicle = dir.parent().unwrap();
        assert!(vehicle.join("Logs") == dir && vehicle.starts_with(std::env::temp_dir()));
        std::fs::remove_dir_all(vehicle).unwrap();
    }

    thread_local! {
        static CLOCK: std::cell::Cell<std::time::Duration> = const { std::cell::Cell::new(std::time::Duration::ZERO) };
    }
    fn fake_now() -> Instant {
        static B: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        *B.get_or_init(Instant::now) + CLOCK.with(|c| c.get())
    }
    fn fake_sleep(d: std::time::Duration) {
        CLOCK.with(|c| c.set(c.get() + d));
    }
    fn never() -> Option<String> {
        None
    }

    /// Module 700 of the simulated vehicle read in turn with the standard values for 40 (paced, simulated) seconds.
    fn sampled_700(car: crate::sim::SimCar) -> Sampled {
        let set = moddata::load_set("sim", None, &crate::vehicles::builtin()).unwrap();
        let mut elm = crate::elm::Elm::connect(Box::new(car)).unwrap();
        let mut pacer = Pacer::new(fake_now, fake_sleep, never);
        let scope = Scope {
            year: Some(2025),
            ..Default::default()
        };
        let mut looks = 0;
        sample(
            &mut elm,
            &mut pacer,
            &set.gates,
            std::slice::from_ref(set.module(0x700).unwrap()),
            &scope,
            PIDS,
            &fake_now,
            &mut |t| {
                looks += 1;
                t > 40.0 || looks > 100_000
            },
            &mut Vec::new,
        )
    }

    /// ICA-7's check: on the simulated vehicle revved up and down, module 700's unnamed 22 1F06 is suggested as engine
    /// speed (bytes 1-2, u16 high byte first, x 0.5), and nothing else is; the requests the vehicle refuses or the gates
    /// skip are listed. At idle (790 rpm, give or take 40) engine speed moves too little to be matched (ICA-128), and
    /// is said so.
    #[test]
    fn on_the_simulated_vehicle_22_1f06_is_suggested_as_engine_speed() {
        let got = sampled_700(crate::sim::SimCar::new().revving());
        let found = suggest(std::slice::from_ref(&got.session));
        assert!(found.sets.is_empty(), "{:#?}", found.sets);
        let s = &found.suggestions;
        assert_eq!(s.len(), 1, "{s:#?}");
        let s = &s[0];
        assert_eq!(
            (
                s.module.as_str(),
                s.request.as_str(),
                s.byte,
                s.field,
                s.pid
            ),
            ("700", "22 1F06", 1, Field::U16HighFirst, 0x0C),
            "{s:?}"
        );
        assert!(
            s.r > 0.99 && (s.mul - 0.5).abs() < 0.02 && s.reads >= MIN_READS,
            "{s:?}"
        );
        assert!(s.text(false).contains("= raw x 0.5"), "{}", s.text(false));
        let left: Vec<&str> = got.left_out.iter().map(|(w, _)| w.as_str()).collect();
        assert!(
            left.contains(&"700 22 1F03") && left.contains(&"700 22 1F05"),
            "{left:?}"
        );
        let idle = suggest(std::slice::from_ref(
            &sampled_700(crate::sim::SimCar::new()).session,
        ));
        assert!(idle.suggestions.is_empty(), "{:#?}", idle.suggestions);
        assert!(idle.still.iter().any(|s| s.pid == 0x0C), "{:?}", idle.still);
    }

    /// ICA-89: a bit that flips near every mark of "door open" and "door closed", and at no other time, is suggested with
    /// both; a byte that also changes once with no mark near is not; a byte that changes only with the marks but through
    /// several bits is suggested whole.
    #[test]
    fn a_bit_that_flips_with_the_marks() {
        let marks: Vec<(f64, String)> = [
            (10.0, "door open"),
            (20.0, "door closed"),
            (30.0, "door open"),
            (40.0, "door closed"),
        ]
        .map(|(t, l)| (t, l.to_string()))
        .to_vec();
        let reads = (0..100)
            .map(|i| {
                let t = i as f64 * 0.5;
                let open = (11.0..21.0).contains(&t) || (31.5..41.0).contains(&t);
                let gear = if t < 11.0 {
                    1
                } else if t < 21.0 {
                    2
                } else if t < 31.0 {
                    3
                } else {
                    4
                };
                (
                    t,
                    vec![0x80 | open as u8, gear, if t > 25.0 { 9 } else { 8 }],
                )
            })
            .collect();
        let u = Unknown {
            module: "750".into(),
            request: "21 04".into(),
            named: vec![],
            reads,
        };
        let none = Found::default();
        let got = suggest_marks(&[u], &marks, &none);
        assert_eq!(got.len(), 2, "{got:#?}");
        assert_eq!((got[0].byte, got[0].bit), (0, Some(0)));
        assert_eq!(
            got[0].marks,
            [
                ("door open".to_string(), 2, 0, 1),
                ("door closed".to_string(), 2, 1, 0)
            ]
        );
        assert_eq!(
            got[0].text(),
            "750 21 04, byte 0 bit 0: changed with \"door open\" (2 of 2, 0 to 1), \"door closed\" (2 of 2, 1 to 0) and at no other time"
        );
        // the gear byte changes at every mark through different bits: whole
        assert_eq!((got[1].byte, got[1].bit), (1, None));
        assert!(suggest_marks(&[], &marks, &none).is_empty() && got.iter().all(|g| g.byte != 2));
    }

    /// ICA-89's check on the simulated vehicle: the brake pedal pressed twice and marked each time, while module 700 is read
    /// with the standard values, is suggested as byte 1 bit 0 of its unnamed 22 1F07, and nothing else is.
    #[test]
    fn on_the_simulated_vehicle_the_brake_is_found_by_marks() {
        let set = moddata::load_set("sim", None, &crate::vehicles::builtin()).unwrap();
        let mut elm = crate::elm::Elm::connect(Box::new(crate::sim::SimCar::new())).unwrap();
        let mut pacer = Pacer::new(fake_now, fake_sleep, never);
        let scope = Scope {
            year: Some(2025),
            ..Default::default()
        };
        let engine = set.module(0x700).unwrap();
        // the pedal goes down with the 30th and 90th answer of 22 1F07 and up with the 60th and 120th; one pass reads it once
        let mut pass = 0;
        let mut marks = || {
            pass += 1;
            match pass {
                30 | 90 => vec![(fake_now(), "brake pressed".to_string())],
                60 | 120 => vec![(fake_now(), "brake released".to_string())],
                _ => vec![],
            }
        };
        let mut looks = 0;
        let got = sample(
            &mut elm,
            &mut pacer,
            &set.gates,
            std::slice::from_ref(engine),
            &scope,
            PIDS,
            &fake_now,
            &mut |t| {
                looks += 1;
                t > 40.0 || looks > 100_000
            },
            &mut marks,
        );
        assert!(got.passes > 130, "{}", got.passes);
        let s = &got.session;
        assert_eq!(s.marks.len(), 4);
        let found = suggest_marks(&s.unknown, &s.marks, &suggest(std::slice::from_ref(s)));
        assert_eq!(found.len(), 1, "{found:#?}");
        assert_eq!(
            (found[0].request.as_str(), found[0].byte, found[0].bit),
            ("22 1F07", 1, Some(0)),
            "{found:?}"
        );
        assert_eq!(
            found[0]
                .marks
                .iter()
                .map(|m| (m.0.as_str(), m.1, m.2, m.3))
                .collect::<Vec<_>>(),
            [("brake pressed", 2, 0, 1), ("brake released", 2, 1, 0)]
        );
    }

    /// A set whose requests take longer to go through than two reads may lie apart (the truck's 178 take ten seconds and
    /// more) has its standard values read again within a pass: every answer can be compared.
    #[test]
    fn a_long_pass_reads_the_standard_values_again() {
        let set = moddata::load_set("sim", None, &crate::vehicles::builtin()).unwrap();
        let mut elm = crate::elm::Elm::connect(Box::new(crate::sim::SimCar::new())).unwrap();
        let mut looks = 0;
        // each request of the module's three takes 1.5 s
        let mut pacer = Pacer::new(fake_now, fake_sleep, never)
            .with_gap(std::time::Duration::from_millis(1500));
        let scope = Scope {
            year: Some(2025),
            ..Default::default()
        };
        let got = sample(
            &mut elm,
            &mut pacer,
            &set.gates,
            std::slice::from_ref(set.module(0x700).unwrap()),
            &scope,
            PIDS,
            &fake_now,
            &mut |t| {
                looks += 1;
                t > 60.0 || looks > 100_000
            },
            &mut Vec::new,
        );
        let s = &got.session;
        assert!(got.passes > 5 && s.unknown.len() >= 3, "{}", got.passes);
        let rpm = s.standard.iter().find(|v| v.pid == 0x0C).unwrap();
        let times: Vec<f64> = rpm.reads.iter().map(|r| r.0).collect();
        let apart = times.windows(2).map(|w| w[1] - w[0]).fold(0.0, f64::max);
        assert!(apart <= MAX_GAP, "standard values {apart} s apart");
        for u in &s.unknown {
            for (t, _) in u.reads.iter().filter(|r| r.0 < times[times.len() - 1]) {
                assert!(
                    times
                        .iter()
                        .any(|x| x <= t && t - x <= STANDARD_EVERY + 1.5),
                    "{} at {t}",
                    u.request
                );
            }
        }
    }

    /// A lost answer now and then does not end the reading of a request that has answered; one that never answers is asked
    /// once and listed.
    #[test]
    fn a_lost_answer_does_not_end_a_requests_reads() {
        /// A link that loses the answers to the module requests `lost` says (counted from 1).
        struct Losing<'a>(&'a mut dyn Link, usize, fn(usize, &[u8]) -> bool);
        impl Link for Losing<'_> {
            fn request(
                &mut self,
                d: &[u8],
            ) -> Result<Vec<crate::elm::Answer>, crate::elm::ObdError> {
                self.0.request(d)
            }
            fn request_to(
                &mut self,
                tx: u32,
                rx: u32,
                d: &[u8],
            ) -> Result<Vec<crate::elm::Answer>, crate::elm::ObdError> {
                self.1 += 1;
                let answer = self.0.request_to(tx, rx, d);
                if (self.2)(self.1, d) {
                    return Err(crate::elm::ObdError::NoData);
                }
                answer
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
        let set = moddata::load_set("sim", None, &crate::vehicles::builtin()).unwrap();
        let mut elm = crate::elm::Elm::connect(Box::new(crate::sim::SimCar::new())).unwrap();
        // every tenth answer is lost, and all of 22 1F07's
        let mut looks = 0;
        let mut link = Losing(&mut elm, 0, |n, d| n % 10 == 0 || d == [0x22, 0x1F, 0x07]);
        let mut pacer = Pacer::new(fake_now, fake_sleep, never);
        let scope = Scope {
            year: Some(2025),
            ..Default::default()
        };
        let got = sample(
            &mut link,
            &mut pacer,
            &set.gates,
            std::slice::from_ref(set.module(0x700).unwrap()),
            &scope,
            PIDS,
            &fake_now,
            &mut |t| {
                looks += 1;
                t > 20.0 || looks > 100_000
            },
            &mut Vec::new,
        );
        let reads = |request: &str| {
            let u = got.session.unknown.iter().find(|u| u.request == request);
            u.map_or(0, |u| u.reads.len())
        };
        assert!(got.passes > 50, "{}", got.passes);
        // 22 1F06 is read every pass, 22 1F01 once a second
        assert!(
            reads("22 1F06") > got.passes * 3 / 4 && reads("22 1F01") > 14,
            "{} and {} reads in {} passes",
            reads("22 1F06"),
            reads("22 1F01"),
            got.passes
        );
        for request in ["700 22 1F01", "700 22 1F06"] {
            assert!(
                got.left_out.iter().all(|l| l.0 != request),
                "{:?}",
                got.left_out
            );
        }
        assert_eq!(reads("22 1F07"), 0);
        let listed = got.left_out.iter().filter(|l| l.0 == "700 22 1F07");
        assert_eq!(listed.count(), 1, "{:?}", got.left_out);
    }

    #[test]
    fn rounding() {
        assert_eq!(
            [
                round(0.5),
                round(0.250_000_1),
                round(-40.0),
                round(12345.6),
                round(0.0)
            ],
            ["0.5", "0.25", "-40", "12346", "0"]
        );
    }
}
