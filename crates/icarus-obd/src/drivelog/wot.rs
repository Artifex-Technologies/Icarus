//! Full-throttle stretches of a recorded drive (ICA-114): each one summarized with the lambda the engine computer aimed
//! for (commanded lambda, standard value 44) beside the lambda the front wide-band sensor of each bank measured (24 and
//! 28, or 34 and 38 where the sensor is the current type), and a stretch that ran leaner than commanded flagged. At full
//! throttle the engine runs open loop on its tables, richer than 1.00 on purpose to keep the pistons and the catalysts
//! cool: measured lambda above the commanded one there means the fuel delivered falls short of what the tables ask for
//! (a weak pump, a clogged filter or injector, an air meter reading low, a fuel the tables were not written for).
//!
//! A stretch is the rows in a row with the accelerator pedal (49, else 4A) at `FULL_PEDAL` or more, or the throttle
//! position (11) at `FULL_THROTTLE` or more, lasting `MIN_S` or longer; a gap between rows longer than `GAP_S` ends it.
//! Either one counts: a drive-by-wire engine computer may hold the throttle plate short of wide open with the pedal on
//! the floor, and a pedal sensor need not read 90 % there (the value is a share of the sensor's 5 V), so the throttle
//! the engine computer gave and the pedal are both said for every stretch, and the highest of each when no stretch is
//! found. What the pedal reads on the floor is kept per vehicle (`derived::Gearing::full_pedal`, `icarus garage pedal`,
//! ICA-270) and used in place of `FULL_PEDAL` for its recordings.
//!
//! Every rule counts rows as well as seconds, so it holds at two rows a second as at ten. The first `SETTLE_ROWS` rows
//! of a stretch and its first `SETTLE_S` are not judged (the mixture and the sensor are still catching up with the
//! pedal). A bank is flagged only when its measured lambda is `LEAN_MARGIN` or more above the commanded one in
//! `LEAN_ROWS` judged rows in a row, `LEAN_S` or more from the first of them to the last: one odd row never flags a
//! stretch (a row left out around a fuel cut does not break such a run: it is no evidence either way). A bank with fewer judged rows than that says so (too few rows to judge) and is never called lean. Rows in
//! fuel cut (the rev or speed limiter: commanded lambda under `FUEL_CUT_COMMANDED`, as some engines report it there,
//! or a sensor at `FUEL_CUT_LAMBDA` or more, where only air passes) are counted apart, and the rows within
//! `FUEL_CUT_AROUND_S` either side of them are not judged (the sensor is still climbing into the cut or coming back out
//! of it): none of that is a lean mixture, as the drive summary holds for coasting. Offline: only the file is read.

use super::{series, Series};

/// Full throttle by the throttle plate: the throttle position (standard value 11, percent) at this or more. A
/// drive-by-wire throttle reads near 80 % wide open on most engines, and under 50 % in ordinary driving.
pub const FULL_THROTTLE: f64 = 70.0;
/// Full throttle by the pedal: the accelerator pedal position (49, else 4A; percent) at this or more.
pub const FULL_PEDAL: f64 = 90.0;
/// A stretch lasts at least this long (seconds).
pub const MIN_S: f64 = 1.0;
/// A gap between rows longer than this (seconds) ends a stretch: a stalled recording is not driving.
pub const GAP_S: f64 = 2.0;
/// The first rows of a stretch, and its first seconds, are not judged: the mixture and the sensor are catching up
/// with the pedal.
pub const SETTLE_ROWS: usize = 2;
pub const SETTLE_S: f64 = 0.5;
/// Leaner than commanded: measured lambda this much or more above the commanded one (0.03 is about 0.4 of an AFR point).
pub const LEAN_MARGIN: f64 = 0.03;
/// Flagged when it is that lean in this many judged rows in a row, this long (seconds) from the first to the last.
pub const LEAN_ROWS: usize = 3;
pub const LEAN_S: f64 = 0.5;
/// A sensor reading this lambda or more is in fuel cut (a limiter), not a lean mixture: no gasoline engine fires there.
pub const FUEL_CUT_LAMBDA: f64 = 1.5;
/// Commanded lambda under this is fuel cut too: no engine is fuelled that rich, and some report a value like 0.48 while
/// the injectors are off (ICA-86).
pub const FUEL_CUT_COMMANDED: f64 = 0.6;
/// Rows within this long (seconds) either side of a fuel-cut row are not judged.
pub const FUEL_CUT_AROUND_S: f64 = 1.0;

/// What counts as full throttle and as lean (`--throttle`, `--pedal`, `--margin`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    pub throttle: f64,
    pub pedal: f64,
    pub margin: f64,
}

impl Default for Options {
    fn default() -> Options {
        Options {
            throttle: FULL_THROTTLE,
            pedal: FULL_PEDAL,
            margin: LEAN_MARGIN,
        }
    }
}

impl Options {
    /// The defaults with the pedal reading that counts as floored on the vehicle whose folder is `dir`
    /// (`derived::Gearing::full_pedal`), when it has one. A file that does not read is said, never taken as empty.
    pub fn of_vehicle(dir: Option<&std::path::Path>) -> Result<Options, String> {
        let d = Options::default();
        let own = dir.map(crate::derived::load).transpose()?;
        Ok(Options {
            pedal: own.and_then(|g| g.full_pedal).unwrap_or(d.pedal),
            ..d
        })
    }

    /// `of_vehicle` for the vehicle a recording is of (`trip::vehicle_dir_of`).
    pub fn of_recording(path: Option<&std::path::Path>, text: &str) -> Result<Options, String> {
        Options::of_vehicle(super::trip::vehicle_dir_of(path, text).as_deref())
    }
}

/// The leanest moment of a bank in a stretch: measured against commanded.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moment {
    /// Seconds into the recording.
    pub t: f64,
    pub commanded: f64,
    pub measured: f64,
    pub rpm: Option<f64>,
}

impl Moment {
    /// Measured minus commanded: above 0 is leaner than commanded.
    pub fn gap(&self) -> f64 {
        self.measured - self.commanded
    }
}

/// What a bank's rows say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Not leaner than commanded in `LEAN_ROWS` rows in a row.
    NotLean,
    /// Leaner than commanded in `LEAN_ROWS` judged rows or more in a row, over `LEAN_S` or longer.
    Lean,
    /// Fewer than `LEAN_ROWS` judged rows: nothing is said either way.
    TooFew,
}

