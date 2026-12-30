//! A map copied from another image (ICA-280): another tune of the same ECU, or another version of it with other axes or
//! its own definition. Worked out first (`Definition::copy_plan`), so theirs, mine and the result are seen before
//! anything is written, then written as one edit (`Definition::copy_map`). Where the breakpoints are the same the values
//! go over as they are; where they differ, theirs are read at my breakpoints, or their axes come over with them. Past
//! the end of their axis the value there is held, and marked. Every cell goes through `Definition::set`, so the
//! definition's limits and ICA-199's refusals hold; a value my cell cannot store is held at the nearest end it can, and
//! both numbers are kept.

use crate::block::{same_point, Block, CellChange, Op};
use crate::def::{said_num, Axis, Data, DefError, Definition, Element, Kind, Side, Table};
use crate::mapunits::recognize;
use crate::rom::Rom;
use crate::table::{self, Breakpoints, Ends, Place};

/// Where a map is copied from: an image, the definition that reads it (its own or mine) and the map in it.
#[derive(Clone, Copy)]
pub struct From<'a> {
    pub def: &'a Definition,
    pub rom: &'a Rom,
    pub element: &'a Element,
}

/// How the values come over.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// Both maps have the same breakpoints: cell for cell.
    AsIs,
    /// Theirs read at my breakpoints.
    AtMine,
    /// Cell for cell, their breakpoints written over mine.
    WithAxes,
}

/// One of my cells and what it gets.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Copied {
    /// As it is now.
    pub mine: f64,
    /// Their value here.
    pub theirs: f64,
    /// What my cell will hold: the nearest value it stores.
    pub result: f64,
    /// This cell is past the end of one of their axes: theirs is the value held at that end.
    pub held: bool,
    /// Theirs is past my table's limits or what its cells can store: `result` is the end it was held at.
    pub limited: bool,
}

/// One of my stored axes taking their breakpoints.
#[derive(Clone, Debug, PartialEq)]
pub struct AxisCopy {
    pub side: Side,
    pub mine: Vec<f64>,
    pub theirs: Vec<f64>,
    /// As my cells store them.
    pub result: Vec<f64>,
}

/// A copy worked out, nothing written yet.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub how: How,
    /// The cells it goes to.
    pub block: Block,
    /// `block`'s cells, row by row.
    pub cells: Vec<Vec<Copied>>,
    /// The axes written (`How::WithAxes`).
    pub axes: Vec<AxisCopy>,
    /// The other elements that read those axes: they change with them.
    pub sharers: Vec<String>,
}

impl Plan {
    fn count(&self, f: impl Fn(&Copied) -> bool) -> usize {
        self.cells.iter().flatten().filter(|c| f(c)).count()
    }

    /// Cells that will change.
    pub fn changed(&self) -> usize {
        self.count(|c| c.result != c.mine)
    }

    /// Cells past the end of their axes.
    pub fn held(&self) -> usize {
        self.count(|c| c.held)
    }

    /// Cells that cannot store their value.
    pub fn limited(&self) -> usize {
        self.count(|c| c.limited)
    }

    /// In a line: how it comes over and what is marked.
    pub fn summary(&self) -> String {
        let mut s = match self.how {
            How::AsIs => "same breakpoints, copied cell for cell".to_string(),
            How::AtMine => "other breakpoints, theirs read at mine".to_string(),
            How::WithAxes => "copied with its axes".to_string(),
        };
        s += &format!("; {} cell(s) change", self.changed());
        if self.held() > 0 {
            s += &format!("; {} outside their range, held at its edge", self.held());
        }
        if self.limited() > 0 {
            s += &format!(
                "; {} past what this table takes, held at its limit",
                self.limited()
            );
        }
        if !self.sharers.is_empty() {
            s += &format!(
                "; the axes are also read by \"{}\", which change(s) with them",
                self.sharers.join("\", \"")
            );
        }
        s
    }
}

/// One side of a table: its breakpoints as text, and as numbers when they are numbers and not just positions.
struct Points {
    text: Vec<String>,
    numbers: Option<Vec<f64>>,
}

