//! A table-level preview of an edit on a recorded drive (ICA-150): the drive's operating points run through a map as
//! the stock image has it and as the edited image has it, with what looks risky flagged. This is a TABLE-LEVEL
//! PREVIEW, NOT AN ENGINE SIMULATION: nothing here knows what an edit does to combustion, airflow or the engine
//! computer's other tables; it only says where the drive went on the map, what the edit changes there, and where the
//! drive gives no evidence about a changed cell. Offline: only a recording and two tables already read are worked on;
//! nothing is sent to a vehicle.
//!
//! The recording's columns are mapped to the axes explicitly (`x`, `y`: a name each, with the unit in brackets at the
//! end of the column's name) and their units are checked against the definition's axis units: a mismatch is refused,
//! never converted quietly.

use super::onmap::{self, On, Outside, Pick};
use super::{LeftOut, Series, Value};
use icarus_core::table::{Ends, Map, Side};

/// An edited cell whose change is over this share of the stock table's range (largest minus smallest value).
pub const LARGE_CHANGE: f64 = 0.10;
/// A step between neighboring cells that the edit made bigger by over this share of the edited table's range: the
/// edit made a cliff.
pub const JUMP: f64 = 0.15;
/// Engine load (percent) at or over which a reading is "high load".
pub const HIGH_LOAD: f64 = 80.0;
/// A knock correction reading over this size (degrees, either way) counts as the engine correcting for knock.
pub const KNOCK_DEGREES: f64 = 0.05;

/// One cell of the map, as (row, column) from 0.
pub type At = (usize, usize);

/// What a limiter (a value in rpm, say) was and is: stock and edited.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limiter {
    pub stock: f64,
    pub edited: f64,
}

/// Why an edited cell is backed by readings that say little about it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    OpenLoop,
    Knock,
    HighLoad,
}

impl Why {
    pub fn words(self) -> &'static str {
        match self {
            Why::OpenLoop => "open-loop",
            Why::Knock => "knock-correction",
            Why::HighLoad => "high-load",
        }
    }
}

/// Something the preview flags.
#[derive(Clone, Debug, PartialEq)]
pub enum Flag {
    /// An edited cell no logged point was nearest to: this drive never tested it.
    Unvisited { at: At, stock: f64, edited: f64 },
    /// Logged points past an end of an axis: the engine computer holds the edge value there. `axis` is "x" or "y".
    OutsideAxes {
        axis: &'static str,
        before: usize,
        after: usize,
    },
    /// An edited cell changed by more than `LARGE_CHANGE` of the stock table's range.
    LargeChange {
        at: At,
        stock: f64,
        edited: f64,
        share: f64,
    },
    /// A step between two neighboring edited cells that the edit made far bigger.
    Jump {
        from: At,
        to: At,
        stock_step: f64,
        edited_step: f64,
    },
    /// The limiter raised past the highest engine speed in the drive.
    LimiterPastLog { stock: f64, edited: f64, top: f64 },
    /// An edited cell whose logged points include open-loop, knock-correction or high-load ones.
    Backing {
        at: At,
        why: Why,
        points: usize,
        of: usize,
    },
}

/// The preview of one map over one recording.
#[derive(Clone, Debug, PartialEq)]
pub struct Preview {
    /// hits[row][column]: logged points nearest each cell (points past an axis' end are held in the edge cell).
    pub hits: Vec<Vec<usize>>,
    /// Points counted on the map, those among them past an end of an axis, those with no reading of an axis, and
    /// those left out because the engine was not running.
    pub counted: usize,
    pub outside: usize,
    pub missing: usize,
    pub stopped: usize,
    /// The highest engine speed in the drive's counted rows, when an engine speed column was found.
    pub top_rpm: Option<f64>,
    pub flags: Vec<Flag>,
    /// What could not be checked, in words (a column the recording does not have).
    pub unchecked: Vec<String>,
}

/// The columns and the numbers a preview is asked for.
#[derive(Clone, Copy, Debug, Default)]
pub struct Ask<'a> {
    pub x: Option<&'a str>,
    pub y: Option<&'a str>,
    pub limiter: Option<Limiter>,
    /// The unit the definition gives the limiter's value (empty: none given, so it is not checked).
    pub limiter_unit: &'a str,
}

