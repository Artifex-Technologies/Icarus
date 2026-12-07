//! A misfire summary (ICA-175): which cylinders misfire and how sure that is, from three things read together:
//!
//! - Mode 06's misfire counts per cylinder (MIDs A2-AD; TID 0B the average of the last ten drive cycles, TID 0C this or
//!   the last one), taken as `health` takes them (`health::mode06_misfires`). A count is judged by itself, not by its
//!   limit: the limit is where the engine computer sets a code, often thousands wide, and a cylinder counting under it is
//!   misfiring all the same;
//! - the misfire codes, P0300 (random or several cylinders) and P0301-P0312 (one cylinder each), stored and pending;
//! - the long-term fuel trim of each bank (01 PIDs 07 and 09): a bank adding much fuel points at a lean misfire.
//!
//! How sure: **sure** when a cylinder's own code and its counts agree; **likely** when both of its counts are above zero
//! with no code yet, unless they are tiny; **possible** when only one count is, when the counts are no more than `TINY`
//! (a count of 1 or 2 is worth watching, not calling), or when a code is set but nothing is counted now (an earlier or
//! an intermittent misfire). Every line says the counts themselves and how many that is in a word (`size`: barely any,
//! a few, many, a great many; the steps are Icarus's own, since what one count stands for differs from maker to maker),
//! so a count of 1 and a count of 500 do not read alike.
//!
//! With no misfire tests in Mode 06 (an older vehicle) the answer is "not enough to tell", and when Mode 06 could not be
//! read at all (a vehicle not on CAN) it says that instead of saying there are no tests; any misfire code is said as
//! what there is. Which cause is likeliest is ICA-46's to rank. Reads only.

use crate::elm::ObdError;
use crate::health;
use crate::j1979::{self, DtcKind};
use crate::link::Link;
use crate::mode06::TestResult;

/// How sure a cylinder's misfire is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Sure {
    /// One count above zero, or a code with nothing counted now.
    Possible,
    /// Both counts above zero, no code yet.
    Likely,
    /// Its code and its counts agree.
    Sure,
}

impl Sure {
    pub fn word(self) -> &'static str {
        match self {
            Sure::Sure => "sure",
            Sure::Likely => "likely",
            Sure::Possible => "possible",
        }
    }
}

/// One cylinder with something against it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cylinder {
    pub number: u8,
    /// Mode 06's average over the last ten drive cycles (TID 0B), when the vehicle gives it.
    pub average: Option<i64>,
    /// Mode 06's count this or the last drive cycle (TID 0C).
    pub recent: Option<i64>,
    /// Its own code as found: ("P0303", "stored").
    pub codes: Vec<(String, String)>,
    pub sure: Sure,
}

/// What the three sources say together.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    /// Cylinders Mode 06 gave misfire tests for.
    pub tested: usize,
    /// The cylinders with a count above zero or a code of their own, by number.
    pub cylinders: Vec<Cylinder>,
    /// Mode 06's counts for all cylinders together (MID A1): (average, this or the last drive cycle).
    pub all: (Option<i64>, Option<i64>),
    /// P0300 as found: "stored", "pending".
    pub random: Vec<String>,
    /// Long-term fuel trim by bank, in percent: (bank, trim).
    pub trims: Vec<(u8, f64)>,
    /// Why Mode 06 could not be read at all, when it could not.
    pub unread: Option<String>,
}

/// The cylinder a misfire code names: P0301-P0312; None for P0300 and every other code.
pub fn cylinder_of(code: &str) -> Option<u8> {
    let n: u8 = code.strip_prefix("P03")?.parse().ok()?;
    (code.len() == 5 && (1..=12).contains(&n)).then_some(n)
}

/// "+11.7 %".
fn trim_words(t: f64) -> String {
    format!("{t:+.1} %")
}

/// Counts up to this are too few to call a cylinder "likely" by themselves.
pub const TINY: i64 = 2;

/// How many a count is, in a word. The steps are Icarus's own: what one count stands for differs by maker.
pub fn size(count: i64) -> &'static str {
    if count <= TINY {
        "barely any"
    } else if count <= 20 {
        "a few"
    } else if count <= 200 {
        "many"
    } else {
        "a great many"
    }
}

/// The larger of a cylinder's two counts (0 with neither).
fn largest(average: Option<i64>, recent: Option<i64>) -> i64 {
    average.unwrap_or(0).max(recent.unwrap_or(0))
}