impl Points {
    fn of(def: &Definition, rom: &Rom, axis: &Axis, count: usize) -> Result<Points, DefError> {
        let (text, numbers) = def.axis_points(rom, axis, count)?;
        Ok(Points {
            text,
            numbers: numbers.filter(|_| !matches!(axis, Axis::Index(_))),
        })
    }

    fn same(&self, other: &Points) -> bool {
        self.text.len() == other.text.len()
            && match (&self.numbers, &other.numbers) {
                (Some(a), Some(b)) => a.iter().zip(b).all(|(a, b)| same_point(*a, *b)),
                (None, None) => self
                    .text
                    .iter()
                    .zip(&other.text)
                    .all(|(a, b)| a.trim() == b.trim()),
                _ => false,
            }
    }

    /// Where each of `mine` sits on these breakpoints.
    fn places(&self, mine: &Points, side: Side) -> Result<Vec<Place>, DefError> {
        if self.same(mine) {
            return Ok((0..mine.text.len()).map(on).collect());
        }
        let (Some(theirs), Some(mine)) = (&self.numbers, &mine.numbers) else {
            return Err(DefError::Bad(format!(
                "the {} axes differ, and one of them has positions or labels, not breakpoints in numbers, so theirs \
                 cannot be read at mine",
                side.name()
            )));
        };
        let theirs = Breakpoints::new(theirs.clone())
            .map_err(|x| DefError::Bad(format!("their {} axis: {x}", side.name())))?;
        mine.iter()
            .map(|m| {
                // a breakpoint both have is that breakpoint, whatever its last digit lost to a formula
                let at = theirs.values().iter().copied().find(|t| same_point(*t, *m));
                theirs.place(at.unwrap_or(*m), Ends::Clamp).ok_or_else(|| {
                    DefError::Bad(format!(
                        "breakpoint {m} of the {} axis is not a number to look up",
                        side.name()
                    ))
                })
            })
            .collect()
    }
}

/// On breakpoint `i` itself.
fn on(i: usize) -> Place {
    Place {
        lo: i,
        hi: i,
        frac: 0.0,
        side: table::Side::Within,
    }
}

/// Refuses two units that are not the same one ("°C" and "degC" are).
fn same_unit(what: &str, theirs: &str, mine: &str) -> Result<(), DefError> {
    let (t, m) = (theirs.trim(), mine.trim());
    let same =
        t.eq_ignore_ascii_case(m) || (recognize(t).is_some() && recognize(t) == recognize(m));
    let say = |u: &str| {
        if u.is_empty() {
            "in no unit the definition names".to_string()
        } else {
            format!("in {u:?}")
        }
    };
    if same {
        Ok(())
    } else {
        Err(DefError::Bad(format!(
            "{what} are {} there and {} here: not the same unit",
            say(t),
            say(m)
        )))
    }
}

fn as_table(e: &Element) -> Result<&Table, DefError> {
    match &e.kind {
        Kind::Table(t) => Ok(t),
        _ => Err(DefError::Bad(format!(
            "\"{}\" is not a table: only a table is copied with its axes",
            e.title
        ))),
    }
}

