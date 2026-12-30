//! Editing many cells of a table at once (ICA-137): a value set, added or multiplied over a rectangle of cells, the
//! cells between two ends interpolated, a rectangle smoothed, and a table (or part of one) copied and pasted as
//! tab-separated text with its axes. Each cell is written through `Definition::set` or `step`, so the definition's
//! limits and ICA-199's refusals hold for every cell; the whole operation is refused, nothing written, when any one
//! cell is.

use crate::def::{fmt_num, Axis, Data, DefError, Definition, Element, Kind, Table, CHECKS_DONE};
use crate::rom::Rom;

/// A rectangle of a table's cells, both corners included; rows and columns from 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Block {
    pub top: usize,
    pub left: usize,
    pub bottom: usize,
    pub right: usize,
}

impl Block {
    /// The rectangle with corners `a` and `b` (row, column), in either order.
    pub fn new(a: (usize, usize), b: (usize, usize)) -> Block {
        Block {
            top: a.0.min(b.0),
            left: a.1.min(b.1),
            bottom: a.0.max(b.0),
            right: a.1.max(b.1),
        }
    }

    /// Every cell of `d`.
    pub fn whole(d: &Data) -> Block {
        Block::new((0, 0), (d.rows.saturating_sub(1), d.cols.saturating_sub(1)))
    }

    pub fn rows(&self) -> usize {
        self.bottom - self.top + 1
    }

    pub fn cols(&self) -> usize {
        self.right - self.left + 1
    }

    pub fn contains(&self, (r, c): (usize, usize)) -> bool {
        (self.top..=self.bottom).contains(&r) && (self.left..=self.right).contains(&c)
    }

    /// Its cells, row by row.
    fn cells(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        (self.top..=self.bottom).flat_map(move |r| (self.left..=self.right).map(move |c| (r, c)))
    }
}

/// Which way cells are interpolated between the ones kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    /// Along each row: its first and last chosen cells kept.
    Horizontal,
    /// Along each column: its first and last chosen cells kept.
    Vertical,
    /// Across the rectangle: its four corners kept.
    Plane,
}

/// What is done to every cell of a block.
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// Each cell to this value (real units).
    Set(f64),
    /// Each cell's stored number moved this many steps (`Definition::step`).
    Step(i64),
    /// This added to each cell's value.
    Add(f64),
    /// Each cell's value multiplied by this percentage (110: a tenth more).
    Scale(f64),
    Interpolate(Line),
    Smooth,
    /// These values, rows x columns the size of the block (a paste).
    Values(Vec<Vec<f64>>),
}

impl Op {
    /// The operation in a few words, for the edit history and the command's output.
    pub fn describe(&self, d: &Data) -> String {
        let unit = if d.units.is_empty() {
            String::new()
        } else {
            format!(" {}", d.units)
        };
        match self {
            Op::Set(v) => format!("set to {}{unit}", fmt_num(*v, d.decimals)),
            Op::Step(n) if *n >= 0 => format!("up {n} step(s)"),
            Op::Step(n) => format!("down {} step(s)", n.unsigned_abs()),
            Op::Add(v) => format!("add {}{unit}", fmt_num(*v, d.decimals)),
            Op::Scale(p) => format!("scale by {p} %"),
            Op::Interpolate(Line::Horizontal) => "interpolate horizontally".into(),
            Op::Interpolate(Line::Vertical) => "interpolate vertically".into(),
            Op::Interpolate(Line::Plane) => "interpolate the plane".into(),
            Op::Smooth => "smooth".into(),
            Op::Values(_) => "paste".into(),
        }
    }
}

/// A cell an operation changed: where, and its value before and after (real units, as stored).
#[derive(Clone, Debug, PartialEq)]
pub struct CellChange {
    pub row: usize,
    pub col: usize,
    pub old: f64,
    pub new: f64,
}

/// What one cell gets: a value (through `set`) or a number of steps (through `step`).
enum Target {
    Value(f64),
    Steps(i64),
}

/// Each cell (row, column) of an operation and what it gets.
type Targets = Vec<((usize, usize), Target)>;

impl Definition {
    /// Does `op` to the cells of `block` in element `e` (a table, or a single value as a block of one cell); returns
    /// the cells that changed. Every cell goes through `set` or `step` (the definition's limits, ICA-199's refusals, the
    /// nearest storable value, and a value no cell of its type can store refused, not held at its end). When any cell is
    /// refused, every cell written before it is put back: nothing is changed.
    pub fn edit_cells(
        &self,
        rom: &mut Rom,
        e: &Element,
        block: Block,
        op: &Op,
    ) -> Result<Vec<CellChange>, DefError> {
        self.edit_cells_with_checks(rom, e, block, op, CHECKS_DONE)
    }