/// One bank's front sensor over a stretch.
#[derive(Clone, Debug, PartialEq)]
pub struct Bank {
    pub name: &'static str,
    /// The rows judged: after the settling rows, away from fuel cut, with this sensor and commanded lambda both read.
    pub rows: usize,
    /// Mean measured lambda, and mean of measured minus commanded, over those rows.
    pub measured: f64,
    pub gap: f64,
    /// The row with the largest measured minus commanded.
    pub leanest: Moment,
    /// The longest run of judged rows in a row leaner than commanded by the margin: how many rows, and the time from
    /// the first of them to the last (seconds).
    pub lean_rows: usize,
    pub lean_s: f64,
    /// The rows around a fuel cut that were left out between that run's first row and its last (not judged, and so
    /// passed over: no evidence either way). Said in the verdict, since the run then spans a cut.
    pub lean_passed_over: usize,
    pub verdict: Verdict,
}

/// One full-throttle stretch.
#[derive(Clone, Debug, PartialEq)]
pub struct Stretch {
    /// When it began (seconds into the recording) and how long it lasted.
    pub start: f64,
    pub seconds: f64,
    pub rows: usize,
    /// Engine speed and road speed (km/h, as recorded) at its first and last row.
    pub rpm: Option<(f64, f64)>,
    pub kmh: Option<(f64, f64)>,
    /// The lowest and highest pedal position, and throttle position (what the engine computer gave), during it.
    pub pedal: Option<(f64, f64)>,
    pub throttle: Option<(f64, f64)>,
    /// Commanded lambda over the rows judged: its mean and the richest (lowest) it held for two readings in a row: an
    /// automatic's upshift dips the command for one (ICA-270).
    pub commanded: Option<(f64, f64)>,
    pub banks: Vec<Bank>,
    /// Rows in fuel cut (commanded lambda under `FUEL_CUT_COMMANDED`, or a sensor at `FUEL_CUT_LAMBDA` or more), left
    /// out of the banks with the rows `FUEL_CUT_AROUND_S` either side of them.
    pub fuel_cut: usize,
}

impl Stretch {
    /// A bank ran leaner than commanded.
    pub fn lean(&self) -> bool {
        self.banks.iter().any(|b| b.verdict == Verdict::Lean)
    }
}

/// A drive's full-throttle stretches.
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub options: Options,
    pub stretches: Vec<Stretch>,
    /// The highest pedal position and throttle position in the recording (None: it has no such column).
    pub top_pedal: Option<f64>,
    pub top_throttle: Option<f64>,
    /// Whether the recording has a pedal column, and a throttle position column.
    pub has_pedal: bool,
    pub has_throttle: bool,
    /// What the comparison needs that the recording lacks, in words.
    pub lacking: Vec<&'static str>,
}

/// Under this pedal reading (percent) nothing is said of a sensor that stops short: no pedal on the floor reads less.
pub const FLOORED_AT_LEAST: f64 = 50.0;
/// The pedal's own figure, and how to keep it.
pub const PEDAL_ADVICE: &str = "If the pedal was on the floor in this drive, its sensor reads less there than Icarus looks \
    for: `icarus garage pedal 62` keeps this vehicle's own figure (a little under the highest it reads floored)";

/// What a recording with neither column lacks.
pub const NO_TRIGGER: &str = "accelerator pedal or throttle position";

impl Summary {
    /// How many stretches ran leaner than commanded.
    pub fn lean(&self) -> usize {
        self.stretches.iter().filter(|s| s.lean()).count()
    }

    /// What full throttle is taken to be in this recording, in words.
    pub fn rule(&self) -> String {
        let (p, t) = (self.options.pedal, self.options.throttle);
        match (self.has_pedal, self.has_throttle) {
            (true, true) => format!(
                "accelerator pedal {p:.0} % or more, or throttle position {t:.0} % or more, for {MIN_S:.0} s or longer"
            ),
            (true, false) => format!("accelerator pedal {p:.0} % or more for {MIN_S:.0} s or longer"),
            _ => format!(
                "throttle position {t:.0} % or more for {MIN_S:.0} s or longer; this recording has no accelerator \
                 pedal column, so the throttle alone is looked at"
            ),
        }
    }

    /// What to do when the pedal was floored and yet no stretch was found: its sensor may stop short of the figure looked
    /// for. Said when it went at least halfway (a gentle drive needs no such advice).
    pub fn pedal_advice(&self) -> Option<String> {
        self.top_pedal
            .filter(|t| (FLOORED_AT_LEAST..self.options.pedal).contains(t))
            .map(|_| PEDAL_ADVICE.to_string())
    }

    /// How far the pedal and the throttle went: "the pedal reached 41 % and the throttle 18 % at most".
    pub fn reached(&self) -> String {
        let pct = |v: Option<f64>| v.map_or("no reading".to_string(), |t| format!("{t:.0} %"));
        match (self.has_pedal, self.has_throttle) {
            (true, true) => format!(
                "the pedal reached {} and the throttle {} at most",
                pct(self.top_pedal),
                pct(self.top_throttle)
            ),
            (true, false) => format!("the pedal reached {} at most", pct(self.top_pedal)),
            _ => format!("the throttle reached {} at most", pct(self.top_throttle)),
        }
    }
}

/// The column whose name begins with `start` (lowercase): "throttle position" is not "relative throttle position".
fn starting(s: &Series, start: &str) -> Option<usize> {
    s.names
        .iter()
        .position(|n| n.to_lowercase().starts_with(start))
}

/// A bank's front wide-band sensor: the voltage-type value (24, 28) or the current-type one (34, 38), whichever the
/// recording has more readings of (a vehicle answers one of them; both give lambda the same way).
fn sensor(s: &Series, bank: u8) -> Option<usize> {
    let readings = |c: usize| s.cols[c].iter().flatten().count();
    [
        format!("wide-band lambda, bank {bank} sensor 1"),
        format!("wide-band lambda (current), bank {bank} sensor 1"),
    ]
    .iter()
    .filter_map(|n| starting(s, n))
    .filter(|c| readings(*c) > 0)
    .max_by_key(|c| readings(*c))
}

/// A recording's full-throttle stretches.
pub fn summarize(text: &str, options: Options) -> Result<Summary, String> {
    Ok(of_series(&series(text)?, options))
}