impl Definition {
    /// Works out copying the map `from` onto my table `e`: the whole table, or only the cells of `block`. With `axes`,
    /// their breakpoints are written over mine where they differ (the whole table only; my axis must be stored in the
    /// image and as long as theirs); without, theirs are read at mine. Refused: values or axes in different units, a map
    /// of theirs whose reading rests on an open check (its values could be shown wrong), and whatever `set` refuses.
    pub fn copy_plan(
        &self,
        rom: &Rom,
        e: &Element,
        from: From,
        block: Option<Block>,
        axes: bool,
    ) -> Result<Plan, DefError> {
        let (mine, theirs) = (as_table(e)?, as_table(from.element)?);
        if let Some(check) = from.def.open_checks(from.element).first() {
            return Err(DefError::Bad(format!(
                "\"{}\" is not copied while check {check} is open: its values could be shown wrong",
                from.element.title
            )));
        }
        same_unit("the values", &theirs.z.units, &mine.z.units)?;
        for (side, t, m) in [(Side::X, &theirs.x, &mine.x), (Side::Y, &theirs.y, &mine.y)] {
            same_unit(
                &format!("the {} breakpoints", side.name()),
                from.def.axis_units(t),
                self.axis_units(m),
            )?;
        }
        let whole = Block::whole(&mine.z);
        let block = block.unwrap_or(whole);
        if block.bottom > whole.bottom || block.right > whole.right {
            return Err(DefError::Bad(format!(
                "the cells chosen are outside \"{}\" ({} rows, {} columns)",
                e.title, mine.z.rows, mine.z.cols
            )));
        }
        let their_points = [
            Points::of(from.def, from.rom, &theirs.x, theirs.z.cols)?,
            Points::of(from.def, from.rom, &theirs.y, theirs.z.rows)?,
        ];
        let my_points = [
            Points::of(self, rom, &mine.x, mine.z.cols)?,
            Points::of(self, rom, &mine.y, mine.z.rows)?,
        ];
        let same = [0, 1].map(|i| their_points[i].same(&my_points[i]));
        // the copy is tried on an image of its own
        let mut trial = rom.clone();
        let mut plan = Plan {
            how: match (same, axes) {
                ([true, true], _) => How::AsIs,
                (_, true) => How::WithAxes,
                _ => How::AtMine,
            },
            block,
            cells: Vec::new(),
            axes: Vec::new(),
            sharers: Vec::new(),
        };
        if plan.how == How::WithAxes {
            if block != whole {
                return Err(DefError::Bad(
                    "their axes come with the whole table, not with some of its cells".into(),
                ));
            }
            for (i, side) in [Side::X, Side::Y].into_iter().enumerate() {
                if !same[i] {
                    let a = self.axis_onto(&mut trial, e, side, &my_points[i], &their_points[i])?;
                    for k in 0..a.theirs.len() {
                        for s in self.axis_sharers(e, side, k)? {
                            if !plan.sharers.contains(&s.title) {
                                plan.sharers.push(s.title.clone());
                            }
                        }
                    }
                    plan.axes.push(a);
                }
            }
        }
        let (xs, ys) = if plan.how == How::AtMine {
            (
                their_points[0].places(&my_points[0], Side::X)?,
                their_points[1].places(&my_points[1], Side::Y)?,
            )
        } else {
            (
                (0..mine.z.cols).map(on).collect(),
                (0..mine.z.rows).map(on).collect(),
            )
        };
        let now = self.values(rom, &mine.z)?;
        let given = from.def.values(from.rom, &theirs.z)?;
        for r in block.top..=block.bottom {
            let mut row = Vec::new();
            for c in block.left..=block.right {
                let place = table::InUse { x: xs[c], y: ys[r] };
                // a corner of no weight is left out: a cell there that is no number does not spoil this one
                let value: f64 = place
                    .corners()
                    .iter()
                    .filter(|w| w.2 != 0.0)
                    .map(|&(r, c, w)| given[r][c] * w)
                    .sum();
                let (result, limited) = if value == now[r][c] {
                    (value, false)
                } else {
                    self.set_or_hold(&mut trial, &mine.z, r, c, value)
                        .map_err(|x| {
                            DefError::Bad(format!("{}: {x}", self.cell_name(rom, Some(mine), r, c)))
                        })?
                };
                row.push(Copied {
                    mine: now[r][c],
                    theirs: value,
                    result,
                    held: place.outside(),
                    limited,
                });
            }
            plan.cells.push(row);
        }
        Ok(plan)
    }

    /// Writes a copy worked out by `copy_plan` for `e` on this same image; returns the cells that changed. When anything
    /// is refused, nothing is written.
    pub fn copy_map(
        &self,
        rom: &mut Rom,
        e: &Element,
        plan: &Plan,
    ) -> Result<Vec<CellChange>, DefError> {
        let t = as_table(e)?;
        let mut new = rom.clone();
        for a in &plan.axes {
            let d = stored(e, t, a.side)?;
            for (i, v) in a.result.iter().enumerate() {
                let (r, c) = Self::axis_cell(d, i)?;
                self.set(&mut new, d, r, c, *v)?;
            }
        }
        let values = plan
            .cells
            .iter()
            .map(|row| row.iter().map(|c| c.result).collect())
            .collect();
        let changes = self.edit_cells(&mut new, e, plan.block, &Op::Values(values))?;
        *rom = new;
        Ok(changes)
    }

