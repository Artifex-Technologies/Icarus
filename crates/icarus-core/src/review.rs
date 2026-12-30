//! The Review list (ICA-140): before a save for a module, every changed map from old to new, with the percent, built
//! from `Rom::changes` (the bytes that differ from the image as read), plus what to know: an emissions-classified map
//! among them (ICA-135) and a definition whose limits I have not verified.

use crate::def::{fmt_num, Definition, Element, Kind};
use crate::rom::Rom;

/// One cell's change, in the definition's units.
#[derive(Clone, Debug, PartialEq)]
pub struct CellRow {
    pub row: usize,
    pub col: usize,
    pub old: f64,
    pub new: f64,
    /// (new - old) / |old| * 100; None when old is 0.
    pub percent: Option<f64>,
    /// It sticks out from its neighbors (`odd_cells`): maybe a typing slip.
    pub odd: bool,
}

/// One changed map.
#[derive(Clone, Debug, PartialEq)]
pub struct MapRow {
    pub title: String,
    pub units: String,
    pub decimals: u8,
    /// The cells that changed (empty for a map whose axis or linked value changed, or a switch).
    pub cells: Vec<CellRow>,
    /// What changed when there are no cells to show: "switch", "an axis or a linked value".
    pub other: Option<String>,
    /// The element reads bytes classified as emissions equipment or monitoring (ICA-135).
    pub emissions: bool,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Review {
    pub maps: Vec<MapRow>,
    /// Changed bytes no map of the definition reads.
    pub outside_bytes: usize,
    /// The number of byte ranges changed (`Rom::changes`).
    pub places: usize,
    /// The definition's limits are not verified by me (by its hash): trust them no further than you checked them.
    pub unverified: bool,
}

fn percent(old: f64, new: f64) -> Option<f64> {
    (old != 0.0 && old.is_finite() && new.is_finite()).then(|| (new - old) / old.abs() * 100.0)
}

/// The changed cells of a map that stick out from the cells around them far more than those differ among themselves
/// (ICA-281): a value typed ten times too high, a cell pasted in the wrong place. It only points at them.
///
/// A cell does when it lies outside the range of its neighbors (the eight around it, or two to each side in a map of one
/// row or column) by more than twice that range and more than a twentieth of the whole map's; one other cell that sticks out
/// the same way beside it does not hide it. A real step, such as a limiter's row, has its like beside it and is within the
/// range. A cell that stuck out as far before the change is the tune's own shape and is not named.
pub fn odd_cells(old: &[Vec<f64>], new: &[Vec<f64>]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for (r, row) in new.iter().enumerate() {
        for (c, v) in row.iter().enumerate() {
            let was = old.get(r).and_then(|o| o.get(c));
            if was.is_none_or(|w| w.to_bits() == v.to_bits()) {
                continue;
            }
            if sticks_out(new, r, c) && !sticks_out(old, r, c) {
                out.push((r, c));
            }
        }
    }
    out
}

fn sticks_out(z: &[Vec<f64>], r: usize, c: usize) -> bool {
    let Some(&v) = z.get(r).and_then(|x| x.get(c)).filter(|v| v.is_finite()) else {
        return false;
    };
    let line = z.len() == 1 || z.iter().all(|x| x.len() == 1);
    let reach = if line { 2 } else { 1 };
    let around = |r0: usize, c0: usize| {
        let rows = r0.saturating_sub(reach)..=r0 + reach;
        rows.flat_map(move |i| (c0.saturating_sub(reach)..=c0 + reach).map(move |j| (i, j)))
            .filter(move |at| *at != (r0, c0))
    };
    let mut near: Vec<f64> = around(r, c)
        .filter_map(|(i, j)| z.get(i)?.get(j).copied())
        .filter(|x| x.is_finite())
        .collect();
    near.sort_by(f64::total_cmp);
    if near.len() < 2 {
        return false;
    }
    let (mut lo, mut hi) = (near[0], near[near.len() - 1]);
    if near.len() == 8 {
        // one of the eight may be a slip too: the one farthest out on this cell's side is left out
        if v > near[4] {
            hi = near[6];
        } else {
            lo = near[1];
        }
    }
    let out = (v - hi).max(lo - v);
    let (least, most) = z
        .iter()
        .enumerate()
        .flat_map(|(i, x)| x.iter().enumerate().map(move |(j, x)| ((i, j), *x)))
        .filter(|(at, x)| *at != (r, c) && x.is_finite())
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), (_, x)| {
            (a.min(x), b.max(x))
        });
    // (in a flat map any change is the only one there is: a twentieth of the value itself)
    let whole = if most > least {
        most - least
    } else {
        most.abs()
    };
    out > 0.0 && out > 2.0 * (hi - lo) && out > whole / 20.0
}