    /// `edit_cells` with `done` as the checks done.
    pub(crate) fn edit_cells_with_checks(
        &self,
        rom: &mut Rom,
        e: &Element,
        block: Block,
        op: &Op,
        done: &[&str],
    ) -> Result<Vec<CellChange>, DefError> {
        let (d, table) = match &e.kind {
            Kind::Table(t) => (&t.z, Some(t)),
            Kind::Constant(d) => (d, None),
            Kind::Flag(_) => {
                return Err(DefError::Bad(format!(
                    "\"{}\" is a switch: it is turned on or off, not edited by cells",
                    e.title
                )))
            }
        };
        if block.bottom >= d.rows || block.right >= d.cols {
            return Err(DefError::Bad(format!(
                "rows {}-{}, columns {}-{} are outside \"{}\" ({} rows, {} columns, from 0)",
                block.top, block.bottom, block.left, block.right, e.title, d.rows, d.cols
            )));
        }
        let before = self.values(rom, d)?;
        let targets = self.targets(rom, table, &before, block, op)?;
        // the bytes of every cell, to put back if one is refused
        let mut kept = Vec::new();
        for &((r, c), _) in &targets {
            let at = self.cell_offset(d, r, c)?;
            kept.push((at, rom.bytes()[at..at + d.cell.bytes()].to_vec()));
        }
        let several = block.rows() * block.cols() > 1;
        for ((r, c), t) in &targets {
            let done_here = match t {
                Target::Value(v) => self.set_with_checks(rom, d, *r, *c, *v, done),
                Target::Steps(n) => self.step_with_checks(rom, d, *r, *c, *n, done),
            };
            if let Err(x) = done_here {
                for (at, bytes) in &kept {
                    rom.put(*at, bytes)?;
                }
                return Err(if several {
                    DefError::Bad(format!(
                        "{}: {x}; nothing was changed",
                        self.cell_name(rom, table, *r, *c)
                    ))
                } else {
                    x
                });
            }
        }
        let after = self.values(rom, d)?;
        Ok(block
            .cells()
            .filter(|&(r, c)| before[r][c] != after[r][c])
            .map(|(r, c)| CellChange {
                row: r,
                col: c,
                old: before[r][c],
                new: after[r][c],
            })
            .collect())
    }

    /// A cell by its axes ("the cell at 2000 / 40"), else by its row and column from 0.
    pub(crate) fn cell_name(&self, rom: &Rom, table: Option<&Table>, r: usize, c: usize) -> String {
        table
            .and_then(|t| self.table(rom, t).ok())
            .and_then(|v| Some(format!("the cell at {} / {}", v.y.get(r)?, v.x.get(c)?)))
            .unwrap_or_else(|| format!("row {r}, column {c}"))
    }

    /// What each cell of `block` gets, from the values `before`.
    fn targets(
        &self,
        rom: &Rom,
        table: Option<&Table>,
        before: &[Vec<f64>],
        block: Block,
        op: &Op,
    ) -> Result<Targets, DefError> {
        let each = |f: &dyn Fn(f64) -> f64| {
            block
                .cells()
                .map(|(r, c)| ((r, c), Target::Value(f(before[r][c]))))
                .collect()
        };
        Ok(match op {
            Op::Set(v) => each(&|_| *v),
            Op::Step(n) => block.cells().map(|rc| (rc, Target::Steps(*n))).collect(),
            Op::Add(v) => each(&|x| x + v),
            Op::Scale(p) => each(&|x| x * p / 100.0),
            Op::Values(v) => {
                if v.len() != block.rows() || v.iter().any(|row| row.len() != block.cols()) {
                    return Err(DefError::Bad(format!(
                        "the values are not {} rows of {} (the cells chosen)",
                        block.rows(),
                        block.cols()
                    )));
                }
                // a cell pasted as exactly what it holds is left as it is (a copy pasted back writes nothing)
                block
                    .cells()
                    .map(|(r, c)| ((r, c), v[r - block.top][c - block.left]))
                    .filter(|&((r, c), p)| p != before[r][c])
                    .map(|(rc, p)| (rc, Target::Value(p)))
                    .collect()
            }
            Op::Smooth => block
                .cells()
                .map(|(r, c)| ((r, c), Target::Value(smoothed(before, r, c))))
                .collect(),
            Op::Interpolate(line) => {
                let t = table.ok_or_else(|| {
                    DefError::Bad("a single value has nothing to interpolate between".into())
                })?;
                self.interpolated(rom, t, before, block, *line)?
            }
        })
    }

    /// The cells between the ones kept, interpolated (`Line`) in proportion to the axis's breakpoints.
    fn interpolated(
        &self,
        rom: &Rom,
        t: &Table,
        before: &[Vec<f64>],
        b: Block,
        line: Line,
    ) -> Result<Targets, DefError> {
        let need = |ok: bool, what: &str| {
            if ok {
                Ok(())
            } else {
                Err(DefError::Bad(format!(
                    "interpolating {what}; the cells kept are not changed"
                )))
            }
        };
        let lerp = |a: f64, z: f64, w: f64| a + (z - a) * w;
        let mut out = Vec::new();
        match line {
            Line::Horizontal => {
                need(
                    b.cols() >= 3,
                    "horizontally needs at least three cells chosen in a row (its first and last are kept)",
                )?;
                let wx = self.weights(rom, &t.x, t.z.cols, b.left, b.right)?;
                for (r, c) in b.cells().filter(|&(_, c)| c != b.left && c != b.right) {
                    let v = lerp(before[r][b.left], before[r][b.right], wx[c - b.left]);
                    out.push(((r, c), Target::Value(v)));
                }
            }
            Line::Vertical => {
                need(
                    b.rows() >= 3,
                    "vertically needs at least three cells chosen in a column (its first and last are kept)",
                )?;
                let wy = self.weights(rom, &t.y, t.z.rows, b.top, b.bottom)?;
                for r in b.top + 1..b.bottom {
                    for c in b.left..=b.right {
                        let v = lerp(before[b.top][c], before[b.bottom][c], wy[r - b.top]);
                        out.push(((r, c), Target::Value(v)));
                    }
                }
            }
            Line::Plane => {
                need(
                    b.rows() >= 2 && b.cols() >= 2 && b.rows() * b.cols() > 4,
                    "the plane needs at least two rows and two columns chosen, and a cell besides the four corners \
                     (they are kept)",
                )?;
                let wx = self.weights(rom, &t.x, t.z.cols, b.left, b.right)?;
                let wy = self.weights(rom, &t.y, t.z.rows, b.top, b.bottom)?;
                let (tl, tr) = (before[b.top][b.left], before[b.top][b.right]);
                let (bl, br) = (before[b.bottom][b.left], before[b.bottom][b.right]);
                for (r, c) in b.cells() {
                    if (r == b.top || r == b.bottom) && (c == b.left || c == b.right) {
                        continue;
                    }
                    let (u, w) = (wx[c - b.left], wy[r - b.top]);
                    let v = lerp(lerp(tl, tr, u), lerp(bl, br, u), w);
                    out.push(((r, c), Target::Value(v)));
                }
            }
        }
        Ok(out)
    }