/// The counts with their size in a word: "7 this or the last drive cycle and an average of 3 over the last 10 (a few)".
fn sized(average: Option<i64>, recent: Option<i64>) -> String {
    format!(
        "{} ({})",
        counts_words(average, recent),
        size(largest(average, recent))
    )
}

/// "7 this or the last drive cycle and an average of 3 over the last 10", from what the vehicle gave.
fn counts_words(average: Option<i64>, recent: Option<i64>) -> String {
    match (recent, average) {
        (Some(r), Some(a)) => {
            format!("{r} this or the last drive cycle and an average of {a} over the last 10")
        }
        (Some(r), None) => format!("{r} this or the last drive cycle"),
        (None, Some(a)) => format!("an average of {a} over the last 10 drive cycles"),
        (None, None) => "no count".to_string(),
    }
}

/// The summary from Mode 06's results (`selftests`), the OBD-II codes as (kind, code) with kind "stored", "pending" or
/// "permanent", and each bank's long-term fuel trim.
pub fn summarize(
    selftests: &[TestResult],
    codes: &[(&str, String)],
    trims: &[(u8, f64)],
) -> Summary {
    let counts = health::mode06_misfires(selftests);
    let of = |cylinder: Option<u8>, average: bool| {
        counts
            .iter()
            .find(|c| c.cylinder == cylinder && c.average == average)
            .map(|c| c.count)
    };
    let mut tested: Vec<u8> = counts.iter().filter_map(|c| c.cylinder).collect();
    tested.sort();
    tested.dedup();
    let mut numbers = tested.clone();
    numbers.extend(codes.iter().filter_map(|(_, c)| cylinder_of(c)));
    numbers.sort();
    numbers.dedup();
    let cylinders = numbers
        .into_iter()
        .filter_map(|n| {
            let (average, recent) = (of(Some(n), true), of(Some(n), false));
            let own: Vec<(String, String)> = codes
                .iter()
                .filter(|(_, c)| cylinder_of(c) == Some(n))
                .map(|(kind, c)| (c.clone(), kind.to_string()))
                .collect();
            let counted = [average, recent]
                .iter()
                .filter(|c| c.is_some_and(|v| v > 0))
                .count();
            let sure = match (counted, own.is_empty()) {
                (0, true) => return None,
                (0, false) | (1, true) => Sure::Possible,
                // both counts above zero, but tiny: worth watching, not calling
                (_, true) if largest(average, recent) <= TINY => Sure::Possible,
                (_, true) => Sure::Likely,
                (_, false) => Sure::Sure,
            };
            Some(Cylinder {
                number: n,
                average,
                recent,
                codes: own,
                sure,
            })
        })
        .collect();
    Summary {
        tested: tested.len(),
        cylinders,
        all: (of(None, true), of(None, false)),
        random: codes
            .iter()
            .filter(|(_, c)| c == "P0300")
            .map(|(kind, _)| kind.to_string())
            .collect(),
        trims: trims.to_vec(),
        unread: None,
    }
}

impl Summary {
    /// Whether Mode 06 gave enough to name cylinders: a misfire test for at least one.
    pub fn enough(&self) -> bool {
        self.tested > 0
    }

    /// Whether anything at all speaks of a misfire: a count, or a misfire code.
    pub fn any(&self) -> bool {
        !self.cylinders.is_empty()
            || !self.random.is_empty()
            || self.all.0.is_some_and(|v| v > 0)
            || self.all.1.is_some_and(|v| v > 0)
    }

    /// The verdict in one line: which cylinders and how sure, "no misfires counted", or "not enough to tell".
    pub fn headline(&self) -> String {
        if !self.enough() {
            let why = match (&self.unread, self.all) {
                (Some(why), _) => format!("Mode 06 was not read ({why})"),
                (None, (None, None)) => {
                    "this vehicle's on-board test results (Mode 06) hold no misfire tests".to_string()
                }
                (None, (a, r)) => format!(
                    "Mode 06 counts misfires for all cylinders together only ({}), not for each one",
                    counts_words(a, r)
                ),
            };
            return format!("not enough to tell: {why}");
        }
        if self.cylinders.is_empty() {
            return format!(
                "no misfires counted on {} cylinder{}, and no cylinder's misfire code{}",
                self.tested,
                if self.tested == 1 { "" } else { "s" },
                if self.random.is_empty() {
                    ""
                } else {
                    " (P0300 is set all the same: see below)"
                }
            );
        }
        let named: Vec<String> = self
            .cylinders
            .iter()
            .map(|c| format!("{} ({})", c.number, c.sure.word()))
            .collect();
        let list = match named.as_slice() {
            [one] => one.clone(),
            [first @ .., last] => format!("{} and {last}", first.join(", ")),
            [] => String::new(),
        };
        format!(
            "misfire on cylinder{} {list}",
            if named.len() == 1 { "" } else { "s" }
        )
    }