/// The unit in brackets at the end of a column's name, lowercase with spaces at the ends removed; None without one.
pub fn column_unit(name: &str) -> Option<String> {
    let inner = name.trim().strip_suffix(']')?;
    let u = inner[inner.rfind('[')? + 1..].trim().to_lowercase();
    (!u.is_empty()).then_some(u)
}

/// A unit written in lowercase with a few common spellings of the same unit folded together (`rev/min` and `RPM`, `°F`
/// and `degF`, `percent` and `%`), so a legitimate definition is not refused for how it spells a unit. Anything else is
/// compared as written.
pub fn norm_unit(u: &str) -> String {
    let u = u.trim().to_lowercase();
    match u.as_str() {
        "rpm" | "rev/min" | "r/min" | "1/min" | "revs/min" => "rpm",
        "%" | "percent" | "pct" => "%",
        "°" | "deg" | "degree" | "degrees" => "deg",
        "°f" | "degf" | "deg f" | "degrees f" | "f" => "f",
        "°c" | "degc" | "deg c" | "degrees c" | "c" => "c",
        "km/h" | "kph" | "kmh" | "kmph" => "km/h",
        "mph" | "mi/h" => "mph",
        _ => return u,
    }
    .to_string()
}

/// Whether a column's unit and an axis's agree: either side giving none is not a disagreement here (the preview says so
/// in `unchecked`; see `unit_known`).
pub fn units_agree(column: &str, axis: &str) -> bool {
    let a = norm_unit(axis);
    match column_unit(column) {
        Some(c) if !a.is_empty() => norm_unit(&c) == a,
        _ => true,
    }
}

/// Whether both a column and an axis name a unit, so that `units_agree` actually compared something.
pub fn unit_known(column: &str, axis: &str) -> bool {
    column_unit(column).is_some() && !axis.trim().is_empty()
}

/// The column for a quantity: the one whose name is exactly the word (before any unit in brackets), else the first whose
/// name contains it; a column whose unit is none of `units` (normalized) is passed over, so `Engine speed target [rpm]`
/// never stands in for `Engine speed [rpm]` and `Knock sensor [V]` is not a correction in degrees.
fn pick(s: &Series, word: &str, units: &[&str]) -> Option<usize> {
    let ok = |i: usize| match column_unit(&s.names[i]) {
        Some(u) => units.is_empty() || units.contains(&norm_unit(&u).as_str()),
        None => true,
    };
    let lower: Vec<String> = s.names.iter().map(|n| n.to_lowercase()).collect();
    let has: Vec<usize> = (0..lower.len())
        .filter(|i| lower[*i].contains(word) && ok(*i))
        .collect();
    has.iter()
        .copied()
        .find(|i| lower[*i].split(" [").next().unwrap_or("").trim() == word)
        .or_else(|| has.first().copied())
}

fn span(m: &Map) -> f64 {
    let mut lo = f64::MAX;
    let mut hi = f64::MIN;
    for r in 0..m.y().len() {
        for c in 0..m.x().len() {
            let v = m.value(r, c);
            lo = lo.min(v);
            hi = hi.max(v);
        }
    }
    (hi - lo).max(0.0)
}