    /// For positions `from` to `to` of an axis of `count` positions, how far along each is (0 at `from`, 1 at `to`): by
    /// the axis's breakpoints when it has numbers that go one way across them, else by position.
    fn weights(
        &self,
        rom: &Rom,
        axis: &Axis,
        count: usize,
        from: usize,
        to: usize,
    ) -> Result<Vec<f64>, DefError> {
        if let Some(p) = self.axis_points(rom, axis, count)?.1 {
            let span = p[to] - p[from];
            let w: Vec<f64> = (from..=to).map(|i| (p[i] - p[from]) / span).collect();
            if span != 0.0 && w.iter().all(|x| x.is_finite()) && w.windows(2).all(|x| x[0] < x[1]) {
                return Ok(w);
            }
        }
        Ok((from..=to)
            .map(|i| (i - from) as f64 / (to - from) as f64)
            .collect())
    }

    /// An axis of `count` positions as text and as numbers: each breakpoint as the shortest decimal that is the same
    /// breakpoint (`same_point`: 0.3 for a stored 0.30000000000000004), for stored or linked breakpoints, labels that are
    /// all numbers, positions 0, 1, 2..., with the numbers; labels that are not all numbers as they are written, with
    /// none. A list of numbers of another length than `count` is none.
    pub(crate) fn axis_points(
        &self,
        rom: &Rom,
        axis: &Axis,
        count: usize,
    ) -> Result<(Vec<String>, Option<Vec<f64>>), DefError> {
        let numbers = |v: Vec<f64>| {
            let text = v.iter().map(|n| point_text(*n)).collect();
            (text, Some(v).filter(|v| v.len() == count))
        };
        Ok(match (self.axis_numbers(rom, axis)?, axis) {
            (Some((v, _)), _) => numbers(v),
            (None, Axis::Labels(l)) => match l
                .iter()
                .map(|s| s.trim().parse::<f64>().ok())
                .collect::<Option<Vec<f64>>>()
            {
                Some(v) => numbers(v),
                None => (l.clone(), None),
            },
            (None, _) => numbers((0..count).map(|i| i as f64).collect()),
        })
    }

    /// Table `t`, or the block `b` of it, as tab-separated text with its axes: the first line the values' unit then the
    /// column breakpoints, each line after a row's breakpoint then its values. Every number is written in full, the
    /// shortest text that reads back as exactly that number, so the text pasted back changes nothing.
    pub fn tsv(&self, rom: &Rom, t: &Table, b: Block) -> Result<String, DefError> {
        if b.bottom >= t.z.rows || b.right >= t.z.cols {
            return Err(DefError::Bad(format!(
                "rows {}-{}, columns {}-{} are outside a table of {} rows and {} columns (from 0)",
                b.top, b.bottom, b.left, b.right, t.z.rows, t.z.cols
            )));
        }
        let (x, _) = self.axis_points(rom, &t.x, t.z.cols)?;
        let (y, _) = self.axis_points(rom, &t.y, t.z.rows)?;
        let z = self.values(rom, &t.z)?;
        let mut s = t.z.units.clone();
        for c in b.left..=b.right {
            s.push('\t');
            s.push_str(x.get(c).map_or("", String::as_str));
        }
        s.push('\n');
        for (r, row) in z.iter().enumerate().take(b.bottom + 1).skip(b.top) {
            s.push_str(y.get(r).map_or("", String::as_str));
            for n in &row[b.left..=b.right] {
                s.push('\t');
                s.push_str(&n.to_string());
            }
            s.push('\n');
        }
        Ok(s)
    }

    /// Reads tab-separated text with axes, as `tsv` writes it: the block of `t` its axes name and its values. The first
    /// field, the values' unit, is the map's, or empty for a map in a unit not shown converted (ICA-142,
    /// `mapunits::converted`). Its column and row breakpoints must be the table's (numbers
    /// compared as numbers, in full), all or a run of them in order that is found in one place only; values must be
    /// numbers a cell can hold. Anything else is refused with the reason.
    pub fn from_tsv(
        &self,
        rom: &Rom,
        t: &Table,
        text: &str,
    ) -> Result<(Block, Vec<Vec<f64>>), DefError> {
        let (x, xn) = self.axis_points(rom, &t.x, t.z.cols)?;
        let (y, yn) = self.axis_points(rom, &t.y, t.z.rows)?;
        // each line with its number in the text, blank ones left out
        let mut lines = text
            .lines()
            .enumerate()
            .map(|(n, l)| (n + 1, l.trim_end_matches('\r')))
            .filter(|(_, l)| !l.trim().is_empty());
        let mut first = lines
            .next()
            .ok_or_else(|| DefError::Bad("the text is empty".into()))?
            .1
            .split('\t');
        let unit = first.next().unwrap_or("").trim();
        // ICA-142: a map whose values can be shown in another unit (°C as °F) takes only text that names its unit,
        // whatever is shown now: a grid typed as the cells showed it would otherwise be stored in the wrong one
        if unit.is_empty() && crate::mapunits::converted(&t.z.units) {
            return Err(DefError::Bad(format!(
                "the text's first field, its values' unit, is empty, and this map's values can be shown in another \
                 unit than they are kept in: name the unit: {}",
                t.z.units.trim()
            )));
        }
        if !unit.is_empty() && unit != t.z.units.trim() {
            return Err(DefError::Bad(if t.z.units.trim().is_empty() {
                format!("the text's values are in {unit:?}; the map gives no unit")
            } else {
                format!(
                    "the text's values are in {unit:?}; the map's are in {:?}",
                    t.z.units.trim()
                )
            }));
        }
        let head: Vec<&str> = first.collect();
        let mut ys = Vec::new();
        let mut values = Vec::new();
        for (n, l) in lines {
            let mut f = l.split('\t');
            ys.push(f.next().unwrap_or(""));
            let row = f
                .map(|v| match v.trim().parse::<f64>() {
                    Ok(p) if p.is_finite() => Ok(p),
                    Ok(_) => Err(DefError::Bad(format!(
                        "line {n}: {v:?} is not a number a cell can hold"
                    ))),
                    Err(_) => Err(DefError::Bad(format!("line {n}: {v:?} is not a number"))),
                })
                .collect::<Result<Vec<f64>, DefError>>()?;
            if row.len() != head.len() {
                return Err(DefError::Bad(format!(
                    "line {n} has {} values; the first line names {} columns",
                    row.len(),
                    head.len()
                )));
            }
            values.push(row);
        }
        if head.is_empty() || values.is_empty() {
            return Err(DefError::Bad(
                "no values: the text is a line of column breakpoints, then a line per row (its breakpoint, then \
                 its values), tab-separated"
                    .into(),
            ));
        }
        let left = place(&head, &x, xn.as_deref(), "columns")?;
        let top = place(&ys, &y, yn.as_deref(), "rows")?;
        let b = Block::new((top, left), (top + values.len() - 1, left + head.len() - 1));
        Ok((b, values))
    }
}