    /// What the headline rests on, one line each: every cylinder's counts and codes, P0300, the counts for all cylinders
    /// together, and the long-term fuel trims by bank with what a large one points at.
    pub fn details(&self) -> Vec<String> {
        let mut out = Vec::new();
        for c in &self.cylinders {
            let codes: Vec<String> = c
                .codes
                .iter()
                .map(|(code, kind)| format!("{code} {kind}"))
                .collect();
            let counted = c.average.is_some_and(|v| v > 0) || c.recent.is_some_and(|v| v > 0);
            let tested = c.average.is_some() || c.recent.is_some();
            let text = match (codes.is_empty(), counted) {
                (false, true) => format!(
                    "{}, and Mode 06 counts {}: the code and the counts agree",
                    codes.join(", "),
                    sized(c.average, c.recent)
                ),
                (false, false) if tested => format!(
                    "{}, but Mode 06 counts none for it now: an earlier or an intermittent misfire",
                    codes.join(", ")
                ),
                (false, false) if self.unread.is_some() => {
                    format!("{}; Mode 06 was not read", codes.join(", "))
                }
                (false, false) => format!(
                    "{}; Mode 06 has no misfire test for this cylinder",
                    codes.join(", ")
                ),
                (true, _) if c.sure == Sure::Likely => format!(
                    "Mode 06 counts {}; no misfire code yet (a count under the limit that sets one is a misfire all \
                     the same)",
                    sized(c.average, c.recent)
                ),
                (true, _) if largest(c.average, c.recent) <= TINY => format!(
                    "Mode 06 counts {}; no misfire code (a count of {}: watch whether it comes back)",
                    sized(c.average, c.recent),
                    largest(c.average, c.recent)
                ),
                (true, _) => format!(
                    "Mode 06 counts {}; no misfire code (one count alone: watch whether it comes back)",
                    sized(c.average, c.recent)
                ),
            };
            out.push(format!("cylinder {}: {}. {text}", c.number, c.sure.word()));
        }
        if !self.random.is_empty() {
            out.push(format!(
                "P0300 (random, or several cylinders) {}{}",
                self.random.join(" and "),
                if self.cylinders.len() > 1 || self.cylinders.is_empty() {
                    ": look first at what the cylinders share (fuel pressure, a vacuum leak, the ignition supply), \
                     before a single coil or plug"
                } else {
                    ""
                }
            ));
        }
        if !self.enough() {
            // the cylinders' own codes are all there is to go on
            let codes: Vec<String> = self
                .cylinders
                .iter()
                .flat_map(|c| c.codes.iter().map(|(code, kind)| format!("{code} {kind}")))
                .collect();
            if codes.is_empty() && self.random.is_empty() {
                out.push("no misfire code is set (P0300-P0312, stored or pending)".to_string());
            }
        } else if self.all.0.is_some() || self.all.1.is_some() {
            out.push(format!(
                "all cylinders together: {}",
                counts_words(self.all.0, self.all.1)
            ));
        }
        if !self.trims.is_empty() {
            let list: Vec<String> = self
                .trims
                .iter()
                .map(|(bank, t)| format!("bank {bank} {}", trim_words(*t)))
                .collect();
            let mut line = format!("long-term fuel trim: {}", list.join(", "));
            if self.any() {
                let lean: Vec<String> = self
                    .trims
                    .iter()
                    .filter(|t| t.1 >= 10.0)
                    .map(|t| format!("bank {}", t.0))
                    .collect();
                let rich: Vec<String> = self
                    .trims
                    .iter()
                    .filter(|t| t.1 <= -10.0)
                    .map(|t| format!("bank {}", t.0))
                    .collect();
                if !lean.is_empty() {
                    line += &format!(
                        ". {} is adding a lot of fuel: a lean misfire fits (a vacuum leak, low fuel pressure, a dirty \
                         air flow sensor) for the cylinders on it",
                        crate::report::capital(&lean.join(" and "))
                    );
                }
                if !rich.is_empty() {
                    line += &format!(
                        ". {} is taking a lot of fuel away: a rich misfire fits (a leaking injector, high fuel \
                         pressure) for the cylinders on it",
                        crate::report::capital(&rich.join(" and "))
                    );
                }
                if lean.is_empty() && rich.is_empty() {
                    line += ": neither far from zero, so the fuel mixture is not the first suspect (a plug, a coil or \
                             an injector of that cylinder is)";
                }
            }
            out.push(line);
        }
        out
    }