    /// Writes their breakpoints over my stored axis `side`, all of them, then checks that they still run one way and
    /// that no two became one in my cells.
    fn axis_onto(
        &self,
        rom: &mut Rom,
        e: &Element,
        side: Side,
        mine: &Points,
        theirs: &Points,
    ) -> Result<AxisCopy, DefError> {
        let bad = |why: String| {
            DefError::Bad(format!(
                "their {} axis cannot come over: {why}",
                side.name()
            ))
        };
        let d = stored(e, as_table(e)?, side)?;
        let Some(new) = &theirs.numbers else {
            return Err(bad("it has positions or labels, not numbers".into()));
        };
        let old = mine.numbers.clone().unwrap_or_default();
        if new.len() != old.len() {
            return Err(bad(format!(
                "it has {} breakpoints, this table {}",
                new.len(),
                old.len()
            )));
        }
        for (i, v) in new.iter().enumerate() {
            let (r, c) = Self::axis_cell(d, i)?;
            self.set(rom, d, r, c, *v)
                .map_err(|x| bad(format!("breakpoint {}: {x}", i + 1)))?;
        }
        let result = self.values(rom, d)?.concat();
        Breakpoints::new(result.clone()).map_err(|x| bad(format!("as my cells store it, {x}")))?;
        if let Some(i) =
            (1..new.len()).find(|&i| new[i] != new[i - 1] && result[i] == result[i - 1])
        {
            return Err(bad(format!(
                "breakpoints {i} and {} ({} and {}) would both be stored as {}",
                i + 1,
                said_num(new[i - 1], d.decimals),
                said_num(new[i], d.decimals),
                said_num(result[i], d.decimals)
            )));
        }
        Ok(AxisCopy {
            side,
            mine: old,
            theirs: new.clone(),
            result,
        })
    }

    /// `set`, and when `value` is past the definition's limits or the cell's own ends, the end nearest to it instead
    /// (true). Any other refusal stays one.
    fn set_or_hold(
        &self,
        rom: &mut Rom,
        d: &Data,
        r: usize,
        c: usize,
        value: f64,
    ) -> Result<(f64, bool), DefError> {
        let refused = match self.set(rom, d, r, c, value) {
            Ok(v) => return Ok((v, false)),
            Err(x) => x,
        };
        if !value.is_finite() {
            return Err(refused);
        }
        let mut ends: Vec<f64> = [d.min, d.max].into_iter().flatten().collect();
        if !d.cell.float {
            let math = self.math(rom, d)?;
            let (lo, hi) = d.cell.range();
            ends.extend([math.eval(lo as f64), math.eval(hi as f64)]);
        }
        ends.retain(|v| v.is_finite());
        ends.sort_by(|a, b| (a - value).abs().total_cmp(&(b - value).abs()));
        for end in ends {
            if let Ok(v) = self.set(rom, d, r, c, end) {
                return Ok((v, true));
            }
        }
        Err(refused)
    }
}