/// Where `given` (a text's breakpoints) begins in an axis: `text` as written, `numbers` when it has them (then each given
/// breakpoint is read as a number and compared in full). All of them must follow in order, and in one place only: an
/// axis that repeats breakpoints can hold a run in two places, and the values would go to whichever was taken first.
/// Refused with both lists otherwise.
fn place(
    given: &[&str],
    text: &[String],
    numbers: Option<&[f64]>,
    what: &str,
) -> Result<usize, DefError> {
    let same = |g: &str, i: usize| match numbers {
        Some(n) => g.trim().parse::<f64>().is_ok_and(|g| same_point(g, n[i])),
        None => g.trim() == text[i].trim(),
    };
    let starts: Vec<usize> = if given.len() > text.len() {
        Vec::new()
    } else {
        (0..=text.len() - given.len())
            .filter(|&s| given.iter().enumerate().all(|(k, g)| same(g, s + k)))
            .collect()
    };
    match starts.as_slice() {
        [s] => Ok(*s),
        [] => Err(DefError::Bad(format!(
            "the {what} in the text ({}) are not the map's ({}), nor a run of them in order",
            listed(given),
            listed(text)
        ))),
        more => Err(DefError::Bad(format!(
            "the {what} in the text ({}) are found in the map's ({}) in {} places (starting at {what} {}, counted \
             from 0), so where the values go is not clear: give more of them, or all",
            listed(given),
            listed(text),
            more.len(),
            more.iter().map(|s| s.to_string()).collect::<Vec<_>>().join(", ")
        ))),
    }
}

/// Whether two breakpoints are the same: equal to within a millionth of a millionth of their size, what a number loses
/// written to fifteen digits (a spreadsheet's) and read back, so 0.3 is a stored 0.30000000000000004 and 0.3 is not a
/// stored 1/3.
pub(crate) fn same_point(a: f64, b: f64) -> bool {
    a == b || (a - b).abs() <= 1e-12 * a.abs().max(b.abs())
}

/// A breakpoint as the shortest decimal that is the same breakpoint (`same_point`).
fn point_text(n: f64) -> String {
    (0..17)
        .filter_map(|digits| format!("{n:.digits$e}").parse::<f64>().ok())
        .find(|v| same_point(*v, n))
        .unwrap_or(n)
        .to_string()
}

/// A list of breakpoints for a message: the first eight, then how many in all.
fn listed<S: AsRef<str>>(items: &[S]) -> String {
    let mut s = items
        .iter()
        .take(8)
        .map(|i| i.as_ref().trim())
        .collect::<Vec<_>>()
        .join(", ");
    if items.len() > 8 {
        s += &format!(", ... ({} in all)", items.len());
    }
    s
}