    /// The headline and the details, one line each.
    pub fn lines(&self) -> Vec<String> {
        let mut out = vec![self.headline()];
        out.extend(self.details());
        out
    }
}

/// The engine's reading of a value (7E8, else the first module that answered).
fn engine(r: &[j1979::Reading]) -> Option<f64> {
    r.iter()
        .find(|x| x.from == "7E8")
        .or(r.first())
        .map(|x| x.value)
}

/// Reads what the summary needs from the vehicle on `link` (the stored and pending codes, Mode 06, the long-term trims)
/// and puts it together. Mode 06 that cannot be read (a vehicle not on CAN) is "not enough to tell", with why. Reads only.
pub fn read(link: &mut dyn Link) -> Result<Summary, ObdError> {
    let mut codes: Vec<(&str, String)> = Vec::new();
    for (kind, label) in [(DtcKind::Stored, "stored"), (DtcKind::Pending, "pending")] {
        for (_, _, list) in j1979::dtcs(link, kind)? {
            codes.extend(list.into_iter().map(|c| (label, c)));
        }
    }
    let (selftests, unread) = match crate::mode06::read(link) {
        Ok(r) => (r, None),
        Err(ObdError::Adapter(why)) => (Vec::new(), Some(why)),
        Err(e) => return Err(e),
    };
    let mut trims = Vec::new();
    for (pid, readings) in j1979::read_many(link, &[0x07, 0x09])? {
        if let Some(v) = engine(&readings) {
            trims.push((if pid == 0x07 { 1 } else { 2 }, v));
        }
    }
    let mut s = summarize(&selftests, &codes, &trims);
    s.unread = unread;
    Ok(s)
}