/// Runs the drive through `stock` and `edited` (the same axes) and flags. `x_units` and `y_units` are the
/// definition's axis units, checked against the mapped columns' own.
#[allow(clippy::needless_range_loop)]
pub fn preview(
    s: &Series,
    stock: &Map,
    edited: &Map,
    x_units: &str,
    y_units: &str,
    ask: &Ask,
) -> Result<Preview, String> {
    if stock.x() != edited.x() || stock.y() != edited.y() {
        return Err("the stock and the edited table have different axes: the preview needs the same map in both".into());
    }
    let side = |given: Option<&str>, n: usize, which: &str, flag: &str| {
        match given {
        Some(_) if n == 1 => Err(format!(
            "the map has one {which}: there is no axis there to map a column to (leave {flag} out)"
        )),
        Some(name) => onmap::column(s, name).map(Some),
        None if n == 1 => Ok(None),
        None => Err(format!(
            "the map has {n} {which}s: map a column of the recording to them with --map {flag}=COLUMN"
        )),
    }
    };
    let x = side(ask.x, stock.x().len(), "column", "x")?;
    let y = side(ask.y, stock.y().len(), "row", "y")?;
    for (col, units, which) in [(x, x_units, "x"), (y, y_units, "y")] {
        if let Some(c) = col {
            if !units_agree(&s.names[c], units) {
                return Err(format!(
                    "the {which} axis is in {units:?} but the column \"{}\" is in {:?}: map a column in the axis's unit \
                     (nothing is converted quietly)",
                    s.names[c],
                    column_unit(&s.names[c]).unwrap_or_default()
                ));
            }
        }
    }
    let left = LeftOut::of(s);
    let rpm_col = pick(s, "engine speed", &["rpm"]);
    let load_col = pick(s, "engine load", &["%"]);
    let knock_col = pick(s, "knock", &["deg"]);
    let loop_col = pick(s, "fuel system", &[]);
    let mut unchecked = Vec::new();
    for (col, units, which) in [(x, x_units, "x"), (y, y_units, "y")] {
        if let Some(c) = col {
            if !unit_known(&s.names[c], units) {
                unchecked.push(format!(
                    "not checked: the unit of the {which} column \"{}\" against the axis's ({})",
                    s.names[c],
                    if column_unit(&s.names[c]).is_none() {
                        "the column's name gives no unit in brackets"
                    } else {
                        "the definition gives the axis no unit"
                    }
                ));
            }
        }
    }
    for (c, what) in [
        (load_col, "high-load points (no engine load column)"),
        (knock_col, "knock-correction points (no knock column)"),
        (loop_col, "open-loop points (no fuel system status column)"),
    ] {
        match c {
            None => unchecked.push(format!("not checked: {what}")),
            Some(c) if s.cols[c].iter().all(Option::is_none) => unchecked.push(format!(
                "not checked: {what}: the column \"{}\" has no readings",
                s.names[c]
            )),
            _ => {}
        }
    }
    let num = |c: Option<usize>, i: usize| s.cols.get(c?)?.get(i).copied().flatten();
    let open = |i: usize| num(loop_col, i).map(|v| f64::from(matches!(v as i64, 1 | 4 | 8)));
    let knock = |i: usize| num(knock_col, i).map(|v| f64::from(v.abs() > KNOCK_DEGREES));
    let high = |i: usize| num(load_col, i).map(|v| f64::from(v >= HIGH_LOAD));
    let values: [Value; 3] = [&open, &knock, &high];
    let on = |col: Option<usize>, at| {
        col.map(|col| On {
            col,
            at,
            pick: Pick::Nearest,
        })
    };
    let b = onmap::bin(
        s,
        on(x, stock.x()),
        on(y, stock.y()),
        |i| !left.stopped[i],
        &values,
        Outside::Edge,
    );
    // how many points are past each axis' end, by which end
    let mut ends = [(0usize, 0usize); 2];
    let given: Vec<usize> = [x, y].into_iter().flatten().collect();
    for (k, (col, m)) in [(x, stock.x()), (y, stock.y())].into_iter().enumerate() {
        let Some(c) = col else { continue };
        // only the rows `bin` counted: a row with no reading of the other axis is `missing`, not on the map
        for i in (0..s.t.len())
            .filter(|i| !left.stopped[*i] && given.iter().all(|g| num(Some(*g), *i).is_some()))
        {
            if let Some(p) = num(Some(c), i).and_then(|v| m.place(v, Ends::Clamp)) {
                match p.side {
                    Side::Before => ends[k].0 += 1,
                    Side::After => ends[k].1 += 1,
                    Side::Within => {}
                }
            }
        }
    }
    let mut flags = Vec::new();
    for (k, name) in ["x", "y"].into_iter().enumerate() {
        if ends[k] != (0, 0) {
            flags.push(Flag::OutsideAxes {
                axis: name,
                before: ends[k].0,
                after: ends[k].1,
            });
        }
    }
    let (s_span, e_span) = (span(stock), span(edited));
    let (rows, cols) = (stock.y().len(), stock.x().len());
    let mut jumps = 0usize;
    let changed = |r: usize, c: usize| stock.value(r, c) != edited.value(r, c);
    for r in 0..rows {
        for c in 0..cols {
            if !changed(r, c) {
                continue;
            }
            let (a, e) = (stock.value(r, c), edited.value(r, c));
            let cell = &b.cells[r][c];
            if cell.rows == 0 {
                flags.push(Flag::Unvisited {
                    at: (r, c),
                    stock: a,
                    edited: e,
                });
            }
            if s_span > 0.0 && (e - a).abs() / s_span > LARGE_CHANGE {
                flags.push(Flag::LargeChange {
                    at: (r, c),
                    stock: a,
                    edited: e,
                    share: (e - a) / s_span,
                });
            }
            for (k, why) in [Why::OpenLoop, Why::Knock, Why::HighLoad]
                .into_iter()
                .enumerate()
            {
                let points = (cell.mean(k).unwrap_or(0.0) * cell.count(k) as f64).round() as usize;
                if points > 0 {
                    flags.push(Flag::Backing {
                        at: (r, c),
                        why,
                        points,
                        of: cell.rows,
                    });
                }
            }
            // each step to a neighbor of an edited cell, once
            for (r2, c2) in [(r, c + 1), (r + 1, c)] {
                if r2 < rows && c2 < cols {
                    jump(
                        &mut flags,
                        &mut jumps,
                        stock,
                        edited,
                        (r, c),
                        (r2, c2),
                        e_span,
                    );
                }
            }
            for (r2, c2) in [(r.wrapping_sub(1), c), (r, c.wrapping_sub(1))] {
                if r2 < rows && c2 < cols && !changed(r2, c2) {
                    jump(
                        &mut flags,
                        &mut jumps,
                        stock,
                        edited,
                        (r2, c2),
                        (r, c),
                        e_span,
                    );
                }
            }
        }
    }
    if jumps > MAX_JUMPS {
        unchecked.push(format!(
            "only the first {MAX_JUMPS} of {jumps} jumps between neighbors are listed"
        ));
    }
    let top_rpm = (0..s.t.len())
        .filter(|i| !left.stopped[*i])
        .filter_map(|i| num(rpm_col, i))
        .fold(None, |m: Option<f64>, v| Some(m.map_or(v, |m| m.max(v))));
    if let Some(l) = ask.limiter {
        let rpm_unit = rpm_col.and_then(|c| column_unit(&s.names[c]));
        let bad_unit = (!ask.limiter_unit.trim().is_empty()
            && norm_unit(ask.limiter_unit) != "rpm")
            || rpm_unit.is_some_and(|u| norm_unit(&u) != "rpm");
        match top_rpm {
            _ if bad_unit && l.edited > l.stock => unchecked.push(format!(
                "not checked: the limiter against the drive (its unit is {:?}, not rpm like the engine speed column)",
                ask.limiter_unit
            )),
            Some(top) if l.edited > l.stock && l.edited > top => {
                flags.push(Flag::LimiterPastLog {
                    stock: l.stock,
                    edited: l.edited,
                    top,
                });
            }
            None if l.edited > l.stock => unchecked
                .push("not checked: the limiter against the drive (no engine speed column)".into()),
            _ => {}
        }
    }
    Ok(Preview {
        hits: b
            .cells
            .iter()
            .map(|r| r.iter().map(|c| c.rows).collect())
            .collect(),
        counted: b.binned,
        outside: b.outside,
        missing: b.missing,
        stopped: b.turned_away,
        top_rpm,
        flags,
        unchecked,
    })
}