/// The Review of `rom`'s edits against `def`. `emissions` are the byte ranges classified for the image
/// (`emissions::held`); `verified` whether the definition's hash is one I verified.
pub fn build(
    def: &Definition,
    rom: &Rom,
    emissions: &[std::ops::Range<usize>],
    verified: bool,
) -> Review {
    let changes = rom.changes();
    let original = Rom::new(rom.original().to_vec());
    let hit = def.covered(&changes);
    let em_hit = if emissions.is_empty() {
        vec![false; def.elements.len()]
    } else {
        // an element is an emissions one for the Review when it reads any classified byte it also changed
        let touched = crate::emissions::touched_in(emissions, &changes);
        def.covered(&touched)
    };
    let mut maps = Vec::new();
    for (i, e) in def.elements.iter().enumerate().filter(|(i, _)| hit[*i]) {
        maps.push(row(def, &original, rom, e, em_hit[i]));
    }
    let outside_bytes = def.unread_len(&changes);
    Review {
        maps,
        outside_bytes,
        places: changes.len(),
        unverified: !verified,
    }
}

fn row(def: &Definition, old: &Rom, new: &Rom, e: &Element, emissions: bool) -> MapRow {
    let mut r = MapRow {
        title: e.title.clone(),
        units: String::new(),
        decimals: 0,
        cells: vec![],
        other: None,
        emissions,
    };
    match &e.kind {
        Kind::Table(crate::def::Table { z: d, .. }) | Kind::Constant(d) => {
            r.units = d.units.clone();
            r.decimals = d.decimals;
            if let (Ok(a), Ok(b)) = (def.values(old, d), def.values(new, d)) {
                let odd = odd_cells(&a, &b);
                for (i, (ra, rb)) in a.iter().zip(&b).enumerate() {
                    for (j, (x, y)) in ra.iter().zip(rb).enumerate() {
                        if x.to_bits() != y.to_bits() {
                            r.cells.push(CellRow {
                                row: i,
                                col: j,
                                old: *x,
                                new: *y,
                                percent: percent(*x, *y),
                                odd: odd.contains(&(i, j)),
                            });
                        }
                    }
                }
            }
            if r.cells.is_empty() {
                r.other = Some("an axis or a value the map's formula uses".into());
            }
        }
        Kind::Flag(_) => r.other = Some("a switch".into()),
    }
    r
}

impl CellRow {
    /// "row 3 column 5", counted from 1.
    pub fn place(&self) -> String {
        format!("row {} column {}", self.row + 1, self.col + 1)
    }
}

impl MapRow {
    /// The changed cells that stick out from their neighbors (`odd_cells`).
    pub fn odd(&self) -> Vec<&CellRow> {
        self.cells.iter().filter(|c| c.odd).collect()
    }

    /// The map in one line: how many cells, the first change old to new and its percent.
    pub fn line(&self) -> String {
        match (self.cells.first(), &self.other) {
            (Some(c), _) => {
                let odd = match self.odd().as_slice() {
                    [] => String::new(),
                    [c] => format!("; {} sticks out from the cells around it", c.place()),
                    [c, ..] => format!(
                        "; {} cells stick out from those around them, e.g. {}",
                        self.odd().len(),
                        c.place()
                    ),
                };
                let p = c.percent.map_or(String::new(), |p| format!(" ({p:+.1}%)"));
                format!(
                    "{}: {} cell(s) changed, e.g. row {} column {}: {} to {} {}{p}{odd}",
                    self.title,
                    self.cells.len(),
                    c.row + 1,
                    c.col + 1,
                    fmt_num(c.old, self.decimals),
                    fmt_num(c.new, self.decimals),
                    self.units
                )
            }
            (None, Some(o)) => format!("{}: {o} changed", self.title),
            (None, None) => self.title.clone(),
        }
    }
}