/// The summary of a reading already made for a report (`report::Diagnosis`): its Mode 06 results (or why Mode 06 was
/// not read), its stored and pending codes and the long-term trims among its live values. Nothing more is asked of the
/// vehicle.
pub fn of_diagnosis(d: &crate::report::Diagnosis) -> Summary {
    let codes: Vec<(&str, String)> = d
        .codes
        .iter()
        .filter(|(kind, _, _)| matches!(*kind, "stored" | "pending"))
        .flat_map(|(kind, _, list)| list.iter().map(move |c| (*kind, c.clone())))
        .collect();
    let trims: Vec<(u8, f64)> = d
        .snapshot
        .iter()
        .filter_map(|(pid, v)| match pid {
            0x07 => Some((1, *v)),
            0x09 => Some((2, *v)),
            _ => None,
        })
        .collect();
    let mut s = summarize(&d.selftests, &codes, &trims);
    s.unread = d.selftests_unread.clone();
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::Elm;
    use crate::sim::SimCar;

    fn on(car: SimCar) -> Summary {
        read(&mut Elm::connect(Box::new(car)).unwrap()).unwrap()
    }

    /// ICA-175's done: the simulator's cylinder 3 is named from Mode 06 alone; a simulated P0303 and the counts agree; a
    /// vehicle without misfire MIDs reads "not enough to tell".
    #[test]
    fn cylinder_3_from_the_counts_alone_then_with_its_code_and_not_enough_without_the_tests() {
        // the simulated engine: six cylinders tested, cylinder 3 counting 7 and an average of 3, P0171 stored
        let s = on(SimCar::new());
        assert_eq!(s.tested, 6);
        assert_eq!(s.cylinders.len(), 1);
        assert_eq!(
            (s.cylinders[0].number, s.cylinders[0].sure),
            (3, Sure::Likely)
        );
        assert_eq!(s.headline(), "misfire on cylinder 3 (likely)");
        let lines = s.lines();
        assert_eq!(
            lines[1],
            "cylinder 3: likely. Mode 06 counts 7 this or the last drive cycle and an average of 3 over the last 10 (a \
             few); no misfire code yet (a count under the limit that sets one is a misfire all the same)"
        );
        assert_eq!(
            lines[2],
            "all cylinders together: 7 this or the last drive cycle and an average of 4 over the last 10"
        );
        assert!(
            lines[3].starts_with(
                "long-term fuel trim: bank 1 +11.7 %. Bank 1 is adding a lot of fuel: a lean misfire fits"
            ),
            "{lines:?}"
        );
        assert_eq!(lines.len(), 4, "{lines:?}");

        // with P0303 stored (and P0300 pending): the code and the counts agree
        let s = on(SimCar::new().with_obd_codes(&[[0x03, 0x03]], &[[0x03, 0x00]]));
        assert_eq!(s.headline(), "misfire on cylinder 3 (sure)");
        let lines = s.lines();
        assert_eq!(
            lines[1],
            "cylinder 3: sure. P0303 stored, and Mode 06 counts 7 this or the last drive cycle and an average of 3 \
             over the last 10 (a few): the code and the counts agree"
        );
        assert_eq!(lines[2], "P0300 (random, or several cylinders) pending");

        // no misfire MIDs: not enough to tell, whatever else there is
        let s = on(SimCar::new().without_misfire_tests());
        assert!(!s.enough());
        assert_eq!(
            s.headline(),
            "not enough to tell: this vehicle's on-board test results (Mode 06) hold no misfire tests"
        );
        assert_eq!(
            s.details()[0],
            "no misfire code is set (P0300-P0312, stored or pending)"
        );
        // and a misfire code is still said as what there is
        let s = on(SimCar::new()
            .without_misfire_tests()
            .with_obd_codes(&[[0x03, 0x03]], &[]));
        assert!(s.headline().starts_with("not enough to tell"));
        assert_eq!(
            s.details()[0],
            "cylinder 3: possible. P0303 stored; Mode 06 has no misfire test for this cylinder"
        );
    }

    fn result(mid: u8, tid: u8, value: i64) -> TestResult {
        TestResult {
            mid,
            tid,
            uasid: 0x24,
            value,
            min: 0,
            max: 65535,
            legacy: false,
        }
    }

    #[test]
    fn how_sure_follows_the_counts_and_the_codes() {
        // four cylinders: 1 clean, 2 one count only, 3 both counts, 4 clean but with a pending code
        let tests: Vec<TestResult> = [
            (0xA2, 0, 0),
            (0xA3, 0, 4),
            (0xA4, 2, 9),
            (0xA5, 0, 0),
            (0xA1, 2, 13),
        ]
        .iter()
        .flat_map(|(mid, avg, now)| [result(*mid, 0x0B, *avg), result(*mid, 0x0C, *now)])
        .collect();
        let codes = [
            ("pending", "P0304".to_string()),
            ("stored", "P0420".to_string()),
        ];
        let s = summarize(&tests, &codes, &[(1, 2.3), (2, -1.6)]);
        assert_eq!(s.tested, 4);
        let sure: Vec<(u8, Sure)> = s.cylinders.iter().map(|c| (c.number, c.sure)).collect();
        assert_eq!(
            sure,
            [(2, Sure::Possible), (3, Sure::Likely), (4, Sure::Possible)]
        );
        assert_eq!(
            s.headline(),
            "misfire on cylinders 2 (possible), 3 (likely) and 4 (possible)"
        );
        let d = s.details();
        assert_eq!(
            d[0],
            "cylinder 2: possible. Mode 06 counts 4 this or the last drive cycle and an average of 0 over the last 10 \
             (a few); no misfire code (one count alone: watch whether it comes back)"
        );
        assert_eq!(
            d[2],
            "cylinder 4: possible. P0304 pending, but Mode 06 counts none for it now: an earlier or an intermittent \
             misfire"
        );
        assert!(
            d.last().unwrap().starts_with(
                "long-term fuel trim: bank 1 +2.3 %, bank 2 -1.6 %: neither far from zero"
            ),
            "{d:?}"
        );
        // nothing counted, no code: clean, and the trims are only stated
        let clean: Vec<TestResult> = (0xA2..=0xA5)
            .flat_map(|mid| [result(mid, 0x0B, 0), result(mid, 0x0C, 0)])
            .collect();
        let s = summarize(&clean, &[], &[(1, 12.0)]);
        assert!(!s.any());
        assert_eq!(
            s.lines(),
            vec![
                "no misfires counted on 4 cylinders, and no cylinder's misfire code".to_string(),
                "long-term fuel trim: bank 1 +12.0 %".to_string()
            ]
        );
        // P0300 alone, nothing counted for a cylinder
        let s = summarize(&clean, &[("stored", "P0300".to_string())], &[(2, -14.0)]);
        assert_eq!(
            s.headline(),
            "no misfires counted on 4 cylinders, and no cylinder's misfire code (P0300 is set all the same: see below)"
        );
        assert!(s.details()[0]
            .starts_with("P0300 (random, or several cylinders) stored: look first at what"));
        assert!(
            s.details()[1].contains("Bank 2 is taking a lot of fuel away: a rich misfire fits"),
            "{:?}",
            s.details()
        );
        // only the count for all cylinders together
        let s = summarize(&[result(0xA1, 0x0C, 5)], &[], &[]);
        assert_eq!(
            s.headline(),
            "not enough to tell: Mode 06 counts misfires for all cylinders together only (5 this or the last drive \
             cycle), not for each one"
        );
        // a count of 1 and a count of 500 do not read alike: tiny counts are only possible, and each line says the size
        let sizes: Vec<TestResult> = [(0xA2, 1, 1), (0xA3, 300, 500), (0xA4, 30, 12), (0xA5, 1, 2)]
            .iter()
            .flat_map(|(mid, avg, now)| [result(*mid, 0x0B, *avg), result(*mid, 0x0C, *now)])
            .collect();
        let s = summarize(&sizes, &[("stored", "P0304".to_string())], &[]);
        let sure: Vec<(u8, Sure)> = s.cylinders.iter().map(|c| (c.number, c.sure)).collect();
        assert_eq!(
            sure,
            [
                (1, Sure::Possible),
                (2, Sure::Likely),
                (3, Sure::Likely),
                (4, Sure::Sure)
            ]
        );
        let d = s.details();
        assert_eq!(
            d[0],
            "cylinder 1: possible. Mode 06 counts 1 this or the last drive cycle and an average of 1 over the last 10 \
             (barely any); no misfire code (a count of 1: watch whether it comes back)"
        );
        assert!(
            d[1].starts_with(
                "cylinder 2: likely. Mode 06 counts 500 this or the last drive cycle and an average of 300 over the \
                 last 10 (a great many); no misfire code yet"
            ),
            "{d:?}"
        );
        assert!(
            d[2].contains("an average of 30 over the last 10 (many)"),
            "{d:?}"
        );
        // a code and a tiny count still agree: sure, and the size is said
        assert!(
            d[3].starts_with(
                "cylinder 4: sure. P0304 stored, and Mode 06 counts 2 this or the last drive cycle"
            ) && d[3].contains("(barely any): the code and the counts agree"),
            "{d:?}"
        );
        assert_eq!(
            [
                size(0),
                size(2),
                size(3),
                size(20),
                size(21),
                size(200),
                size(201)
            ],
            [
                "barely any",
                "barely any",
                "a few",
                "a few",
                "many",
                "many",
                "a great many"
            ]
        );
        // Mode 06 not read at all (a vehicle not on CAN) is said as that, not as "no misfire tests"
        let d = crate::report::Diagnosis {
            selftests_unread: Some(
                "on-board test results are read on CAN vehicles only so far".into(),
            ),
            codes: vec![("stored", "engine (7E8)".into(), vec!["P0302".into()])],
            ..Default::default()
        };
        let s = of_diagnosis(&d);
        assert_eq!(
            s.headline(),
            "not enough to tell: Mode 06 was not read (on-board test results are read on CAN vehicles only so far)"
        );
        assert_eq!(
            s.details()[0],
            "cylinder 2: possible. P0302 stored; Mode 06 was not read"
        );
        // the codes that name a cylinder
        assert_eq!(cylinder_of("P0301"), Some(1));
        assert_eq!(cylinder_of("P0312"), Some(12));
        assert_eq!(cylinder_of("P0300"), None);
        assert_eq!(cylinder_of("P0313"), None);
        assert_eq!(cylinder_of("P030A"), None);
        assert_eq!(cylinder_of("P0171"), None);
        assert_eq!(cylinder_of("C0301"), None);
    }

    /// A report's own reading gives the same summary as reading the vehicle for it.
    #[test]
    fn a_reports_reading_gives_the_same_summary() {
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        let d = crate::report::collect(&mut elm, &crate::vehicles::builtin(), false).unwrap();
        let s = of_diagnosis(&d);
        assert_eq!(s.headline(), "misfire on cylinder 3 (likely)");
        assert_eq!(s.trims, vec![(1, 11.71875)]);
    }
}
