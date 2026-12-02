//! The edits made to one image, in order (ICA-137): each with its time, the element, the cells and their values before
//! and after, and the bytes it changed; undone and redone in turn, or one taken back alone when no later edit touched
//! its bytes. It is kept in memory for the session the image is open, never in a file: what is worth keeping is kept as
//! a version (`version`) or a saved image, and a history of an image from my vehicle could never land anywhere, a
//! repository included.
//!
//! An edit is made by the caller through `Definition::set`, `step`, `set_flag` or `edit_cells`, with their refusals;
//! the history only puts bytes back as they were before or after an edit it saw, and refuses when they are no longer
//! what it kept (something else changed them since).

use crate::block::CellChange;
use crate::def::{DefError, Definition, Element, Kind, Table};
use crate::rom::{self, Rom};

/// One edit: when, of what, its cells' values before and after, and its bytes.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// As the caller gave it (the window: the local time).
    pub time: String,
    /// The element's title, or "the image" for an edit of no one element (every edit back to stock, a version taken
    /// as the edits).
    pub element: String,
    /// The edit in a few words ("add 1.0 deg", "paste", "back to stock").
    pub what: String,
    /// The element's cells it changed (none for a switch, or an edit of no one element).
    pub cells: Vec<CellChange>,
    patches: Vec<Patch>,
}

#[derive(Clone, Debug, PartialEq)]
struct Patch {
    at: usize,
    before: Vec<u8>,
    after: Vec<u8>,
}

impl Entry {
    /// How many bytes it changed.
    pub fn bytes(&self) -> usize {
        self.patches.iter().map(|p| p.after.len()).sum()
    }

    /// The bytes it changed, as ranges of the image.
    pub fn ranges(&self) -> Vec<std::ops::Range<usize>> {
        self.patches
            .iter()
            .map(|p| p.at..p.at + p.after.len())
            .collect()
    }

    fn touches(&self, other: &Entry) -> bool {
        self.patches.iter().any(|a| {
            other
                .patches
                .iter()
                .any(|b| a.at < b.at + b.after.len() && b.at < a.at + a.after.len())
        })
    }

    /// Whether the image holds this entry's bytes as they were after it (`after`) or before it.
    fn holds(&self, rom: &Rom, after: bool) -> bool {
        self.patches.iter().all(|p| {
            let want = if after { &p.after } else { &p.before };
            rom.bytes().get(p.at..p.at + want.len()) == Some(want.as_slice())
        })
    }

    fn put(&self, rom: &mut Rom, after: bool) -> Result<(), DefError> {
        for p in &self.patches {
            rom.put(p.at, if after { &p.after } else { &p.before })?;
        }
        Ok(())
    }

    fn name(&self) -> String {
        format!("\"{}\" of {}", self.what, self.element)
    }
}

/// An image's edits this session, the last at the end, and those undone (to redo, the next last).
#[derive(Clone, Debug, Default)]
pub struct History {
    done: Vec<Entry>,
    undone: Vec<Entry>,
    /// How many times the image has been changed through this history: one more at each edit kept, undo, redo and
    /// take-back.
    revision: u64,
}

impl History {
    /// A number that changes whenever the image is changed through this history (and only then): what a summary of
    /// the edits is worked out again by, rather than at every frame.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The edits, oldest first.
    pub fn entries(&self) -> &[Entry] {
        &self.done
    }

    /// The edit a redo would make again.
    pub fn next_redo(&self) -> Option<&Entry> {
        self.undone.last()
    }