impl Review {
    /// The lines kept as the note in a version file: one per map, then what to know.
    pub fn note_lines(&self) -> Vec<String> {
        let mut v: Vec<String> = self.maps.iter().map(|m| m.line()).collect();
        if self.outside_bytes > 0 {
            v.push(format!(
                "{} byte(s) no map of the definition reads",
                self.outside_bytes
            ));
        }
        if self.unverified {
            v.push("the definition's limits were not verified".into());
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emissions::test_def;

    #[test]
    fn the_review_is_built_from_the_changes() {
        let def = test_def(true, "Valve");
        let mut rom = Rom::new(vec![0; 0x40]);
        rom.put(0x10, &[100, 50]).unwrap();
        let mut rom = Rom::new(rom.bytes().to_vec());
        let spark = def.element("Spark").unwrap();
        let crate::def::Kind::Table(t) = &spark.kind else {
            panic!()
        };
        def.set(&mut rom, &t.z, 0, 1, 20.0).unwrap();
        let v = def.element("Valve").unwrap();
        let crate::def::Kind::Table(vt) = &v.kind else {
            panic!()
        };
        def.set(&mut rom, &vt.z, 0, 0, 110.0).unwrap();
        // a byte no map reads
        rom.put(0x3F, &[1]).unwrap();
        let held = crate::emissions::classify(&def);
        let r = build(&def, &rom, &held, false);
        assert_eq!(r.places, 3);
        assert_eq!(r.maps.len(), 2);
        let valve = r.maps.iter().find(|m| m.title == "Valve").unwrap();
        assert!(valve.emissions);
        assert_eq!(valve.cells[0].old, 100.0);
        assert_eq!(valve.cells[0].new, 110.0);
        assert_eq!(valve.cells[0].percent, Some(10.0));
        let sp = r.maps.iter().find(|m| m.title == "Spark").unwrap();
        assert!(!sp.emissions);
        assert_eq!(sp.cells.len(), 1);
        assert_eq!(sp.cells[0].percent, None, "from 0 there is no percent");
        assert_eq!(r.outside_bytes, 1);
        assert!(r.unverified);
        assert!(valve.line().contains("100 to 110") && valve.line().contains("+10.0%"));
        let lines = r.note_lines();
        assert!(lines.iter().any(|l| l.contains("not verified")));
        // verified: no flag
        assert!(!build(&def, &rom, &held, true).unverified);
        // many changed bytes outside every map are counted by the merged spans, not byte by byte
        let mut big = Rom::new(vec![0; 0x40]);
        big.put(0x34, &[1; 0x0C]).unwrap();
        big.put(0x10, &[7]).unwrap();
        let r = build(&def, &big, &held, true);
        assert_eq!(r.outside_bytes, 0x0C);
        assert_eq!(r.maps.len(), 1);
        // nothing changed: nothing listed
        let clean = Rom::new(vec![0; 0x40]);
        assert!(build(&def, &clean, &held, true).maps.is_empty());
    }

    /// ICA-281: a slip in one cell of a smooth map is named, beside another one too; a real step and a smooth change are not.
    #[test]
    fn a_cell_that_sticks_out_is_named_and_a_real_step_is_not() {
        let smooth: Vec<Vec<f64>> = (0..8)
            .map(|r| (0..10).map(|c| 10.0 + r as f64 * 2.0 + c as f64).collect())
            .collect();
        let with = |cells: &[(usize, usize, f64)]| {
            let mut z = smooth.clone();
            for (r, c, v) in cells {
                z[*r][*c] = *v;
            }
            odd_cells(&smooth, &z)
        };
        // ten times too high: inside, at an edge and in a corner
        for (r, c) in [(3, 4), (0, 5), (7, 9), (4, 0)] {
            assert_eq!(with(&[(r, c, smooth[r][c] * 10.0)]), [(r, c)]);
        }
        assert_eq!(with(&[(3, 4, 200.0), (3, 5, 210.0)]), [(3, 4), (3, 5)]);
        assert_eq!(with(&[(3, 4, 0.0)]), [(3, 4)], "too low");
        // a tuner's own step is no slip: one more than its neighbors
        assert!(with(&[(3, 4, 21.0)]).is_empty());
        // a limiter's row, and the last columns cut
        let mut cut = smooth.clone();
        cut[6] = vec![0.0; 10];
        assert!(odd_cells(&smooth, &cut).is_empty(), "a row");
        let mut cut = smooth.clone();
        for row in &mut cut {
            row[8] = 300.0;
            row[9] = 300.0;
        }
        assert!(odd_cells(&smooth, &cut).is_empty(), "two columns");
        // the whole map up ten percent
        let up: Vec<Vec<f64>> = smooth
            .iter()
            .map(|r| r.iter().map(|v| v * 1.1).collect())
            .collect();
        assert!(odd_cells(&smooth, &up).is_empty());
        // odd before the change: the tune's own shape
        let mut spiky = smooth.clone();
        spiky[3][4] = 200.0;
        let mut more = spiky.clone();
        more[3][4] = 205.0;
        assert!(odd_cells(&spiky, &more).is_empty());
        // a curve: its rounded top is not odd, a slip on it is
        let curve = vec![vec![80.0, 90.0, 98.0, 100.0, 98.0, 90.0, 80.0]];
        let mut slip = curve.clone();
        slip[0][3] = 101.0;
        assert!(odd_cells(&curve, &slip).is_empty());
        slip[0][3] = 1000.0;
        assert_eq!(odd_cells(&curve, &slip), [(0, 3)]);
        // a flat map: a small change is not, a large one is
        let flat = vec![vec![50.0; 5]; 5];
        let mut z = flat.clone();
        z[2][2] = 51.0;
        assert!(odd_cells(&flat, &z).is_empty());
        z[2][2] = 500.0;
        assert_eq!(odd_cells(&flat, &z), [(2, 2)]);
    }

    /// ICA-281: the Review's line names the cell, by row and column from 1.
    #[test]
    fn the_review_line_names_the_odd_cell() {
        let cell = |row, odd| CellRow {
            row,
            col: 1,
            old: 1.0,
            new: 10.0,
            percent: percent(1.0, 10.0),
            odd,
        };
        let mut m = MapRow {
            title: "Fuel".into(),
            units: String::new(),
            decimals: 0,
            cells: vec![cell(0, false), cell(2, true)],
            other: None,
            emissions: false,
        };
        assert!(m
            .line()
            .ends_with("; row 3 column 2 sticks out from the cells around it"));
        m.cells[0].odd = true;
        assert!(m.line().contains("2 cells stick out"), "{}", m.line());
        m.cells.iter_mut().for_each(|c| c.odd = false);
        assert!(!m.line().contains("stick"));
    }
}