/// The full-throttle stretches of a recording already read.
pub fn of_series(s: &Series, options: Options) -> Summary {
    let n = s.t.len();
    let at = |c: Option<usize>, i: usize| c.and_then(|c| s.cols[c][i]).filter(|v| v.is_finite());
    let ends = |c: Option<usize>, a: usize, b: usize| {
        let v: Vec<f64> = (a..=b).filter_map(|i| at(c, i)).collect();
        Some((*v.first()?, *v.last()?))
    };
    let low_high = |c: Option<usize>, a: usize, b: usize| {
        let v: Vec<f64> = (a..=b).filter_map(|i| at(c, i)).collect();
        (!v.is_empty()).then(|| {
            (
                v.iter().copied().fold(f64::MAX, f64::min),
                v.iter().copied().fold(f64::MIN, f64::max),
            )
        })
    };
    let thr = starting(s, "throttle position");
    // the pedal's first sensor, else its second
    let pedal = starting(s, "accelerator pedal position d")
        .or_else(|| starting(s, "accelerator pedal position e"));
    let mut out = Summary {
        options,
        stretches: vec![],
        top_pedal: n
            .checked_sub(1)
            .and_then(|l| low_high(pedal, 0, l))
            .map(|x| x.1),
        top_throttle: n
            .checked_sub(1)
            .and_then(|l| low_high(thr, 0, l))
            .map(|x| x.1),
        has_pedal: pedal.is_some(),
        has_throttle: thr.is_some(),
        lacking: vec![],
    };
    if thr.is_none() && pedal.is_none() {
        out.lacking.push(NO_TRIGGER);
        return out;
    }
    let commanded = starting(s, "commanded lambda");
    let banks = [("bank 1", sensor(s, 1)), ("bank 2", sensor(s, 2))];
    if commanded.is_none() {
        out.lacking.push("commanded lambda");
    }
    if banks.iter().all(|b| b.1.is_none()) {
        out.lacking.push("front wide-band lambda sensor");
    }
    let (rpm, speed) = (
        starting(s, "engine speed"),
        starting(s, "vehicle speed [km/h]"),
    );
    // fuel cut, by either sign of it, and the rows a moment either side of a cut row
    let cut: Vec<bool> = (0..n)
        .map(|i| {
            at(commanded, i).is_some_and(|c| c < FUEL_CUT_COMMANDED)
                || banks
                    .iter()
                    .any(|(_, c)| at(*c, i).is_some_and(|v| v >= FUEL_CUT_LAMBDA))
        })
        .collect();
    let near_cut = |i: usize| {
        (0..=i)
            .rev()
            .take_while(|&j| s.t[i] - s.t[j] <= FUEL_CUT_AROUND_S)
            .any(|j| cut[j])
            || (i..n)
                .take_while(|&j| s.t[j] - s.t[i] <= FUEL_CUT_AROUND_S)
                .any(|j| cut[j])
    };
    // the runs of rows at full throttle: the pedal down, or the plate open
    let full = |i: usize| {
        at(pedal, i).is_some_and(|v| v >= options.pedal)
            || at(thr, i).is_some_and(|v| v >= options.throttle)
    };
    let mut runs: Vec<(usize, usize)> = vec![];
    let mut open: Option<(usize, usize)> = None;
    for (i, &now) in s.t.iter().enumerate() {
        let on = full(i);
        open = match open {
            Some((a, b)) if on && now - s.t[b] <= GAP_S => Some((a, i)),
            Some(run) => {
                runs.push(run);
                on.then_some((i, i))
            }
            None => on.then_some((i, i)),
        };
    }
    runs.extend(open);
    for (a, b) in runs {
        // a row counts until the next one, the last as long as the one before it
        let end = if b > a {
            s.t[b] + (s.t[b] - s.t[b - 1]).min(GAP_S)
        } else {
            s.t[b]
        };
        let seconds = end - s.t[a];
        if seconds < MIN_S {
            continue;
        }
        let judged: Vec<bool> = (a..=b)
            .map(|i| i - a >= SETTLE_ROWS && s.t[i] - s.t[a] >= SETTLE_S && !near_cut(i))
            .collect();
        let judged_at = |i: usize| judged[i - a];
        let aimed: Vec<f64> = (a..=b)
            .filter(|i| judged_at(*i))
            .filter_map(|i| at(commanded, i))
            .collect();
        let mut stretch = Stretch {
            start: s.t[a],
            seconds,
            rows: b - a + 1,
            rpm: ends(rpm, a, b),
            kmh: ends(speed, a, b),
            pedal: low_high(pedal, a, b),
            throttle: low_high(thr, a, b),
            commanded: (!aimed.is_empty()).then(|| {
                (
                    aimed.iter().sum::<f64>() / aimed.len() as f64,
                    held_richest(&aimed),
                )
            }),
            banks: vec![],
            fuel_cut: (a..=b).filter(|i| cut[*i]).count(),
        };
        for (name, col) in banks {
            // a judged row of this bank: (the row, commanded, measured)
            let row = |i: usize| {
                judged_at(i)
                    .then(|| at(commanded, i).zip(at(col, i)))
                    .flatten()
            };
            let rows: Vec<Moment> = (a..=b)
                .filter_map(|i| {
                    row(i).map(|(c, m)| Moment {
                        t: s.t[i],
                        commanded: c,
                        measured: m,
                        rpm: at(rpm, i),
                    })
                })
                .collect();
            // the first of the leanest rows (`max_by` keeps the last of equals, so from the end)
            let Some(leanest) = rows
                .iter()
                .rev()
                .copied()
                .max_by(|x, y| x.gap().total_cmp(&y.gap()))
            else {
                continue;
            };
            // the longest run of judged rows in a row at the margin or more: a judged row that is not that lean, or
            // lacks a reading, ends a run; a row not judged at all (around a fuel cut) is no evidence either way and
            // is passed over, so a bank lean before a limiter cut and after it is one run. (rows, seconds from its
            // first row to its last, the rows passed over between them)
            let mut best = (0usize, 0.0f64, 0usize);
            let mut run: Option<(usize, f64, f64, usize)> = None;
            // rows not judged since the run's last lean row: counted into the run only if it goes on after them
            let mut pending = 0usize;
            for (i, &now) in s.t.iter().enumerate().take(b + 1).skip(a) {
                if !judged_at(i) {
                    pending += 1;
                    continue;
                }
                let lean = row(i).is_some_and(|(c, m)| m - c >= options.margin);
                run = match (lean, run) {
                    (true, Some((k, t0, _, over))) => Some((k + 1, t0, now, over + pending)),
                    (true, None) => Some((1, now, now, 0)),
                    (false, _) => None,
                };
                pending = 0;
                if let Some((k, t0, t1, over)) = run {
                    if (k, t1 - t0) > (best.0, best.1) {
                        best = (k, t1 - t0, over);
                    }
                }
            }
            let count = rows.len() as f64;
            stretch.banks.push(Bank {
                name,
                rows: rows.len(),
                measured: rows.iter().map(|m| m.measured).sum::<f64>() / count,
                gap: rows.iter().map(Moment::gap).sum::<f64>() / count,
                leanest,
                lean_rows: best.0,
                lean_s: best.1,
                lean_passed_over: best.2,
                verdict: if rows.len() < LEAN_ROWS {
                    Verdict::TooFew
                } else if best.0 >= LEAN_ROWS && best.1 >= LEAN_S {
                    Verdict::Lean
                } else {
                    Verdict::NotLean
                },
            });
        }
        out.stretches.push(stretch);
    }
    out
}