    /// Makes `edit` on `rom` and keeps it as one entry, the cells of `e` (when it has cells) compared before and after.
    /// When the edit fails, the image is put back as it was and nothing is kept; an edit that changes no byte is not
    /// kept either. A new edit ends what could be redone. Returns whether one was kept.
    pub fn record(
        &mut self,
        def: &Definition,
        rom: &mut Rom,
        e: Option<&Element>,
        what: &str,
        time: &str,
        edit: impl FnOnce(&mut Rom) -> Result<(), DefError>,
    ) -> Result<bool, DefError> {
        let before = rom.bytes().to_vec();
        let values = |rom: &Rom| match e.map(|e| &e.kind) {
            Some(Kind::Table(Table { z: d, .. }) | Kind::Constant(d)) => def.values(rom, d).ok(),
            _ => None,
        };
        let old = values(rom);
        if let Err(x) = edit(rom) {
            rom.load_edits(&before)?;
            return Err(x);
        }
        let patches: Vec<Patch> = rom::diff(&before, rom.bytes())
            .into_iter()
            .map(|r| Patch {
                at: r.start,
                before: before[r.clone()].to_vec(),
                after: rom.bytes()[r].to_vec(),
            })
            .collect();
        if patches.is_empty() {
            return Ok(false);
        }
        let cells = match (old, values(rom)) {
            (Some(a), Some(b)) => a
                .iter()
                .zip(&b)
                .enumerate()
                .flat_map(|(r, (ra, rb))| {
                    ra.iter()
                        .zip(rb)
                        .enumerate()
                        .filter(|(_, (x, y))| x != y)
                        .map(move |(c, (x, y))| CellChange {
                            row: r,
                            col: c,
                            old: *x,
                            new: *y,
                        })
                })
                .collect(),
            _ => Vec::new(),
        };
        self.done.push(Entry {
            time: time.into(),
            element: e.map_or("the image".into(), |e| e.title.clone()),
            what: what.into(),
            cells,
            patches,
        });
        self.undone.clear();
        self.revision += 1;
        Ok(true)
    }

    /// Takes back the last edit: its bytes as they were before it. Returns it.
    pub fn undo(&mut self, rom: &mut Rom) -> Result<&Entry, DefError> {
        let e = self
            .done
            .last()
            .ok_or_else(|| DefError::Bad("nothing to undo".into()))?;
        if !e.holds(rom, true) {
            return Err(DefError::Bad(format!(
                "{} is not undone: its bytes have changed since another way",
                e.name()
            )));
        }
        e.put(rom, false)?;
        let e = self.done.pop().expect("checked above");
        self.undone.push(e);
        self.revision += 1;
        Ok(self.undone.last().expect("pushed"))
    }

    /// Makes the last edit undone again. Returns it.
    pub fn redo(&mut self, rom: &mut Rom) -> Result<&Entry, DefError> {
        let e = self
            .undone
            .last()
            .ok_or_else(|| DefError::Bad("nothing to redo".into()))?;
        if !e.holds(rom, false) {
            return Err(DefError::Bad(format!(
                "{} is not redone: its bytes have changed since another way",
                e.name()
            )));
        }
        e.put(rom, true)?;
        let e = self.undone.pop().expect("checked above");
        self.done.push(e);
        self.revision += 1;
        Ok(self.done.last().expect("pushed"))
    }

