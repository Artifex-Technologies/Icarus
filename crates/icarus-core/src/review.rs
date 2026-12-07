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
    for (e, _) in def.elements.iter().zip(&hit).filter(|(_, h)| **h) {
        maps.push(row(def, &original, rom, e, em_hit[index_of(def, e)]));
    }
    let total: usize = changes.iter().map(|r| r.len()).sum();
    let outside_bytes = changes
        .iter()
        .map(|r| {
            let covered = (r.start..r.end)
                .filter(|b| !def.covering(*b..*b + 1).is_empty())
                .count();
            r.len() - covered
        })
        .sum::<usize>()
        .min(total);
    Review {
        maps,
        outside_bytes,
        places: changes.len(),
        unverified: !verified,
    }
}

fn index_of(def: &Definition, e: &Element) -> usize {
    def.elements
        .iter()
        .position(|x| std::ptr::eq(x, e))
        .unwrap_or(0)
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
                for (i, (ra, rb)) in a.iter().zip(&b).enumerate() {
                    for (j, (x, y)) in ra.iter().zip(rb).enumerate() {
                        if x.to_bits() != y.to_bits() {
                            r.cells.push(CellRow {
                                row: i,
                                col: j,
                                old: *x,
                                new: *y,
                                percent: percent(*x, *y),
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

impl MapRow {
    /// The map in one line: how many cells, the first change old to new and its percent.
    pub fn line(&self) -> String {
        match (self.cells.first(), &self.other) {
            (Some(c), _) => {
                let p = c.percent.map_or(String::new(), |p| format!(" ({p:+.1}%)"));
                format!(
                    "{}: {} cell(s) changed, e.g. row {} column {}: {} to {} {}{p}",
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
        // nothing changed: nothing listed
        let clean = Rom::new(vec![0; 0x40]);
        assert!(build(&def, &clean, &held, true).maps.is_empty());
    }
}