/// The richest (lowest) commanded lambda held for two readings in a row; of one reading, that one.
fn held_richest(aimed: &[f64]) -> f64 {
    if let [one] = aimed {
        return *one;
    }
    aimed
        .windows(2)
        .map(|w| w[0].max(w[1]))
        .fold(f64::MAX, f64::min)
}

/// Lambda with the air/fuel ratio it is on gasoline's scale: "0.85 (12.5:1)".
fn lambda(v: f64) -> String {
    format!("{v:.2} ({:.1}:1)", crate::derived::afr(v))
}

fn rows(n: usize) -> String {
    format!("{n} row{}", if n == 1 { "" } else { "s" })
}

/// A bank's verdict in words, with the rows it stands on.
fn verdict(b: &Bank) -> String {
    match b.verdict {
        Verdict::Lean => format!(
            "LEAN: {} judged in a row leaner than commanded, over {:.1} s{}",
            rows(b.lean_rows),
            b.lean_s,
            passed_over(b)
        ),
        Verdict::TooFew => format!(
            "too few rows to judge ({}; it takes {LEAN_ROWS})",
            rows(b.rows)
        ),
        Verdict::NotLean if b.lean_rows == 0 => "as commanded or richer".into(),
        Verdict::NotLean => format!(
            "not flagged: {} judged in a row leaner than commanded at most (it takes {LEAN_ROWS}){}",
            rows(b.lean_rows),
            passed_over(b)
        ),
    }
}

/// What a verdict adds when its run of lean rows spans a fuel cut: the rows left out between them, said, since those
/// rows were not looked at.
fn passed_over(b: &Bank) -> String {
    match b.lean_passed_over {
        0 => String::new(),
        n => format!(
            "; {} around a fuel cut between them left out, not judged",
            rows(n)
        ),
    }
}

/// The flag's rule, in words.
fn lean_rule(margin: f64) -> String {
    format!(
        "measured lambda {margin:.2} or more above commanded in {LEAN_ROWS} judged rows or more in a row, over \
         {LEAN_S} s or longer"
    )
}

fn span(v: Option<(f64, f64)>, unit: &str) -> String {
    match (v, unit) {
        (None, _) => "-".into(),
        (Some((a, b)), "km/h") => format!(
            "{:.0} to {:.0} mph ({a:.0} to {b:.0} km/h)",
            a * 0.621371,
            b * 0.621371
        ),
        (Some((a, b)), u) => format!("{a:.0} to {b:.0} {u}"),
    }
}

/// The pedal and the throttle the engine computer gave during a stretch: "pedal 92 to 95 %, throttle 61 to 82 %".
fn pedal_throttle(s: &Stretch) -> String {
    let part =
        |name: &str, v: Option<(f64, f64)>| v.map(|(a, b)| format!("{name} {a:.0} to {b:.0} %"));
    let parts: Vec<String> = [part("pedal", s.pedal), part("throttle", s.throttle)]
        .into_iter()
        .flatten()
        .collect();
    if parts.is_empty() {
        "-".into()
    } else {
        parts.join(", ")
    }
}

/// The summary in words and a table (Markdown); speeds in mph first.
pub fn words(name: &str, w: &Summary) -> String {
    let mut o = format!("# Full throttle in {name}\n\n");
    if w.lacking.contains(&NO_TRIGGER) {
        o.push_str(
            "This recording has no accelerator pedal or throttle position column, so full-throttle stretches cannot be \
             found in it.\n",
        );
        return o;
    }
    if w.stretches.is_empty() {
        o.push_str(&format!(
            "No full-throttle stretch in this drive ({}); {}.{}\n",
            w.rule(),
            w.reached(),
            w.pedal_advice()
                .map(|a| format!(" {a}."))
                .unwrap_or_default()
        ));
        return o;
    }
    let n = w.stretches.len();
    o.push_str(&format!(
        "{} ({}). Lambda as commanded by the engine computer and as each bank's front wide-band sensor measured it, with \
         the air/fuel ratio on gasoline's scale (lambda x 14.7; E10 is chemically correct near 14.1, so read it as a \
         scale, not as the fuel's own ratio). The first {SETTLE_ROWS} rows of each stretch are not judged.\n\n",
        count(n),
        w.rule()
    ));
    if !w.lacking.is_empty() {
        o.push_str(&format!(
            "This recording has no {} column, so commanded and measured lambda cannot be compared.\n\n",
            w.lacking.join(" and no ")
        ));
    }
    o.push_str("| # | At | Lasted | Engine speed | Road speed | Pedal, throttle | Commanded (mean, richest held) | Bank | Measured (mean) | Measured - commanded (mean) | Leanest against commanded | Verdict |\n|---:|---:|---:|---|---|---|---|---|---|---:|---|---|\n");
    for (k, s) in w.stretches.iter().enumerate() {
        let head = format!(
            "| {} | {:.1} s | {:.1} s ({}) | {} | {} | {} | {} |",
            k + 1,
            s.start,
            s.seconds,
            rows(s.rows),
            span(s.rpm, "rpm"),
            span(s.kmh, "km/h"),
            pedal_throttle(s),
            s.commanded
                .map_or("-".into(), |(m, r)| format!("{}, {}", lambda(m), lambda(r)))
        );
        if s.banks.is_empty() {
            o.push_str(&format!(
                "{head} - | - | - | - | {} |\n",
                if w.lacking.is_empty() {
                    "too few rows to judge (none after the first rows and the fuel cut)"
                } else {
                    "not compared"
                }
            ));
        }
        for b in &s.banks {
            let l = &b.leanest;
            o.push_str(&format!(
                "{head} {} | {} | {:+.3} | {:+.3} at {:.1} s{} ({} against {}) | {} |\n",
                b.name,
                lambda(b.measured),
                b.gap,
                l.gap(),
                l.t,
                l.rpm.map_or(String::new(), |r| format!(", {r:.0} rpm")),
                lambda(l.measured),
                lambda(l.commanded),
                verdict(b)
            ));
        }
    }
    let cut: usize = w.stretches.iter().map(|s| s.fuel_cut).sum();
    if cut > 0 {
        o.push_str(&format!(
            "\nFuel cut: {} with commanded lambda under {FUEL_CUT_COMMANDED} or a sensor at lambda {FUEL_CUT_LAMBDA} or \
             more (the rev or speed limiter: only air passes), left out above with the rows {FUEL_CUT_AROUND_S:.0} s \
             either side of them; that is not a lean mixture.\n",
            rows(cut)
        ));
    }
    match w.lean() {
        0 if w.lacking.is_empty() => o.push_str(&format!(
            "\nNo stretch ran leaner than commanded ({}).\n",
            lean_rule(w.options.margin)
        )),
        0 => {}
        k => o.push_str(&format!(
            "\n{k} of {n} ran LEANER THAN COMMANDED ({}): the fuel delivered fell short of what the tables asked for. \
             Before another full-throttle run, look at fuel pressure under load, the fuel filter, the injectors and the \
             air meter's reading.\n",
            lean_rule(w.options.margin)
        )),
    }
    o
}