    /// Takes back edit `i` alone, the edits after it kept: refused, with the reason, when a later edit changed any of
    /// its bytes (taking it back would undo part of that one too). Kept as an edit of its own, so it can be undone.
    pub fn revert(&mut self, rom: &mut Rom, i: usize, time: &str) -> Result<&Entry, DefError> {
        let e = self
            .done
            .get(i)
            .ok_or_else(|| DefError::Bad("that edit is no longer in the history".into()))?;
        if let Some(later) = self.done[i + 1..].iter().find(|l| l.touches(e)) {
            return Err(DefError::Bad(format!(
                "{} is not taken back alone: a later edit, {}, changed some of the same bytes; undo back to it \
                 instead",
                e.name(),
                later.name()
            )));
        }
        if !e.holds(rom, true) {
            return Err(DefError::Bad(format!(
                "{} is not taken back: its bytes have changed since another way",
                e.name()
            )));
        }
        let back = Entry {
            time: time.into(),
            element: e.element.clone(),
            what: format!("take back \"{}\"", e.what),
            cells: e
                .cells
                .iter()
                .map(|c| CellChange {
                    row: c.row,
                    col: c.col,
                    old: c.new,
                    new: c.old,
                })
                .collect(),
            patches: e
                .patches
                .iter()
                .map(|p| Patch {
                    at: p.at,
                    before: p.after.clone(),
                    after: p.before.clone(),
                })
                .collect(),
        };
        back.put(rom, true)?;
        self.done.push(back);
        self.undone.clear();
        self.revision += 1;
        Ok(self.done.last().expect("pushed"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::block::{Block, Op};
    use crate::def::{Axis, Data};
    use crate::expr::Expr;
    use crate::rom::Cell;

    /// A made-up 2 x 2 map at 0x00, half a degree a step (10, 15 / 20, 25 deg), and a switch at 0x08.
    fn fixture() -> (Definition, Rom) {
        let def = Definition {
            elements: vec![Element {
                id: None,
                title: "Spark".into(),
                description: String::new(),
                categories: vec![],
                kind: Kind::Table(Table {
                    x: Axis::Index(2),
                    y: Axis::Index(2),
                    z: Data {
                        address: 0,
                        cell: Cell::U8,
                        rows: 2,
                        cols: 2,
                        column_major: false,
                        minor_stride_bits: 0,
                        major_stride_bits: 0,
                        math: Expr::parse("X/2").unwrap(),
                        vars: vec![],
                        units: "deg".into(),
                        decimals: 1,
                        min: None,
                        max: None,
                    },
                }),
                rests_on: vec![],
            }],
            ..Default::default()
        };
        let mut img = vec![0u8; 0x10];
        img[..4].copy_from_slice(&[20, 30, 40, 50]);
        (def, Rom::new(img))
    }

    fn edit(h: &mut History, def: &Definition, rom: &mut Rom, b: Block, op: Op) -> bool {
        let e = &def.elements[0];
        let what = op.describe(match &e.kind {
            Kind::Table(t) => &t.z,
            _ => panic!(),
        });
        h.record(def, rom, Some(e), &what, "10:00:00", |rom| {
            def.edit_cells(rom, e, b, &op).map(|_| ())
        })
        .unwrap()
    }

    /// Undo and redo in turn: each edit one entry (its cells and values before and after), undone to the bytes before
    /// it and redone to those after; a new edit ends what could be redone; an edit that changes nothing is not kept,
    /// nor one refused.
    #[test]
    fn edits_are_undone_and_redone_in_turn() {
        let (def, mut rom) = fixture();
        let mut h = History::default();
        assert!(edit(
            &mut h,
            &def,
            &mut rom,
            Block::new((0, 0), (0, 1)),
            Op::Add(1.0)
        ));
        assert!(edit(
            &mut h,
            &def,
            &mut rom,
            Block::new((1, 1), (1, 1)),
            Op::Set(30.0)
        ));
        let e = &h.entries()[0];
        assert_eq!(
            (
                e.element.as_str(),
                e.what.as_str(),
                e.time.as_str(),
                e.bytes()
            ),
            ("Spark", "add 1.0 deg", "10:00:00", 2)
        );
        assert_eq!(
            e.cells,
            vec![
                CellChange {
                    row: 0,
                    col: 0,
                    old: 10.0,
                    new: 11.0
                },
                CellChange {
                    row: 0,
                    col: 1,
                    old: 15.0,
                    new: 16.0
                }
            ]
        );
        assert_eq!(&rom.bytes()[..4], &[22, 32, 40, 60]);
        assert_eq!(h.undo(&mut rom).unwrap().what, "set to 30.0 deg");
        assert_eq!(&rom.bytes()[..4], &[22, 32, 40, 50]);
        h.undo(&mut rom).unwrap();
        assert!(rom.changes().is_empty());
        assert!(h.undo(&mut rom).is_err(), "nothing left to undo");
        // every change through the history, and only those, moves its revision (2 edits, 2 undos)
        assert_eq!(h.revision(), 4);
        h.redo(&mut rom).unwrap();
        assert_eq!(&rom.bytes()[..4], &[22, 32, 40, 50]);
        assert_eq!(h.next_redo().unwrap().what, "set to 30.0 deg");
        assert!(edit(
            &mut h,
            &def,
            &mut rom,
            Block::new((1, 0), (1, 0)),
            Op::Step(1)
        ));
        assert!(h.next_redo().is_none(), "a new edit ends the redo");
        assert!(
            !edit(
                &mut h,
                &def,
                &mut rom,
                Block::new((0, 0), (0, 0)),
                Op::Set(11.0)
            ),
            "the same value: nothing kept"
        );
        let e = &def.elements[0];
        assert!(h
            .record(&def, &mut rom, Some(e), "add", "10:00:01", |rom| def
                .edit_cells(rom, e, Block::new((0, 0), (1, 1)), &Op::Add(200.0))
                .map(|_| ()))
            .is_err());
        assert_eq!(h.entries().len(), 2, "a refused edit is not kept");
        assert_eq!(&rom.bytes()[..4], &[22, 32, 41, 50]);
        assert_eq!(
            h.revision(),
            6,
            "a redo and an edit; nothing for an edit not kept or refused"
        );
    }

    /// One edit taken back alone, the later ones kept, as an edit of its own (so it is undone in turn); refused, saying
    /// which, when a later edit changed any of the same bytes.
    #[test]
    fn one_edit_is_taken_back_alone_unless_a_later_one_touched_its_bytes() {
        let (def, mut rom) = fixture();
        let mut h = History::default();
        edit(
            &mut h,
            &def,
            &mut rom,
            Block::new((0, 0), (0, 0)),
            Op::Set(12.0),
        );
        edit(
            &mut h,
            &def,
            &mut rom,
            Block::new((1, 0), (1, 1)),
            Op::Add(2.0),
        );
        edit(
            &mut h,
            &def,
            &mut rom,
            Block::new((0, 0), (0, 1)),
            Op::Step(1),
        );
        assert_eq!(&rom.bytes()[..4], &[25, 31, 44, 54]);
        let err = h.revert(&mut rom, 0, "10:01:00").unwrap_err().to_string();
        assert_eq!(
            err,
            "\"set to 12.0 deg\" of Spark is not taken back alone: a later edit, \"up 1 step(s)\" of Spark, changed \
             some of the same bytes; undo back to it instead"
        );
        assert_eq!(&rom.bytes()[..4], &[25, 31, 44, 54], "nothing changed");
        let back = h.revert(&mut rom, 1, "10:01:00").unwrap();
        assert_eq!(back.what, "take back \"add 2.0 deg\"");
        assert_eq!(
            back.cells[0],
            CellChange {
                row: 1,
                col: 0,
                old: 22.0,
                new: 20.0
            }
        );
        assert_eq!(&rom.bytes()[..4], &[25, 31, 40, 50], "the later step kept");
        assert_eq!(h.entries().len(), 4);
        h.undo(&mut rom).unwrap();
        assert_eq!(&rom.bytes()[..4], &[25, 31, 44, 54]);
    }

    /// An edit of no one element (every edit back to stock) is kept and undone like any; the history refuses to put
    /// back bytes that something else changed since.
    #[test]
    fn back_to_stock_is_undone_and_bytes_changed_elsewhere_are_not_overwritten() {
        let (def, mut rom) = fixture();
        let mut h = History::default();
        edit(
            &mut h,
            &def,
            &mut rom,
            Block::new((0, 0), (1, 1)),
            Op::Add(1.0),
        );
        h.record(&def, &mut rom, None, "back to stock", "10:02:00", |rom| {
            rom.revert();
            Ok(())
        })
        .unwrap();
        assert!(rom.changes().is_empty());
        assert_eq!(h.entries()[1].element, "the image");
        assert!(h.entries()[1].cells.is_empty());
        h.undo(&mut rom).unwrap();
        assert_eq!(&rom.bytes()[..4], &[22, 32, 42, 52]);
        rom.revert();
        let err = h.undo(&mut rom).unwrap_err().to_string();
        assert!(
            err.contains("its bytes have changed since another way"),
            "{err}"
        );
        assert!(rom.changes().is_empty(), "nothing put back over them");
    }
}