/// The value of cell (r, c) smoothed: a weighted mean of it and the eight around it, weights 1-2-1 each way (4 the cell
/// itself, 2 the four beside it, 1 the four corners), of the cells the table has (at its edges the rest share the
/// weight).
fn smoothed(v: &[Vec<f64>], r: usize, c: usize) -> f64 {
    let (mut sum, mut weight) = (0.0, 0.0);
    for (rr, wr) in [(r.wrapping_sub(1), 1.0), (r, 2.0), (r + 1, 1.0)] {
        for (cc, wc) in [(c.wrapping_sub(1), 1.0), (c, 2.0), (c + 1, 1.0)] {
            if let Some(x) = v.get(rr).and_then(|row| row.get(cc)) {
                sum += wr * wc * x;
                weight += wr * wc;
            }
        }
    }
    sum / weight
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::def::{Source, Unchecked, Var};
    use crate::expr::Expr;
    use crate::rom::Cell;

    fn data(address: u64, rows: usize, cols: usize) -> Data {
        Data {
            address,
            cell: Cell::U8,
            rows,
            cols,
            column_major: false,
            minor_stride_bits: 0,
            major_stride_bits: 0,
            math: Expr::parse("X/2").unwrap(),
            vars: vec![],
            units: "deg".into(),
            decimals: 1,
            min: None,
            max: None,
        }
    }

    fn el(title: &str, kind: Kind) -> Element {
        Element {
            id: None,
            title: title.into(),
            description: String::new(),
            categories: vec![],
            kind,
            rests_on: vec![],
        }
    }

    /// A made-up 3 x 3 map at 0x00, half a degree a step: its columns at 1000, 2000 and 4000 rpm (labels that are
    /// numbers), its rows by position only. Values (deg):
    ///   10 20 40
    ///   15 25 35
    ///   20 30 50
    fn fixture() -> (Definition, Rom) {
        let def = Definition {
            elements: vec![el(
                "Spark",
                Kind::Table(Table {
                    x: Axis::Labels(vec!["1000".into(), "2000".into(), "4000".into()]),
                    y: Axis::Index(3),
                    z: data(0, 3, 3),
                }),
            )],
            ..Default::default()
        };
        let mut img = vec![0u8; 0x10];
        img[..9].copy_from_slice(&[20, 40, 80, 30, 50, 70, 40, 60, 100]);
        (def, Rom::new(img))
    }

    fn values(def: &Definition, rom: &Rom) -> Vec<Vec<f64>> {
        let Kind::Table(t) = &def.elements[0].kind else {
            panic!()
        };
        def.values(rom, &t.z).unwrap()
    }

    fn run(def: &Definition, rom: &mut Rom, b: Block, op: Op) -> Result<Vec<CellChange>, DefError> {
        def.edit_cells(rom, &def.elements[0], b, &op)
    }

    /// Set over a block: each cell to the nearest value it can store (12.3 deg is 24.6 steps: 25, 12.5 deg); the
    /// cells outside it unchanged; the changes listed with their values before and after.
    #[test]
    fn a_block_is_set_to_the_nearest_storable_value() {
        let (def, mut rom) = fixture();
        let ch = run(&def, &mut rom, Block::new((1, 1), (0, 0)), Op::Set(12.3)).unwrap();
        assert_eq!(
            values(&def, &rom),
            vec![
                vec![12.5, 12.5, 40.0],
                vec![12.5, 12.5, 35.0],
                vec![20.0, 30.0, 50.0]
            ]
        );
        assert_eq!(ch.len(), 4);
        assert_eq!(
            ch[1],
            CellChange {
                row: 0,
                col: 1,
                old: 20.0,
                new: 12.5
            }
        );
    }

    /// Add and multiply by a percentage, each cell rounded to the nearest storable value: 20 + 1.2 = 21.2 deg is 42.4
    /// steps, stored 42 (21.0); 110 % of 15 is 16.5, of 25 is 27.5.
    #[test]
    fn add_and_scale_round_each_cell() {
        let (def, mut rom) = fixture();
        run(&def, &mut rom, Block::new((2, 0), (2, 2)), Op::Add(1.2)).unwrap();
        assert_eq!(values(&def, &rom)[2], vec![21.0, 31.0, 51.0]);
        assert_eq!(&rom.bytes()[6..9], &[42, 62, 102]);
        let (def, mut rom) = fixture();
        run(&def, &mut rom, Block::new((1, 0), (1, 2)), Op::Scale(110.0)).unwrap();
        assert_eq!(values(&def, &rom)[1], vec![16.5, 27.5, 38.5]);
        assert_eq!(
            values(&def, &rom)[0],
            vec![10.0, 20.0, 40.0],
            "row 0 untouched"
        );
    }

    /// Interpolation keeps its ends and goes by the axis's breakpoints: across 1000, 2000 and 4000 rpm the middle cell
    /// is a third of the way (10 to 40: 20), not halfway (25). Down a column of positions only, halfway. The plane keeps
    /// the four corners (10, 40, 20, 50) and fills the rest bilinearly.
    #[test]
    fn interpolation_keeps_its_ends_and_follows_the_breakpoints() {
        let (def, mut rom) = fixture();
        // row 0 is 10 20 40: moved off the line first, then interpolated back onto it
        run(&def, &mut rom, Block::new((0, 1), (0, 1)), Op::Set(30.0)).unwrap();
        run(
            &def,
            &mut rom,
            Block::new((0, 0), (0, 2)),
            Op::Interpolate(Line::Horizontal),
        )
        .unwrap();
        assert_eq!(values(&def, &rom)[0], vec![10.0, 20.0, 40.0]);

        // column 1 (20, 25, 30 -> the middle set to 21, then interpolated between 20 and 30): 25.0
        let (def, mut rom) = fixture();
        run(&def, &mut rom, Block::new((1, 1), (1, 1)), Op::Set(21.0)).unwrap();
        run(
            &def,
            &mut rom,
            Block::new((0, 1), (2, 1)),
            Op::Interpolate(Line::Vertical),
        )
        .unwrap();
        assert_eq!(
            values(&def, &rom).iter().map(|r| r[1]).collect::<Vec<_>>(),
            vec![20.0, 25.0, 30.0]
        );

        let (def, mut rom) = fixture();
        let ch = run(
            &def,
            &mut rom,
            Block::new((0, 0), (2, 2)),
            Op::Interpolate(Line::Plane),
        )
        .unwrap();
        assert_eq!(
            values(&def, &rom),
            vec![
                vec![10.0, 20.0, 40.0],
                vec![15.0, 25.0, 45.0],
                vec![20.0, 30.0, 50.0]
            ]
        );
        assert_eq!(
            ch,
            vec![CellChange {
                row: 1,
                col: 2,
                old: 35.0,
                new: 45.0
            }],
            "only the cell off the plane changed"
        );
        assert!(run(
            &def,
            &mut rom,
            Block::new((0, 0), (0, 1)),
            Op::Interpolate(Line::Horizontal)
        )
        .unwrap_err()
        .to_string()
        .contains("at least three cells"));
    }

    /// Smoothing: each chosen cell becomes the 1-2-1 weighted mean of itself and the cells around it that the table has,
    /// read before any is changed, rounded to what it can store. Worked by hand on the fixture:
    /// (0,0): (4*10 + 2*20 + 2*15 + 25) / 9 = 15.0
    /// (0,1): (2*10 + 4*20 + 2*40 + 15 + 2*25 + 35) / 12 = 23.33, stored 47 steps (23.5)
    /// (1,0): (2*10 + 20 + 4*15 + 2*25 + 2*20 + 30) / 12 = 18.33, stored 37 steps (18.5)
    /// (1,1): (4*25 + 2*(20+15+35+30) + 10+40+20+50) / 16 = 26.25, stored 53 steps (26.5)
    #[test]
    fn smoothing_is_a_1_2_1_mean_of_the_values_before() {
        let (def, mut rom) = fixture();
        run(&def, &mut rom, Block::new((0, 0), (1, 1)), Op::Smooth).unwrap();
        assert_eq!(
            values(&def, &rom),
            vec![
                vec![15.0, 23.5, 40.0],
                vec![18.5, 26.5, 35.0],
                vec![20.0, 30.0, 50.0]
            ]
        );
    }

    /// The definition's limits and what the cell's type can store refuse the whole operation: the cells written before
    /// the one refused are put back, so nothing changes.
    #[test]
    fn a_cell_past_the_limits_refuses_the_whole_block() {
        let (mut def, mut rom) = fixture();
        if let Kind::Table(t) = &mut def.elements[0].kind {
            t.z.max = Some(45.0);
        }
        let err = run(&def, &mut rom, Block::new((0, 0), (0, 2)), Op::Add(6.0))
            .unwrap_err()
            .to_string();
        assert!(
            err.starts_with("the cell at 0 / 4000: 46 is outside the definition's limits")
                && err.ends_with("nothing was changed"),
            "{err}"
        );
        assert!(rom.changes().is_empty(), "the first two cells put back");
        // no limits: 50 + 100 is past the 127.5 a byte holds at half a step
        let (def, mut rom) = fixture();
        let err = run(&def, &mut rom, Block::whole(&data(0, 3, 3)), Op::Add(100.0))
            .unwrap_err()
            .to_string();
        assert!(
            err.contains(
                "140 is past what the cell can store: the nearest value it holds is 127.5"
            ),
            "{err}"
        );
        assert!(rom.changes().is_empty());
        // a step past the type's end in one cell refuses the step of all
        let (def, mut rom) = fixture();
        run(&def, &mut rom, Block::new((2, 2), (2, 2)), Op::Set(127.5)).unwrap();
        let before = rom.bytes().to_vec();
        assert!(run(&def, &mut rom, Block::new((2, 1), (2, 2)), Op::Step(1))
            .unwrap_err()
            .to_string()
            .contains("type's highest number"));
        assert_eq!(rom.bytes(), before.as_slice());
        run(&def, &mut rom, Block::new((2, 0), (2, 1)), Op::Step(2)).unwrap();
        assert_eq!(&rom.bytes()[6..9], &[42, 62, 255]);
    }

    /// ICA-199 holds for every cell: a map resting on an open check is refused before anything is written, and an
    /// element resting on one whose bytes are only the block's last cell refuses the block after the cells before it
    /// were written, which are put back. With the check taken as done, the same edit goes through.
    #[test]
    fn a_refused_cell_refuses_the_whole_block() {
        let (mut def, mut rom) = fixture();
        def.elements[0].rests_on = vec![Unchecked::ImageStart];
        let err = run(&def, &mut rom, Block::new((0, 0), (0, 2)), Op::Add(1.0))
            .unwrap_err()
            .to_string();
        assert!(err.contains("check ICA-55 is open"), "{err}");
        assert!(rom.changes().is_empty());
        def.edit_cells_with_checks(
            &mut rom,
            &def.elements[0],
            Block::new((0, 0), (0, 2)),
            &Op::Add(1.0),
            &["ICA-55"],
        )
        .unwrap();
        assert_eq!(&rom.bytes()[..3], &[22, 42, 82]);

        let (mut def, mut rom) = fixture();
        let mut linked = data(2, 1, 1);
        linked.math = Expr::parse_with("X*Y", &["Y"]).unwrap();
        linked.vars = vec![Var {
            name: "Y".into(),
            source: Source::Address {
                address: 0xF,
                cell: Cell::U8,
            },
        }];
        def.elements.push(el("Overlay", Kind::Constant(linked)));
        let err = run(&def, &mut rom, Block::new((0, 0), (0, 2)), Op::Add(1.0))
            .unwrap_err()
            .to_string();
        assert!(
            err.starts_with(
                "the cell at 0 / 4000: \"Overlay\" is not edited while check ICA-54 is open"
            ),
            "{err}"
        );
        assert!(rom.changes().is_empty(), "cells (0,0) and (0,1) put back");
    }

    /// A table copied as tab-separated text with its axes and read back: the block its axes name and its values. Axes
    /// that are not the map's are refused, saying both.
    #[test]
    fn tab_separated_text_round_trips_with_its_axes() {
        let (def, rom) = fixture();
        let Kind::Table(t) = &def.elements[0].kind else {
            panic!()
        };
        let text = def.tsv(&rom, t, Block::new((1, 1), (2, 2))).unwrap();
        assert_eq!(text, "deg\t2000\t4000\n1\t25\t35\n2\t30\t50\n");
        let (b, v) = def
            .from_tsv(&rom, t, &text.replace("\t35\n", "\t36\n"))
            .unwrap();
        assert_eq!(b, Block::new((1, 1), (2, 2)));
        assert_eq!(v, vec![vec![25.0, 36.0], vec![30.0, 50.0]]);
        // numbers the same as the axis's, written another way (a spreadsheet's 2000.0), still match
        assert!(def
            .from_tsv(&rom, t, "\t2000.0\n0\t1\r\n")
            .is_ok_and(|(b, _)| b == Block::new((0, 1), (0, 1))));
        let err = def
            .from_tsv(&rom, t, "deg\t2000\t3000\n1\t25\t35\n")
            .unwrap_err()
            .to_string();
        assert_eq!(
            err,
            "the columns in the text (2000, 3000) are not the map's (1000, 2000, 4000), nor a run of them in order"
        );
        assert!(def
            .from_tsv(&rom, t, "deg\t1000\n1\t25\t35\n")
            .unwrap_err()
            .to_string()
            .contains("line 2 has 2 values"));
        let mut rom = rom;
        let (b, v) = def
            .from_tsv(&rom, t, &text.replace("\t35\n", "\t36\n"))
            .unwrap();
        run(&def, &mut rom, b, Op::Values(v)).unwrap();
        assert_eq!(rom.changes(), vec![5..6]);
        assert_eq!(rom.bytes()[5], 72);
        // the unit in the first field is the map's or none; blank lines keep the text's line numbers
        let err = def
            .from_tsv(&rom, t, "rpm\t2000\n1\t25\n")
            .unwrap_err()
            .to_string();
        assert_eq!(
            err,
            "the text's values are in \"rpm\"; the map's are in \"deg\""
        );
        assert!(def.from_tsv(&rom, t, "\t2000\n1\t25\n").is_ok());
        assert!(def
            .from_tsv(&rom, t, "deg\t1000\n\n1\t25\t35\n")
            .unwrap_err()
            .to_string()
            .starts_with("line 3 has 2 values"));
    }

    /// A map of 3 x 3 hundredths shown at one decimal (X/100): copied and pasted back as it is, not one byte changes.
    #[test]
    fn a_copy_pasted_back_changes_nothing() {
        let mut d = data(0, 3, 3);
        d.math = Expr::parse("X/100").unwrap();
        let def = Definition {
            elements: vec![el(
                "Trim",
                Kind::Table(Table {
                    x: Axis::Labels(vec!["1000".into(), "2000".into(), "4000".into()]),
                    y: Axis::Index(3),
                    z: d,
                }),
            )],
            ..Default::default()
        };
        let mut img = vec![0u8; 0x10];
        img[..9].copy_from_slice(&[7, 13, 99, 250, 1, 0, 55, 128, 3]);
        let mut rom = Rom::new(img);
        let Kind::Table(t) = &def.elements[0].kind else {
            panic!()
        };
        let all = Block::whole(&t.z);
        let text = def.tsv(&rom, t, all).unwrap();
        assert!(
            text.starts_with("deg\t1000\t2000\t4000\n0\t0.07\t0.13\t0.99\n"),
            "{text}"
        );
        let (b, v) = def.from_tsv(&rom, t, &text).unwrap();
        assert_eq!(run(&def, &mut rom, b, Op::Values(v)).unwrap(), vec![]);
        assert!(rom.changes().is_empty(), "not one byte changed");
    }

    /// A paste writes what it says: 11, 11, 11 over a quarter-step map shown at no decimals (10.75, 10.75, 10.0, all
    /// shown as 11 or 10) changes all three, not only the one whose shown value differs.
    #[test]
    fn a_paste_writes_cells_that_only_look_the_same() {
        let mut d = data(0, 1, 3);
        d.math = Expr::parse("X/4").unwrap();
        d.decimals = 0;
        let def = Definition {
            elements: vec![el(
                "Quarter",
                Kind::Table(Table {
                    x: Axis::Index(3),
                    y: Axis::Index(1),
                    z: d,
                }),
            )],
            ..Default::default()
        };
        let mut rom = Rom::new(vec![43, 43, 40, 0]);
        let Kind::Table(t) = &def.elements[0].kind else {
            panic!()
        };
        let (b, v) = def.from_tsv(&rom, t, "\t0\t1\t2\n0\t11\t11\t11\n").unwrap();
        assert_eq!(run(&def, &mut rom, b, Op::Values(v)).unwrap().len(), 3);
        assert_eq!(&rom.bytes()[..3], &[44, 44, 44]);
    }

    /// A breakpoint survives a spreadsheet: a tenth-a-step axis's 0.30000000000000004 is written as 0.3, and the same
    /// text with fifteen digits (0.300000000000000) still names that column; 0.31 does not.
    #[test]
    fn breakpoints_match_through_a_spreadsheet() {
        let mut axis = data(0x0C, 1, 3);
        axis.math = Expr::parse("X*0.1").unwrap();
        let def = Definition {
            elements: vec![el(
                "Spark",
                Kind::Table(Table {
                    x: Axis::Stored(axis),
                    y: Axis::Index(3),
                    z: data(0, 3, 3),
                }),
            )],
            ..Default::default()
        };
        let mut img = vec![0u8; 0x10];
        img[..9].copy_from_slice(&[20, 40, 80, 30, 50, 70, 40, 60, 100]);
        img[0x0C..0x0F].copy_from_slice(&[1, 2, 3]);
        let rom = Rom::new(img);
        let Kind::Table(t) = &def.elements[0].kind else {
            panic!()
        };
        assert_eq!(0.1 * 3.0, 0.30000000000000004);
        let text = def.tsv(&rom, t, Block::new((0, 2), (0, 2))).unwrap();
        assert_eq!(text, "deg\t0.3\n0\t40\n");
        let (b, _) = def
            .from_tsv(
                &rom,
                t,
                "deg\t0.200000000000000\t0.300000000000000\n0\t20\t40\n",
            )
            .unwrap();
        assert_eq!(b, Block::new((0, 1), (0, 2)));
        assert!(def.from_tsv(&rom, t, "deg\t0.31\n0\t40\n").is_err());
    }

    /// An axis that repeats a breakpoint (4000, 4000, 4000; an all-zero stored axis) holds a shorter run in more than one
    /// place: refused, saying where, rather than pasted at the first; the whole axis is one place. Breakpoints are
    /// compared as numbers in full (0.3 is not a stored 1/3 shown at one decimal). A long axis is quoted only in part.
    #[test]
    fn a_run_of_breakpoints_found_twice_is_refused() {
        let table = |x: Axis| {
            let def = Definition {
                elements: vec![el(
                    "Spark",
                    Kind::Table(Table {
                        x,
                        y: Axis::Index(3),
                        z: data(0, 3, 3),
                    }),
                )],
                ..Default::default()
            };
            let mut img = vec![0u8; 0x10];
            img[..9].copy_from_slice(&[20, 40, 80, 30, 50, 70, 40, 60, 100]);
            img[0x0C..0x0F].copy_from_slice(&[0, 0, 1]);
            (def, Rom::new(img))
        };
        let get = |def: &Definition, rom: &Rom, text: &str| {
            let Kind::Table(t) = &def.elements[0].kind else {
                panic!()
            };
            def.from_tsv(rom, t, text).map_err(|e| e.to_string())
        };
        let (def, rom) = table(Axis::Labels(vec!["4000".into(); 3]));
        let err = get(&def, &rom, "deg\t4000\n1\t25\n").unwrap_err();
        assert_eq!(
            err,
            "the columns in the text (4000) are found in the map's (4000, 4000, 4000) in 3 places (starting at \
             columns 0, 1, 2, counted from 0), so where the values go is not clear: give more of them, or all"
        );
        assert!(get(&def, &rom, "deg\t4000\t4000\n1\t25\t35\n").is_err());
        let (b, _) = get(&def, &rom, "deg\t4000\t4000\t4000\n1\t25\t35\t45\n").unwrap();
        assert_eq!(b, Block::new((1, 0), (1, 2)));

        // stored breakpoints at 0x0C: 0, 0 and 1/3 (X/3, shown at one decimal)
        let mut zeros = data(0x0C, 1, 3);
        zeros.math = Expr::parse("X/3").unwrap();
        let (def, rom) = table(Axis::Stored(zeros));
        assert!(get(&def, &rom, "deg\t0\n1\t25\n")
            .unwrap_err()
            .contains("in 2 places"));
        assert!(get(&def, &rom, "deg\t0\t0.3\n1\t25\t35\n")
            .unwrap_err()
            .contains("are not the map's (0, 0, 0.33333333333"));
        let Kind::Table(t) = &def.elements[0].kind else {
            panic!()
        };
        let text = def.tsv(&rom, t, Block::new((1, 1), (1, 2))).unwrap();
        let third = point_text(1.0 / 3.0);
        assert!(
            third.len() < 16 && same_point(third.parse().unwrap(), 1.0 / 3.0),
            "{third}"
        );
        assert_eq!(text, format!("deg\t0\t{third}\n1\t25\t35\n"));
        assert_eq!(
            get(&def, &rom, &text).unwrap().0,
            Block::new((1, 1), (1, 2))
        );

        let (def, rom) = table(Axis::Index(3));
        let mut long = def.clone();
        if let Kind::Table(t) = &mut long.elements[0].kind {
            t.x = Axis::Index(12);
            t.z.cols = 12;
            t.z.rows = 1;
            t.y = Axis::Index(1);
        }
        let err = get(&long, &rom, "\t20\n0\t1\n").unwrap_err();
        assert!(
            err.contains("(0, 1, 2, 3, 4, 5, 6, 7, ... (12 in all))"),
            "{err}"
        );
    }

    /// Nothing that is not a number a cell can hold is written: NaN and infinity set, added or pasted, and a sum past the
    /// largest 32-bit float, into a float cell; every one refused with nothing changed.
    #[test]
    fn no_nan_or_infinity_reaches_a_cell() {
        let mut d = data(0, 1, 2);
        d.cell = Cell {
            bits: 32,
            signed: false,
            little_endian: false,
            float: true,
        };
        d.math = Expr::identity();
        let def = Definition {
            elements: vec![el(
                "Lambda",
                Kind::Table(Table {
                    x: Axis::Index(2),
                    y: Axis::Index(1),
                    z: d,
                }),
            )],
            ..Default::default()
        };
        let mut img = vec![0u8; 8];
        img[..4].copy_from_slice(&1.0f32.to_be_bytes());
        let mut rom = Rom::new(img);
        let all = Block::new((0, 0), (0, 1));
        for op in [
            Op::Set(f64::NAN),
            Op::Set(f64::INFINITY),
            Op::Add(1e39),
            Op::Scale(f64::INFINITY),
        ] {
            let err = run(&def, &mut rom, all, op.clone())
                .unwrap_err()
                .to_string();
            assert!(
                err.contains("is not a number a cell can hold")
                    || err
                        .contains("past what the cell can store (a 32-bit floating-point number)"),
                "{op:?}: {err}"
            );
            assert!(rom.changes().is_empty(), "{op:?}");
        }
        let Kind::Table(t) = &def.elements[0].kind else {
            panic!()
        };
        for v in ["NaN", "inf", "-infinity"] {
            let err = def
                .from_tsv(&rom, t, &format!("\t0\t1\n0\t1\t{v}\n"))
                .unwrap_err()
                .to_string();
            assert_eq!(
                err,
                format!("line 2: {v:?} is not a number a cell can hold")
            );
        }
        run(&def, &mut rom, all, Op::Add(0.5)).unwrap();
        assert_eq!(&rom.bytes()[..4], &1.5f32.to_be_bytes());
    }
}