/// "1 full-throttle stretch", "3 full-throttle stretches".
fn count(n: usize) -> String {
    format!(
        "{n} full-throttle stretch{}",
        if n == 1 { "" } else { "es" }
    )
}

/// The summary as lines for a screen: one for the whole drive, then one a stretch with whether it ran lean (the window
/// colors those). `speed` shows a road speed span from km/h in the units chosen there.
pub fn lines(w: &Summary, speed: &dyn Fn(f64, f64) -> String) -> Vec<(String, bool)> {
    if w.lacking.contains(&NO_TRIGGER) {
        return vec![(
            "No accelerator pedal or throttle position in this recording: full-throttle stretches cannot be found."
                .into(),
            false,
        )];
    }
    if w.stretches.is_empty() {
        return vec![(
            format!(
                "No full-throttle stretch in this drive ({}); {}.{}",
                w.rule(),
                w.reached(),
                w.pedal_advice()
                    .map(|a| format!(" {a}."))
                    .unwrap_or_default()
            ),
            false,
        )];
    }
    let mut out = vec![(
        match w.lean() {
            0 if w.lacking.is_empty() => {
                format!("{}, none leaner than commanded.", count(w.stretches.len()))
            }
            0 => format!(
                "{}; no {} in this recording, so commanded and measured lambda are not compared.",
                count(w.stretches.len()),
                w.lacking.join(" and no ")
            ),
            k => format!(
                "{}, {k} LEANER THAN COMMANDED ({}).",
                count(w.stretches.len()),
                lean_rule(w.options.margin)
            ),
        },
        w.lean() > 0,
    )];
    for (k, s) in w.stretches.iter().enumerate() {
        let mut l = format!(
            "{}. at {:.1} s for {:.1} s ({})",
            k + 1,
            s.start,
            s.seconds,
            rows(s.rows)
        );
        if let Some((a, b)) = s.rpm {
            l.push_str(&format!(", {a:.0} to {b:.0} rpm"));
        }
        if let Some((a, b)) = s.kmh {
            l.push_str(&format!(", {}", speed(a, b)));
        }
        if s.pedal.is_some() || s.throttle.is_some() {
            l.push_str(&format!(", {}", pedal_throttle(s)));
        }
        if let Some((mean, _)) = s.commanded {
            l.push_str(&format!(": commanded {}", lambda(mean)));
        }
        for b in &s.banks {
            l.push_str(&format!("; {} {}", b.name, lambda(b.measured)));
            match b.verdict {
                Verdict::Lean => l.push_str(&format!(
                    " LEAN in {} judged in a row over {:.1} s (leanest {:+.2} at {:.1} s{})",
                    rows(b.lean_rows),
                    b.lean_s,
                    b.leanest.gap(),
                    b.leanest.t,
                    passed_over(b)
                )),
                Verdict::TooFew => l.push_str(" (too few rows to judge)"),
                Verdict::NotLean => {}
            }
        }
        if s.banks.is_empty() && w.lacking.is_empty() {
            l.push_str("; too few rows to judge");
        }
        if s.fuel_cut > 0 {
            l.push_str(&format!("; {} in fuel cut (a limiter)", rows(s.fuel_cut)));
        }
        out.push((l, s.lean()));
    }
    out
}