/// Jump flags listed at most this many (a big table edited everywhere would otherwise list tens of thousands).
pub const MAX_JUMPS: usize = 200;

/// Each pair of neighbors is offered here once (by the edited cell's forward steps and its unedited backward ones).
fn jump(
    flags: &mut Vec<Flag>,
    jumps: &mut usize,
    stock: &Map,
    edited: &Map,
    a: At,
    b: At,
    e_span: f64,
) {
    let es = (edited.value(b.0, b.1) - edited.value(a.0, a.1)).abs();
    let ss = (stock.value(b.0, b.1) - stock.value(a.0, a.1)).abs();
    let f = Flag::Jump {
        from: a,
        to: b,
        stock_step: ss,
        edited_step: es,
    };
    if e_span > 0.0 && (es - ss) / e_span > JUMP {
        *jumps += 1;
        if *jumps <= MAX_JUMPS {
            flags.push(f);
        }
    }
}

impl Flag {
    /// The cells a flag is about (none for one about the axes or the limiter).
    pub fn cells(&self) -> Vec<At> {
        match self {
            Flag::Unvisited { at, .. }
            | Flag::LargeChange { at, .. }
            | Flag::Backing { at, .. } => vec![*at],
            Flag::Jump { from, to, .. } => vec![*from, *to],
            Flag::OutsideAxes { .. } | Flag::LimiterPastLog { .. } => vec![],
        }
    }
}