fn stored<'a>(e: &Element, t: &'a Table, side: Side) -> Result<&'a Data, DefError> {
    Definition::stored_axis(t, side).ok_or_else(|| {
        DefError::Bad(format!(
            "\"{}\" has no stored {} axis for their breakpoints to go to: copy it at my breakpoints instead",
            e.title,
            side.name()
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::def::Unchecked;
    use crate::expr::Expr;
    use crate::rom::Cell;

    fn data(address: u64, rows: usize, cols: usize, math: &str, units: &str) -> Data {
        Data {
            address,
            cell: Cell::U8,
            rows,
            cols,
            column_major: false,
            minor_stride_bits: 0,
            major_stride_bits: 0,
            math: Expr::parse(math).unwrap(),
            vars: vec![],
            units: units.into(),
            decimals: 1,
            min: None,
            max: None,
        }
    }

    fn el(title: &str, x: Axis, z: Data) -> Element {
        Element {
            id: None,
            title: title.into(),
            description: String::new(),
            categories: vec![],
            kind: Kind::Table(Table {
                x,
                y: Axis::Stored(data(0x08, 2, 1, "X", "load")),
                z,
            }),
            rests_on: vec![],
        }
    }

    /// Made up: Spark, 2 x 3 at 0x10, half a degree a step and 60 at most, its columns at the rpm stored at 0x00 (100
    /// a step), its rows at the load stored at 0x08. Dwell reads the same rpm.
    fn def() -> Definition {
        let rpm = || Axis::Stored(data(0x00, 1, 3, "X*100", "rpm"));
        let mut spark = data(0x10, 2, 3, "X/2", "deg");
        spark.max = Some(60.0);
        Definition {
            elements: vec![
                el("Spark", rpm(), spark),
                el("Dwell", rpm(), data(0x20, 2, 3, "X/10", "ms")),
            ],
            ..Default::default()
        }
    }

    fn image(rpm: [u8; 3], load: [u8; 2], spark: [u8; 6]) -> Rom {
        let mut b = vec![0u8; 0x30];
        b[..3].copy_from_slice(&rpm);
        b[0x08..0x0A].copy_from_slice(&load);
        b[0x10..0x16].copy_from_slice(&spark);
        Rom::new(b)
    }

    /// 1000, 2000, 4000 rpm by 20, 40 load; every cell 5 deg.
    fn mine() -> Rom {
        image([10, 20, 40], [20, 40], [10; 6])
    }

    fn plan(
        def: &Definition,
        rom: &Rom,
        theirs: &Rom,
        block: Option<Block>,
        axes: bool,
    ) -> Result<Plan, DefError> {
        let from = From {
            def,
            rom: theirs,
            element: &def.elements[0],
        };
        def.copy_plan(rom, &def.elements[0], from, block, axes)
    }

    fn results(p: &Plan) -> Vec<Vec<f64>> {
        let row = |r: &Vec<Copied>| r.iter().map(|c| c.result).collect();
        p.cells.iter().map(row).collect()
    }

    fn marks(p: &Plan, f: impl Fn(&Copied) -> bool) -> Vec<bool> {
        p.cells.iter().flatten().map(f).collect()
    }

    /// The same breakpoints: cell for cell, only the changed cells listed.
    #[test]
    fn the_same_breakpoints_copy_cell_for_cell() {
        let (def, mut rom) = (def(), mine());
        let theirs = image([10, 20, 40], [20, 40], [10, 21, 30, 40, 50, 60]);
        let p = plan(&def, &rom, &theirs, None, false).unwrap();
        assert_eq!(p.how, How::AsIs);
        assert_eq!(
            results(&p),
            vec![vec![5.0, 10.5, 15.0], vec![20.0, 25.0, 30.0]]
        );
        assert_eq!((p.changed(), p.held(), p.limited()), (5, 0, 0));
        assert_eq!(rom.bytes(), rom.original(), "a plan writes nothing");
        let ch = def.copy_map(&mut rom, &def.elements[0], &p).unwrap();
        assert_eq!(ch.len(), 5);
        assert_eq!(&rom.bytes()[0x10..0x16], &[10, 21, 30, 40, 50, 60]);
        // asked with its axes, there is nothing more to bring
        let p = plan(&def, &mine(), &theirs, None, true).unwrap();
        assert!(p.how == How::AsIs && p.axes.is_empty() && p.sharers.is_empty());
    }

    /// Their columns at 1000, 3000 and 5000 rpm, rows at 20 and 60 load, read at my 1000, 2000, 4000 and 20, 40. By
    /// hand: row 20 is 10, (10+20)/2 = 15, (20+30)/2 = 25; row 60 is 30, 35, 45 the same way, and my 40 is halfway
    /// between the two: 20, 25, 35.
    #[test]
    fn other_breakpoints_are_read_at_mine() {
        let (def, rom) = (def(), mine());
        let theirs = image([10, 30, 50], [20, 60], [20, 40, 60, 60, 80, 100]);
        let p = plan(&def, &rom, &theirs, None, false).unwrap();
        assert_eq!(p.how, How::AtMine);
        assert_eq!(
            results(&p),
            vec![vec![10.0, 15.0, 25.0], vec![20.0, 25.0, 35.0]]
        );
        assert_eq!((p.held(), p.limited()), (0, 0));
    }

    /// Their columns at 2000, 3000 and 4000 rpm: my 1000 is below them and takes the value at 2000, marked; the shared
    /// breakpoints read exactly theirs.
    #[test]
    fn outside_their_range_the_edge_is_held_and_marked() {
        let (def, rom) = (def(), mine());
        let theirs = image([20, 30, 40], [20, 40], [20, 40, 60, 60, 80, 100]);
        let p = plan(&def, &rom, &theirs, None, false).unwrap();
        assert_eq!(
            results(&p),
            vec![vec![10.0, 10.0, 30.0], vec![30.0, 30.0, 50.0]]
        );
        assert_eq!(
            marks(&p, |c| c.held),
            [true, false, false, true, false, false]
        );
        assert!(
            p.summary().contains("2 outside their range"),
            "{}",
            p.summary()
        );
    }

    /// 70 deg asked of a table that takes 60 at most: held at 60 and marked, both numbers kept. Past the cell's own
    /// end the same (200 in a byte at half a degree a step is 127.5).
    #[test]
    fn a_value_past_the_limit_is_held_and_both_numbers_kept() {
        let (mut def, mut rom) = (def(), mine());
        let theirs = image([10, 20, 40], [20, 40], [10, 10, 140, 10, 10, 120]);
        let p = plan(&def, &rom, &theirs, None, false).unwrap();
        let c = p.cells[0][2];
        assert_eq!((c.theirs, c.result, c.limited), (70.0, 60.0, true));
        assert_eq!(p.limited(), 1, "60 itself fits");
        def.copy_map(&mut rom, &def.elements[0], &p).unwrap();
        assert_eq!(&rom.bytes()[0x10..0x16], &[10, 10, 120, 10, 10, 120]);

        // their cells hold whole degrees
        let mut other = def.clone();
        for d in [&mut def, &mut other] {
            let Kind::Table(t) = &mut d.elements[0].kind else {
                panic!()
            };
            t.z.max = None;
        }
        let Kind::Table(t) = &mut other.elements[0].kind else {
            panic!()
        };
        t.z.math = Expr::parse("X").unwrap();
        let theirs = image([10, 20, 40], [20, 40], [200, 5, 5, 5, 5, 5]);
        let from = From {
            def: &other,
            rom: &theirs,
            element: &other.elements[0],
        };
        let p = def
            .copy_plan(&mine(), &def.elements[0], from, None, false)
            .unwrap();
        let c = p.cells[0][0];
        assert_eq!((c.theirs, c.result, c.limited), (200.0, 127.5, true));
        assert_eq!(p.changed(), 1);
    }

    /// Only the chosen cells change.
    #[test]
    fn only_the_chosen_cells() {
        let (def, mut rom) = (def(), mine());
        let theirs = image([10, 20, 40], [20, 40], [20, 22, 24, 26, 28, 30]);
        let b = Block::new((0, 1), (1, 1));
        let p = plan(&def, &rom, &theirs, Some(b), false).unwrap();
        def.copy_map(&mut rom, &def.elements[0], &p).unwrap();
        assert_eq!(&rom.bytes()[0x10..0x16], &[10, 22, 10, 10, 28, 10]);
        let out = Block::new((0, 1), (2, 1));
        assert!(plan(&def, &rom, &theirs, Some(out), false).is_err());
    }

    /// With their axes: breakpoints and values as theirs, the other table on those axes named; not for some cells
    /// only, and not where my axis would no longer run one way.
    #[test]
    fn the_axes_come_over_when_asked() {
        let (def, mut rom) = (def(), mine());
        // every new breakpoint is above all of mine: written one at a time they would not rise on the way
        let theirs = image([50, 60, 70], [20, 60], [20, 40, 60, 60, 80, 100]);
        let p = plan(&def, &rom, &theirs, None, true).unwrap();
        assert_eq!(p.how, How::WithAxes);
        assert_eq!(p.axes.len(), 2);
        assert_eq!(p.axes[0].result, vec![5000.0, 6000.0, 7000.0]);
        assert_eq!(p.sharers, vec!["Dwell".to_string()]);
        assert_eq!(p.held(), 0);
        def.copy_map(&mut rom, &def.elements[0], &p).unwrap();
        assert_eq!(&rom.bytes()[..3], &[50, 60, 70]);
        assert_eq!(&rom.bytes()[0x08..0x0A], &[20, 60]);
        assert_eq!(&rom.bytes()[0x10..0x16], &[20, 40, 60, 60, 80, 100]);

        let some = Block::new((0, 0), (0, 0));
        assert!(plan(&def, &mine(), &theirs, Some(some), true).is_err());
        let turned = image([50, 70, 60], [20, 60], [0; 6]);
        let x = plan(&def, &mine(), &turned, None, true).unwrap_err();
        assert!(x.to_string().contains("out of order"), "{x}");
        // read at mine it is refused too: nothing can be looked up along it
        assert!(plan(&def, &mine(), &turned, None, false).is_err());
    }

    /// Different units, of the values or of an axis, are refused; two spellings of one unit are not.
    #[test]
    fn different_units_are_refused() {
        let (def, rom) = (def(), mine());
        let ask = |change: &dyn Fn(&mut Table)| {
            let mut other = def.clone();
            let Kind::Table(t) = &mut other.elements[0].kind else {
                panic!()
            };
            change(t);
            let from = From {
                def: &other,
                rom: &rom,
                element: &other.elements[0],
            };
            def.copy_plan(&rom, &def.elements[0], from, None, false)
                .map_err(|x| x.to_string())
        };
        assert!(ask(&|t| t.z.units = "DEG ".into()).is_ok());
        let x = ask(&|t| t.z.units = "ms".into()).unwrap_err();
        assert!(x.contains("\"ms\"") && x.contains("\"deg\""), "{x}");
        assert!(ask(&|t| t.z.units.clear()).is_err());
        let x = ask(&|t| {
            let Axis::Stored(d) = &mut t.y else { panic!() };
            d.units = "kPa".into();
        })
        .unwrap_err();
        assert!(x.contains("row (y)"), "{x}");
        assert!(same_unit("x", "degC", "°C").is_ok());
    }

    /// Positions only cannot be read at breakpoints; as many positions on both sides are the same axis.
    #[test]
    fn positions_are_copied_only_onto_as_many_positions() {
        let (mut def, rom) = (def(), mine());
        let positions = |d: &mut Definition, n: usize| {
            let Kind::Table(t) = &mut d.elements[0].kind else {
                panic!()
            };
            t.x = Axis::Index(n);
            t.z.cols = n;
        };
        positions(&mut def, 3);
        let theirs = image([1, 2, 3], [20, 40], [20, 22, 24, 26, 28, 30]);
        assert_eq!(
            plan(&def, &rom, &theirs, None, false).unwrap().how,
            How::AsIs
        );
        let mut other = def.clone();
        positions(&mut other, 2);
        let from = From {
            def: &other,
            rom: &theirs,
            element: &other.elements[0],
        };
        let x = def
            .copy_plan(&rom, &def.elements[0], from, None, false)
            .unwrap_err();
        assert!(x.to_string().contains("positions or labels"), "{x}");
    }

    /// A map resting on an open check is copied neither from nor to (ICA-199), and nothing is written.
    #[test]
    fn a_map_on_an_open_check_is_refused_both_ways() {
        let good = def();
        let mut gated = def();
        gated.elements[0].rests_on = vec![Unchecked::LinkedFormula];
        let (rom, theirs) = (mine(), image([10, 20, 40], [20, 40], [20; 6]));
        for (to, of) in [(&good, &gated), (&gated, &good)] {
            let from = From {
                def: of,
                rom: &theirs,
                element: &of.elements[0],
            };
            let x = to
                .copy_plan(&rom, &to.elements[0], from, None, false)
                .unwrap_err();
            assert!(x.to_string().contains("is open"), "{x}");
        }
    }
}