/// A recording file's full-throttle stretches, in words.
pub fn summarize_file(path: &std::path::Path, options: Options) -> Result<String, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let name = path
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(words(&name, &summarize(&text, options)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drivelog::{csv_header, csv_row};

    const NAMES: [&str; 8] = [
        "Engine speed [rpm]",
        "Vehicle speed [km/h]",
        "Throttle position [%]",
        "Relative throttle position [%]",
        "Accelerator pedal position D [%]",
        "Commanded lambda [λ]",
        "Wide-band lambda (current), bank 1 sensor 1 [λ]",
        "Wide-band lambda (current), bank 2 sensor 1 [λ]",
    ];

    /// One row of a pull, `into` seconds into it: (commanded lambda, bank 1, bank 2).
    type Mixture = (f64, f64, f64);

    /// A made-up drive of 20 s with a row every `dt` seconds (0.5: the two rows a second I record at): a cruise, a
    /// full-throttle pull from `pull.0` to `pull.1` seconds (the pedal at 95 %, the throttle plate at 82 %), and a
    /// cruise after. `mixture` gives the pull's lambdas at a time into it.
    fn drive(dt: f64, pull: (f64, f64), mixture: impl Fn(f64) -> Mixture) -> String {
        let names: Vec<String> = NAMES.iter().map(|n| n.to_string()).collect();
        let mut out = format!("# adapter: made up\n{}\n", csv_header(&names));
        for i in 0..(20.0 / dt) as usize {
            let t = i as f64 * dt;
            let into = t - pull.0;
            let row = if t >= pull.0 && t < pull.1 {
                let (c, b1, b2) = mixture(into);
                [
                    2500.0 + into * 800.0,
                    60.0 + into * 12.0,
                    82.0,
                    95.0,
                    95.0,
                    c,
                    b1,
                    b2,
                ]
            } else {
                [1800.0, 60.0, 18.0, 12.0, 30.0, 1.0, 1.0, 0.99]
            };
            let row: Vec<Option<f64>> = row.iter().map(|v| Some(*v)).collect();
            out.push_str(&csv_row(t, &row));
            out.push('\n');
        }
        out
    }

    fn only(w: &Summary) -> &Stretch {
        assert_eq!(w.stretches.len(), 1, "{w:?}");
        &w.stretches[0]
    }

    /// ICA-270: the command's one-reading dip at an upshift is not the richest it asked for.
    #[test]
    fn a_dip_of_one_reading_is_not_the_richest_command() {
        assert_eq!(held_richest(&[0.85, 0.84, 0.67, 0.84, 0.85]), 0.84);
        assert_eq!(held_richest(&[0.85, 0.80, 0.79, 0.85]), 0.80);
        assert_eq!(held_richest(&[0.82]), 0.82);
    }

    /// ICA-114's done, at two rows a second: a full-throttle stretch is summarized with commanded and measured lambda,
    /// and one whose bank 2 runs leaner than commanded is flagged, with the rows it stands on and where it was leanest.
    #[test]
    fn a_lean_full_throttle_stretch_is_flagged() {
        // bank 1 follows the command; bank 2 leans out from 2 s into the pull to 0.93 against 0.85
        let text = drive(0.5, (5.0, 9.0), |into| {
            (0.85, 0.85, if into >= 2.0 { 0.93 } else { 0.86 })
        });
        let w = summarize(&text, Options::default()).unwrap();
        assert_eq!((w.top_pedal, w.top_throttle), (Some(95.0), Some(82.0)));
        let s = only(&w);
        assert_eq!((s.start, s.seconds, s.rows), (5.0, 4.0, 8));
        assert_eq!(s.rpm, Some((2500.0, 5300.0)));
        assert_eq!(s.kmh, Some((60.0, 102.0)));
        assert_eq!(s.pedal, Some((95.0, 95.0)));
        assert_eq!(s.throttle, Some((82.0, 82.0)));
        // the first two rows (0 and 0.5 s in) are not judged: six rows from 1.0 s, commanded 0.85 throughout
        let (mean, richest) = s.commanded.unwrap();
        assert!((mean - 0.85).abs() < 1e-9 && richest == 0.85);
        assert_eq!(s.fuel_cut, 0);
        let [b1, b2] = s.banks.as_slice() else {
            panic!("{:?}", s.banks)
        };
        assert_eq!(
            (b1.name, b1.rows, b1.verdict),
            ("bank 1", 6, Verdict::NotLean)
        );
        assert!(b1.gap.abs() < 1e-9 && b1.lean_rows == 0 && b1.lean_s == 0.0);
        assert_eq!((b1.lean_passed_over, b2.lean_passed_over), (0, 0));
        assert_eq!((b2.name, b2.rows, b2.verdict), ("bank 2", 6, Verdict::Lean));
        // by hand: 2 rows at 0.86 (1.0 and 1.5 s in) and 4 at 0.93 (2.0 to 3.5 s in): mean 0.9067, 0.0567 over 0.85;
        // the four lean rows are 1.5 s from the first to the last
        assert!((b2.measured - 5.44 / 6.0).abs() < 1e-9, "{}", b2.measured);
        assert!((b2.gap - 0.34 / 6.0).abs() < 1e-9, "{}", b2.gap);
        assert_eq!((b2.lean_rows, b2.lean_s), (4, 1.5));
        assert_eq!(
            (b2.leanest.t, b2.leanest.measured, b2.leanest.commanded),
            (7.0, 0.93, 0.85)
        );
        assert!(s.lean() && w.lean() == 1);
        // as the window lists it: the drive's line, then the stretch, both marked lean
        let mph = |a: f64, b: f64| format!("{:.0} to {:.0} mph", a * 0.621371, b * 0.621371);
        assert_eq!(
            lines(&w, &mph),
            [
                (
                    "1 full-throttle stretch, 1 LEANER THAN COMMANDED (measured lambda 0.03 or more above commanded \
                     in 3 judged rows or more in a row, over 0.5 s or longer)."
                        .to_string(),
                    true
                ),
                (
                    "1. at 5.0 s for 4.0 s (8 rows), 2500 to 5300 rpm, 37 to 63 mph, pedal 95 to 95 %, throttle 82 to \
                     82 %: commanded 0.85 (12.5:1); bank 1 0.85 (12.5:1); bank 2 0.91 (13.3:1) LEAN in 4 rows \
                     judged in a row over 1.5 s (leanest +0.08 at 7.0 s)"
                        .to_string(),
                    true
                ),
            ]
        );
        let said = words("pull.csv", &w);
        assert!(
            said.contains(
                "1 full-throttle stretch (accelerator pedal 90 % or more, or throttle position 70 % or more, for 1 s \
                 or longer)."
            ),
            "{said}"
        );
        assert!(
            said.contains("| 1 | 5.0 s | 4.0 s (8 rows) | 2500 to 5300 rpm | 37 to 63 mph (60 to 102 km/h) | pedal 95 to 95 %, throttle 82 to 82 % | 0.85 (12.5:1), 0.85 (12.5:1) | bank 2 | 0.91 (13.3:1) | +0.057 |"),
            "{said}"
        );
        assert!(
            said.contains("LEAN: 4 rows judged in a row leaner than commanded, over 1.5 s")
                && said.contains("bank 1 | 0.85 (12.5:1) | +0.000 |")
                && said.contains("as commanded or richer")
                && said.contains("1 of 1 ran LEANER THAN COMMANDED")
                && said.contains("E10 is chemically correct near 14.1"),
            "{said}"
        );
    }

    /// At two rows a second, one lean row never flags a stretch, nor do two in a row; three in a row do. The tip-in
    /// (the sensor still at 1.00 in the first rows while the command drops) and a small offset under the margin do
    /// not flag it either.
    #[test]
    fn one_lean_row_is_not_flagged_and_three_in_a_row_are() {
        // bank 1 reads 0.95 against 0.85 in `lean` rows from 2 s into the pull; bank 2 sits 0.02 over throughout
        let pull = |lean: usize| {
            drive(0.5, (5.0, 9.0), move |into| {
                let b1 = if into < 1.0 {
                    1.0
                } else if (2.0..2.0 + lean as f64 * 0.5).contains(&into) {
                    0.95
                } else {
                    0.84
                };
                (0.85, b1, 0.87)
            })
        };
        for (lean, verdict, lean_s) in [
            (1, Verdict::NotLean, 0.0),
            (2, Verdict::NotLean, 0.5),
            (3, Verdict::Lean, 1.0),
        ] {
            let w = summarize(&pull(lean), Options::default()).unwrap();
            let s = only(&w);
            let b1 = &s.banks[0];
            assert_eq!(
                (b1.lean_rows, b1.lean_s, b1.verdict),
                (lean, lean_s, verdict),
                "{lean} lean row(s)"
            );
            assert!((b1.leanest.gap() - 0.10).abs() < 1e-9);
            assert_eq!(s.lean(), lean == 3);
            // the bank 0.02 over the command is under the margin: no lean row at all
            assert!((s.banks[1].gap - 0.02).abs() < 1e-9);
            assert_eq!(
                (s.banks[1].lean_rows, s.banks[1].verdict),
                (0, Verdict::NotLean)
            );
        }
        let said = words(
            "pull.csv",
            &summarize(&pull(1), Options::default()).unwrap(),
        );
        assert!(
            said.contains(
                "not flagged: 1 row judged in a row leaner than commanded at most (it takes 3)"
            ) && said.contains("No stretch ran leaner than commanded")
                && !said.contains("LEAN:"),
            "{said}"
        );
        // the three lean rows broken by one row at the command are two runs, of two and one: not flagged
        let broken = drive(0.5, (5.0, 9.0), |into| {
            let b1 = if [2.0, 2.5, 3.5].contains(&into) {
                0.95
            } else {
                0.84
            };
            (0.85, b1, 0.85)
        });
        let w = summarize(&broken, Options::default()).unwrap();
        assert_eq!(
            (only(&w).banks[0].lean_rows, only(&w).banks[0].verdict),
            (2, Verdict::NotLean)
        );
        // a tighter margin (--margin 0.02) flags the bank that sits 0.02 over in every judged row
        let tight = summarize(
            &pull(1),
            Options {
                margin: 0.02,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(only(&tight).banks[1].verdict, Verdict::Lean);
        assert_eq!(only(&tight).banks[1].lean_rows, 6);
        // the same rules at four rows a second: three lean rows are 0.5 s from first to last (flagged), two are not
        for (lean, verdict) in [(2, Verdict::NotLean), (3, Verdict::Lean)] {
            let fast = drive(0.25, (5.0, 9.0), move |into| {
                let b1 = if (2.0..2.0 + lean as f64 * 0.25).contains(&into) {
                    0.95
                } else {
                    0.84
                };
                (0.85, b1, 0.85)
            });
            let w = summarize(&fast, Options::default()).unwrap();
            assert_eq!(
                only(&w).banks[0].verdict,
                verdict,
                "{lean} rows at 4 a second"
            );
        }
    }

    /// A stretch too short to hold three judged rows says so and is never called lean, however lean its rows read.
    #[test]
    fn a_short_stretch_has_too_few_rows_to_judge() {
        // 2 s at two rows a second: four rows, two judged, both far leaner than commanded
        let text = drive(0.5, (5.0, 7.0), |_| (0.85, 1.05, 1.05));
        let w = summarize(&text, Options::default()).unwrap();
        let s = only(&w);
        assert_eq!((s.rows, s.seconds), (4, 2.0));
        assert_eq!(
            (s.banks[0].rows, s.banks[0].lean_rows, s.banks[0].verdict),
            (2, 2, Verdict::TooFew)
        );
        assert!(!s.lean() && w.lean() == 0);
        let said = words("short.csv", &w);
        assert!(
            said.contains("too few rows to judge (2 rows; it takes 3)") && !said.contains("LEAN:"),
            "{said}"
        );
        assert!(lines(&w, &|_, _| String::new())[1]
            .0
            .contains("(too few rows to judge)"));
        // 1 s: two rows, none judged
        let text = drive(0.5, (5.0, 6.0), |_| (0.85, 1.05, 1.05));
        let w = summarize(&text, Options::default()).unwrap();
        assert!(only(&w).banks.is_empty());
        assert!(words("short.csv", &w).contains("too few rows to judge (none after"));
    }

    /// A drive without a full-throttle stretch says so, with how far the pedal and the throttle went; a blip shorter
    /// than a second is not a stretch; a recording with neither column says that instead.
    #[test]
    fn a_drive_without_full_throttle_says_so() {
        let text = drive(0.5, (100.0, 100.0), |_| (1.0, 1.0, 1.0));
        let w = summarize(&text, Options::default()).unwrap();
        assert!(w.stretches.is_empty());
        let none = "No full-throttle stretch in this drive (accelerator pedal 90 % or more, or throttle position 70 % or \
                    more, for 1 s or longer); the pedal reached 30 % and the throttle 18 % at most.";
        assert_eq!(
            lines(&w, &|_, _| String::new()),
            [(none.to_string(), false)]
        );
        assert_eq!(
            words("cruise.csv", &w),
            format!("# Full throttle in cruise.csv\n\n{none}\n")
        );
        // one row at full throttle (half a second) is not a stretch
        let blip = drive(0.5, (5.0, 5.5), |_| (0.85, 0.85, 0.85));
        assert!(summarize(&blip, Options::default())
            .unwrap()
            .stretches
            .is_empty());
        // the relative throttle (95 %) is not the throttle position, and without a pedal column that is said
        let no_pedal = text.replace("\"Accelerator pedal position D [%]\"", "\"Something [%]\"");
        let w = summarize(&no_pedal, Options::default()).unwrap();
        assert!(!w.has_pedal && w.stretches.is_empty());
        assert!(
            words("x.csv", &w).contains(
                "(throttle position 70 % or more for 1 s or longer; this recording has no accelerator pedal column, so \
                 the throttle alone is looked at); the throttle reached 18 % at most."
            ),
            "{}",
            words("x.csv", &w)
        );
        let neither = no_pedal.replace("\"Throttle position [%]\"", "\"Something else [%]\"");
        let w = summarize(&neither, Options::default()).unwrap();
        assert_eq!(w.lacking, [NO_TRIGGER]);
        assert!(words("x.csv", &w).contains("no accelerator pedal or throttle position column"));
    }

    /// Full throttle is the pedal on the floor even when the engine computer holds the throttle plate short of wide
    /// open, and the plate wide open even when the pedal's sensor reads under 90 % there; the stretch says both.
    #[test]
    fn the_pedal_or_the_throttle_plate_finds_a_stretch() {
        let text = drive(0.5, (5.0, 9.0), |_| (0.85, 0.85, 0.85));
        // the plate held at 55 % with the pedal at 95 %
        let held = text.replace(",82.00,95.00,95.00,", ",55.00,95.00,95.00,");
        let w = summarize(&held, Options::default()).unwrap();
        let s = only(&w);
        assert_eq!(
            (s.pedal, s.throttle),
            (Some((95.0, 95.0)), Some((55.0, 55.0)))
        );
        assert!(
            words("held.csv", &w).contains("| pedal 95 to 95 %, throttle 55 to 55 % |"),
            "{}",
            words("held.csv", &w)
        );
        // a pedal sensor that reads 80 % on the floor, the plate at 82 %
        let low_pedal = text.replace(",82.00,95.00,95.00,", ",82.00,95.00,80.00,");
        let w = summarize(&low_pedal, Options::default()).unwrap();
        assert_eq!(only(&w).pedal, Some((80.0, 80.0)));
        // neither reaches its bar: no stretch, and both are said, so the bar can be set (--pedal 75)
        let both_low = text.replace(",82.00,95.00,95.00,", ",55.00,95.00,80.00,");
        let w = summarize(&both_low, Options::default()).unwrap();
        assert!(w.stretches.is_empty());
        assert!(
            words("low.csv", &w).contains("the pedal reached 80 % and the throttle 55 % at most"),
            "{}",
            words("low.csv", &w)
        );
        let w = summarize(
            &both_low,
            Options {
                pedal: 75.0,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(only(&w).rows, 8);
    }

    /// The limiter cutting fuel mid-pull, at two rows a second: the engine computer reports lambda 0.48 while the
    /// injectors are off and the sensor climbs through 1.10 to 1.70 and comes back through 1.30 and 0.95. The cut rows
    /// are counted apart by either sign, the rows a second either side are not judged, the commanded mean and richest
    /// do not take the 0.48, and nothing is called lean.
    #[test]
    fn a_limiter_cut_mid_pull_is_not_lean() {
        let text = drive(0.5, (5.0, 11.0), |into| {
            // the row of the pull, two a second
            let row = (into * 2.0).round() as i32;
            let commanded = if [6, 7].contains(&row) { 0.48 } else { 0.85 };
            let sensor = match row {
                6 => 1.10,
                7 => 1.70,
                8 => 1.30,
                9 => 0.95,
                _ => 0.85,
            };
            (commanded, sensor, sensor)
        });
        let w = summarize(&text, Options::default()).unwrap();
        let s = only(&w);
        assert_eq!(s.rows, 12);
        // 3.0 s in by the command alone (the sensor still at 1.10), 3.5 s in by both
        assert_eq!(s.fuel_cut, 2);
        // judged: 1.0 and 1.5 s in, then 5.0 and 5.5 s in; 2.0 to 4.5 s in are within a second of the cut
        let (mean, richest) = s.commanded.unwrap();
        assert!(
            (mean - 0.85).abs() < 1e-9 && richest == 0.85,
            "{mean} {richest}"
        );
        for b in &s.banks {
            assert_eq!(
                (b.rows, b.lean_rows, b.verdict),
                (4, 0, Verdict::NotLean),
                "{b:?}"
            );
            assert!(b.gap.abs() < 1e-9 && b.leanest.gap().abs() < 1e-9);
        }
        assert!(!s.lean());
        let said = words("limiter.csv", &w);
        assert!(
            said.contains(
                "Fuel cut: 2 rows with commanded lambda under 0.6 or a sensor at lambda 1.5 or more (the rev or speed \
                 limiter: only air passes), left out above with the rows 1 s either side of them; that is not a lean \
                 mixture."
            ) && said.contains("No stretch ran leaner than commanded"),
            "{said}"
        );
        // a bank lean before the cut and after it is lean: the rows left out around the cut do not break the run of
        // judged rows (1.0 and 1.5 s in, then 5.0 and 5.5 s in: four in a row, 4.5 s from the first to the last)
        let lean = drive(0.5, (5.0, 11.0), |into| {
            let row = (into * 2.0).round() as i32;
            let commanded = if [6, 7].contains(&row) { 0.48 } else { 0.85 };
            let sensor = match row {
                6 => 1.10,
                7 => 1.70,
                8 => 1.30,
                _ => 0.93,
            };
            (commanded, sensor, 0.85)
        });
        let w = summarize(&lean, Options::default()).unwrap();
        let b = &only(&w).banks;
        assert_eq!(
            (b[0].rows, b[0].lean_rows, b[0].lean_s, b[0].verdict),
            (4, 4, 4.5, Verdict::Lean)
        );
        assert_eq!((b[1].lean_rows, b[1].verdict), (0, Verdict::NotLean));
        // and the verdict says the run spans the cut: the six rows 2.0 to 4.5 s in were left out between its rows
        assert_eq!((b[0].lean_passed_over, b[1].lean_passed_over), (6, 0));
        let said = words("limiter.csv", &w);
        assert!(
            said.contains(
                "LEAN: 4 rows judged in a row leaner than commanded, over 4.5 s; 6 rows around a fuel cut between \
                 them left out, not judged |"
            ),
            "{said}"
        );
        assert!(
            lines(&w, &|_, _| String::new())[1]
                .0
                .contains("; 6 rows around a fuel cut between them left out, not judged)"),
            "the window's line says it too"
        );
        // a recording without commanded lambda lists the stretch and says it cannot compare
        let bare = text.replace("\"Commanded lambda [λ]\"", "\"Something else [λ]\"");
        let w = summarize(&bare, Options::default()).unwrap();
        assert_eq!(w.lacking, ["commanded lambda"]);
        let s = only(&w);
        // the sensor's own sign still counts the cut row
        assert_eq!(s.fuel_cut, 1);
        assert!(s.banks.is_empty() && s.commanded.is_none());
        let said = words("bare.csv", &w);
        assert!(
            said.contains("no commanded lambda column") && said.contains("not compared"),
            "{said}"
        );
        // a recording that stalls mid-pull (rows 3 s apart) is two stretches, not one long one
        let stalled: String = text
            .lines()
            .filter(|l| !(l.starts_with("7.") || l.starts_with("8.") || l.starts_with("9.")))
            .map(|l| format!("{l}\n"))
            .collect();
        let w = summarize(&stalled, Options::default()).unwrap();
        assert_eq!(
            w.stretches.iter().map(|s| s.start).collect::<Vec<_>>(),
            [5.0, 10.0]
        );
    }
}