/// One flag in a sentence; `x` and `y` are the axes as the definition shows them.
pub fn flag_words(f: &Flag, x: &[String], y: &[String]) -> String {
    let cell = |(r, c): At| {
        let l = |v: &[String], i: usize| v.get(i).cloned().unwrap_or_default();
        format!("row {} / column {}", l(y, r), l(x, c))
    };
    match f {
            Flag::Unvisited { at, stock, edited } => format!(
                "Never visited: {} was {stock:.2}, now {edited:.2}; no point of this drive was nearest it.",
                cell(*at)
            ),
            Flag::OutsideAxes {
                axis,
                before,
                after,
            } => format!(
                "Outside the axes: {before} points before and {after} after the {axis} axis; the table holds its \
                 edge value there, so an edit in the edge cells reaches them."
            ),
            Flag::LargeChange {
                at,
                stock,
                edited,
                share,
            } => format!(
                "Large change: {} {stock:.2} to {edited:.2} ({:+.0} % of the table's range).",
                cell(*at),
                share * 100.0
            ),
            Flag::Jump {
                from,
                to,
                stock_step,
                edited_step,
            } => format!(
                "Jump between neighbors: {} to {} steps by {edited_step:.2} now (was {stock_step:.2}).",
                cell(*from),
                cell(*to)
            ),
            Flag::LimiterPastLog { stock, edited, top } => format!(
                "Limiter raised from {stock:.0} to {edited:.0}, past the highest engine speed logged ({top:.0}): \
                 nothing in this drive shows the engine there."
            ),
            Flag::Backing {
                at,
                why,
                points,
                of,
            } => format!(
                "Weak evidence: {points} of the {of} points nearest {} were {}, so the drive says little about the \
                 edit there.",
                cell(*at),
                why.words()
            ),
        }
}

/// The preview in words and tables (Markdown). `x` and `y` are the axes as the definition shows them; `mapped` the
/// columns on them and `units` the axes' units.
pub fn words(
    name: &str,
    title: &str,
    p: &Preview,
    x: &[String],
    y: &[String],
    mapped: [&str; 2],
    units: [&str; 2],
) -> String {
    let mut o = format!(
        "# {name} through \"{title}\"\n\nTable-level preview, not an engine simulation: the drive's points are run \
         through the stock and the edited table and nothing else. It says where the drive went and what the edit \
         changes there; it does not say what the engine does with it.\n\n"
    );
    for (which, m, u) in [
        ("Columns", mapped[0], units[0]),
        ("Rows", mapped[1], units[1]),
    ] {
        if !m.is_empty() {
            o.push_str(&format!(
                "{which}: the recording's \"{m}\" on the axis in {}. ",
                if u.is_empty() {
                    "no unit the definition gives"
                } else {
                    u
                }
            ));
        }
    }
    o.push_str(&format!(
        "\n\n{} points on the map ({} of them past an end of an axis, held in the edge cell), {} with no reading of an \
         axis, {} left out with the engine not running.\n",
        p.counted, p.outside, p.missing, p.stopped
    ));
    o.push_str("\n## Points in each cell\n\n|  |");
    for l in x {
        o.push_str(&format!(" {l} |"));
    }
    o.push_str(&format!("\n|---|{}\n", "---:|".repeat(x.len())));
    for (r, row) in p.hits.iter().enumerate() {
        o.push_str(&format!("| {} |", y.get(r).cloned().unwrap_or_default()));
        for n in row {
            o.push_str(&format!(" {n} |"));
        }
        o.push('\n');
    }
    o.push_str("\n## Flags\n\n");
    if p.flags.is_empty() {
        o.push_str("None.\n");
    }
    for f in &p.flags {
        o.push_str(&format!("- {}\n", flag_words(f, x, y)));
    }
    for u in &p.unchecked {
        o.push_str(&format!("- {u}\n"));
    }
    o
}

#[cfg(test)]
#[path = "preview_tests.rs"]
mod tests;
