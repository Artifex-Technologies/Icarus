//! A definition: what the numbers in a ROM mean. Each element names a place in the image (a table, a single value, or a flag
//! bit), how its numbers are stored, and the formula from stored number to real unit. The same model is filled from a TunerPro
//! `.xdf` (see `xdf`) and an ASAM `.a2l` (see `a2l`); `load` reads either.

use crate::expr::{Expr, ExprError};
use crate::rom::{Cell, Rom, RomError};
use crate::table::{Breakpoints, Ends, Map, TableError};
use std::fmt;
use std::path::Path;

/// A parsed definition and what was left out of it, each with the reason.
#[derive(Debug)]
pub struct Parsed {
    pub definition: Definition,
    pub skipped: Vec<String>,
}

/// Reads a definition file: a TunerPro `.xdf` or an ASAM `.a2l`, told apart by what the file holds (XML, or ASAP2's
/// `/begin` blocks) rather than by its name. Errors do not repeat the path.
pub fn load(path: &Path) -> Result<Parsed, DefError> {
    let bytes = std::fs::read(path).map_err(|e| DefError::Missing(e.to_string()))?;
    parse_any(&bytes)
}

/// `load` for bytes already read.
pub fn parse_any(bytes: &[u8]) -> Result<Parsed, DefError> {
    // A2L files are often Latin-1 rather than UTF-8: each byte is then its own character
    let text = match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|b| *b as char).collect(),
    };
    let t = text.trim_start_matches('\u{feff}').trim_start();
    if t.starts_with('<') {
        crate::xdf::parse(t)
    } else if crate::a2l::looks_like(t) {
        crate::a2l::parse(t)
    } else {
        Err(DefError::Bad(
            "neither a TunerPro definition (.xdf) nor an ASAM one (.a2l)".into(),
        ))
    }
}

#[derive(Clone, Debug, Default)]
pub struct Definition {
    pub title: String,
    pub description: String,
    /// Added to (or, with `base_subtract`, taken from) every address to give the offset in the file.
    pub base_offset: u64,
    pub base_subtract: bool,
    /// The image size the definition was written for, when it says.
    pub image_size: Option<usize>,
    pub elements: Vec<Element>,
    /// What this engine computer family does with a lookup past a table's first or last breakpoint (`Map::at` takes
    /// it). Neither definition format says, so a parsed definition has the default, hold the end value. The default is
    /// an assumption, not something read from the file or known of any family.
    pub ends: Ends,
}

#[derive(Clone, Debug)]
pub struct Element {
    /// The definition's own id (links between elements use it).
    pub id: Option<u32>,
    pub title: String,
    pub description: String,
    pub categories: Vec<String>,
    pub kind: Kind,
}

// Elements are built once per definition and matched by reference (`Constant(d) | Table(Table { z: d, .. })`); boxing Table saves little.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug)]
pub enum Kind {
    /// One value.
    Constant(Data),
    /// A curve (one axis) or a map (two).
    Table(Table),
    /// One bit (or bits) of a byte or word: a switch.
    Flag(Flag),
}

/// Numbers stored in the image: `rows` x `cols` cells from `address`.
#[derive(Clone, Debug)]
pub struct Data {
    pub address: u64,
    pub cell: Cell,
    pub rows: usize,
    pub cols: usize,
    /// Stored column by column instead of row by row.
    pub column_major: bool,
    /// Bits from one cell to the next along a row (0: the cell's own size, packed).
    pub minor_stride_bits: i64,
    /// Bits from one row to the next (0: packed).
    pub major_stride_bits: i64,
    pub math: Expr,
    /// The formula's other variables and where each value comes from (empty for a formula in X alone).
    pub vars: Vec<Var>,
    pub units: String,
    pub decimals: u8,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

/// A variable of a formula besides X: a value from elsewhere, worked out before the formula is.
#[derive(Clone, Debug, PartialEq)]
pub struct Var {
    /// As the formula writes it ("Y").
    pub name: String,
    pub source: Source,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// Another element's value in real units (a single value; its own formula may use other values in turn).
    Element(u32),
    /// The raw number stored at an address (no formula).
    Address { address: u64, cell: Cell },
}

#[derive(Clone, Debug)]
pub struct Table {
    /// Across the top (columns).
    pub x: Axis,
    /// Down the side (rows).
    pub y: Axis,
    pub z: Data,
}

#[derive(Clone, Debug)]
pub enum Axis {
    /// Only positions 0, 1, 2...
    Index(usize),
    /// Fixed labels written in the definition.
    Labels(Vec<String>),
    /// Breakpoints stored in the image.
    Stored(Data),
    /// Breakpoints taken from another element (its id), converted by this axis's formula.
    Link {
        id: u32,
        math: Expr,
        vars: Vec<Var>,
        units: String,
    },
}

#[derive(Clone, Debug)]
pub struct Flag {
    pub address: u64,
    pub cell: Cell,
    pub mask: u64,
}

#[derive(Debug)]
pub enum DefError {
    Rom(RomError),
    Expr(ExprError),
    Missing(String),
    Bad(String),
}

impl fmt::Display for DefError {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            DefError::Rom(e) => e.fmt(f),
            DefError::Expr(e) => write!(f, "formula: {e}"),
            DefError::Missing(m) | DefError::Bad(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for DefError {}

impl From<RomError> for DefError {
    fn from(e: RomError) -> Self {
        DefError::Rom(e)
    }
}

impl From<TableError> for DefError {
    fn from(e: TableError) -> Self {
        DefError::Bad(e.to_string())
    }
}

impl From<ExprError> for DefError {
    fn from(e: ExprError) -> Self {
        DefError::Expr(e)
    }
}

/// A table as read from an image: the breakpoints of both axes and the values, in real units.
#[derive(Clone, Debug, PartialEq)]
pub struct TableValues {
    pub x: Vec<String>,
    pub y: Vec<String>,
    /// rows x cols.
    pub z: Vec<Vec<f64>>,
}

impl Definition {
    /// The file offset of a definition address.
    pub fn offset(&self, address: u64) -> Result<usize, DefError> {
        let a = if self.base_subtract {
            address.checked_sub(self.base_offset)
        } else {
            address.checked_add(self.base_offset)
        };
        a.and_then(|a| usize::try_from(a).ok())
            .ok_or_else(|| DefError::Bad(format!("address 0x{address:X} is below the base offset")))
    }

    pub fn by_id(&self, id: u32) -> Option<&Element> {
        self.elements.iter().find(|e| e.id == Some(id))
    }

    /// Elements whose title or description contains `text` (any case).
    pub fn find(&self, text: &str) -> Vec<&Element> {
        let t = text.to_lowercase();
        self.elements
            .iter()
            .filter(|e| {
                e.title.to_lowercase().contains(&t) || e.description.to_lowercase().contains(&t)
            })
            .collect()
    }

    /// The element titled exactly `title`, else the only one whose title contains it.
    pub fn element(&self, title: &str) -> Result<&Element, DefError> {
        if let Some(e) = self.elements.iter().find(|e| e.title == title) {
            return Ok(e);
        }
        let t = title.to_lowercase();
        let hits: Vec<&Element> = self
            .elements
            .iter()
            .filter(|e| e.title.to_lowercase().contains(&t))
            .collect();
        match hits.len() {
            1 => Ok(hits[0]),
            0 => Err(DefError::Missing(format!("no element titled \"{title}\""))),
            n => Err(DefError::Missing(format!(
                "{n} elements match \"{title}\"; give the full title"
            ))),
        }
    }

    /// The file offset of cell (row, col) of `d`.
    pub fn cell_offset(&self, d: &Data, row: usize, col: usize) -> Result<usize, DefError> {
        if row >= d.rows || col >= d.cols {
            return Err(DefError::Bad(format!(
                "cell ({row}, {col}) is outside a {}x{} table",
                d.rows, d.cols
            )));
        }
        let size_bits = 8 * d.cell.bytes() as i64;
        let minor = if d.minor_stride_bits > 0 {
            d.minor_stride_bits
        } else {
            size_bits
        };
        let (major_count, minor_idx, major_idx) = if d.column_major {
            (d.rows, row, col)
        } else {
            (d.cols, col, row)
        };
        let major = if d.major_stride_bits > 0 {
            d.major_stride_bits
        } else {
            minor.saturating_mul(major_count as i64)
        };
        let Some(bits) = (major_idx as i64)
            .checked_mul(major)
            .zip((minor_idx as i64).checked_mul(minor))
            .and_then(|(a, b)| a.checked_add(b))
        else {
            return Err(DefError::Bad(format!(
                "a {}x{} table is larger than any image",
                d.rows, d.cols
            )));
        };
        if bits % 8 != 0 {
            return Err(DefError::Bad(
                "cells that do not start on a byte are not supported".into(),
            ));
        }
        Ok(self.offset(d.address)? + (bits / 8) as usize)
    }

    /// All values of `d`, rows x cols, in real units.
    pub fn values(&self, rom: &Rom, d: &Data) -> Result<Vec<Vec<f64>>, DefError> {
        let math = self.math(rom, d)?;
        // the last cell first: a table said to be larger than the image is an error before room is made for it
        if d.rows > 0 && d.cols > 0 {
            rom.read(self.cell_offset(d, d.rows - 1, d.cols - 1)?, d.cell)?;
        }
        let mut out = Vec::with_capacity(d.rows);
        for r in 0..d.rows {
            let mut row = Vec::with_capacity(d.cols);
            for c in 0..d.cols {
                row.push(math.eval(rom.read(self.cell_offset(d, r, c)?, d.cell)?));
            }
            out.push(row);
        }
        Ok(out)
    }

    /// `d`'s formula in X alone for this image: its other variables replaced by their values in `rom`, each worked out first
    /// (a value whose own formula uses others has those worked out before it). Formulas that use each other in a loop are
    /// an error that names the loop.
    pub fn math(&self, rom: &Rom, d: &Data) -> Result<Expr, DefError> {
        self.bound(rom, &d.math, &d.vars, &mut Vec::new())
    }

    fn bound(
        &self,
        rom: &Rom,
        math: &Expr,
        vars: &[Var],
        path: &mut Vec<u32>,
    ) -> Result<Expr, DefError> {
        if vars.is_empty() {
            return Ok(math.clone());
        }
        let mut values = Vec::with_capacity(vars.len());
        for v in vars {
            values.push((v.name.clone(), self.var_value(rom, v, path)?));
        }
        Ok(math.bind(&values))
    }

    fn var_value(&self, rom: &Rom, v: &Var, path: &mut Vec<u32>) -> Result<f64, DefError> {
        match &v.source {
            Source::Address { address, cell } => Ok(rom.read(self.offset(*address)?, *cell)?),
            Source::Element(id) => {
                if path.contains(id) {
                    return Err(self.loop_error(path, *id));
                }
                let d = self.linked_value(*id)?;
                path.push(*id);
                let math = self.bound(rom, &d.math, &d.vars, path);
                path.pop();
                Ok(math?.eval(rom.read(self.cell_offset(d, 0, 0)?, d.cell)?))
            }
        }
    }

    /// The single value element `id` holds, for a formula that uses it.
    fn linked_value(&self, id: u32) -> Result<&Data, DefError> {
        let e = self.by_id(id).ok_or_else(|| {
            DefError::Missing(format!(
                "a formula uses element 0x{id:X}, which the definition lacks"
            ))
        })?;
        match &e.kind {
            Kind::Constant(d) => Ok(d),
            _ => Err(DefError::Bad(format!(
                "a formula uses \"{}\", which is not a single value",
                e.title
            ))),
        }
    }

    fn loop_error(&self, path: &[u32], back_to: u32) -> DefError {
        let names: Vec<String> = path
            .iter()
            .chain(std::iter::once(&back_to))
            .skip_while(|id| **id != back_to)
            .map(|id| {
                self.by_id(*id)
                    .map_or(format!("0x{id:X}"), |e| format!("\"{}\"", e.title))
            })
            .collect();
        DefError::Bad(format!(
            "formulas use each other in a loop ({}), so none of them can be worked out",
            names.join(" uses ")
        ))
    }

    /// The elements whose formulas cannot be worked out with any image, each with the reason: a variable linked to an
    /// element the definition lacks or to one that is not a single value, or formulas that use each other in a loop.
    /// Readers leave these out (with the reason) rather than show numbers that mean nothing.
    pub fn formula_problems(&self) -> Vec<(usize, String)> {
        let mut out = Vec::new();
        for (i, e) in self.elements.iter().enumerate() {
            if let Some(err) = var_lists(e)
                .into_iter()
                .find_map(|vars| self.check_vars(vars, &mut e.id.into_iter().collect()).err())
            {
                out.push((i, err.to_string()));
            }
        }
        out
    }

    fn check_vars(&self, vars: &[Var], path: &mut Vec<u32>) -> Result<(), DefError> {
        for v in vars {
            if let Source::Element(id) = v.source {
                if path.contains(&id) {
                    return Err(self.loop_error(path, id));
                }
                let d = self.linked_value(id)?;
                path.push(id);
                let r = self.check_vars(&d.vars, path);
                path.pop();
                r?;
            }
        }
        Ok(())
    }

    /// Stores `value` (real units) in cell (row, col) of `d`; returns the value as stored (after rounding to the cell). A
    /// formula that uses other values is turned around with those values as they are in `rom` (a later change to one of
    /// them changes what this cell shows, not what it stores); where the formula then does not depend on the stored number,
    /// the edit is refused.
    pub fn set(
        &self,
        rom: &mut Rom,
        d: &Data,
        row: usize,
        col: usize,
        value: f64,
    ) -> Result<f64, DefError> {
        if d.min.is_some_and(|m| value < m) || d.max.is_some_and(|m| value > m) {
            return Err(DefError::Bad(format!(
                "{value} is outside the definition's limits ({} to {})",
                d.min.map_or("-".into(), |m| m.to_string()),
                d.max.map_or("-".into(), |m| m.to_string())
            )));
        }
        let at = self.cell_offset(d, row, col)?;
        let math = self.math(rom, d)?;
        let raw = if d.cell.float {
            math.invert_float(value)?
        } else {
            let (lo, hi) = d.cell.range();
            math.invert_int(value, lo, hi)? as f64
        };
        rom.write(at, d.cell, raw)?;
        Ok(math.eval(rom.read(at, d.cell)?))
    }

    /// An axis's breakpoints in real units and the decimals they are shown with; None for an axis that has none
    /// (positions only, or labels written in the definition).
    fn axis_numbers(&self, rom: &Rom, axis: &Axis) -> Result<Option<(Vec<f64>, u8)>, DefError> {
        Ok(match axis {
            Axis::Index(_) | Axis::Labels(_) => None,
            Axis::Stored(d) => Some((self.values(rom, d)?.concat(), d.decimals)),
            Axis::Link { id, math, vars, .. } => {
                let e = self.by_id(*id).ok_or_else(|| {
                    DefError::Missing(format!(
                        "axis links to element 0x{id:X}, which the definition lacks"
                    ))
                })?;
                let d = match &e.kind {
                    Kind::Table(t) => &t.z,
                    Kind::Constant(d) => d,
                    Kind::Flag(_) => {
                        return Err(DefError::Bad("an axis cannot link to a flag".into()))
                    }
                };
                let math = self.bound(rom, math, vars, &mut Vec::new())?;
                let v = self
                    .values(rom, d)?
                    .concat()
                    .into_iter()
                    .map(|n| math.eval(n))
                    .collect();
                Some((v, d.decimals))
            }
        })
    }

    /// The unit an axis's breakpoints are in, as the definition gives it: the axis's own, else for a linked axis the
    /// unit of the element it takes its breakpoints from; empty when the definition gives none.
    pub fn axis_units<'a>(&'a self, axis: &'a Axis) -> &'a str {
        match axis {
            Axis::Index(_) | Axis::Labels(_) => "",
            Axis::Stored(d) => &d.units,
            Axis::Link { units, .. } if !units.is_empty() => units,
            Axis::Link { id, .. } => match self.by_id(*id).map(|e| &e.kind) {
                Some(Kind::Table(Table { z: d, .. }) | Kind::Constant(d)) => &d.units,
                _ => "",
            },
        }
    }

    fn axis_labels(&self, rom: &Rom, axis: &Axis, count: usize) -> Result<Vec<String>, DefError> {
        Ok(match (self.axis_numbers(rom, axis)?, axis) {
            (Some((v, decimals)), _) => v.into_iter().map(|n| fmt_num(n, decimals)).collect(),
            (None, Axis::Labels(l)) => l.clone(),
            (None, _) => (0..count).map(|i| i.to_string()).collect(),
        })
    }

    /// A table's axes and values.
    pub fn table(&self, rom: &Rom, t: &Table) -> Result<TableValues, DefError> {
        Ok(TableValues {
            x: self.axis_labels(rom, &t.x, t.z.cols)?,
            y: self.axis_labels(rom, &t.y, t.z.rows)?,
            z: self.values(rom, &t.z)?,
        })
    }

    /// A table as numbers to look up in (`table::Map`): each axis's breakpoints and the values, in real units as `rom`
    /// has them. Labels written in the definition serve as breakpoints when every one is a number. An axis of one
    /// position needs none (a curve's other side). An axis of several positions with no numbers, breakpoints that are
    /// out of order, and axes that do not fit the values are errors that say which.
    pub fn map(&self, rom: &Rom, t: &Table) -> Result<Map, DefError> {
        let side = |axis: &Axis, count: usize, name: &str| -> Result<Breakpoints, DefError> {
            let numbers = match (self.axis_numbers(rom, axis)?, axis) {
                (Some((v, _)), _) => Some(v),
                (None, Axis::Labels(l)) => l.iter().map(|s| s.trim().parse::<f64>().ok()).collect(),
                (None, _) => None,
            };
            let points = match numbers {
                Some(v) => Breakpoints::new(v),
                None if count == 1 => Breakpoints::new(vec![0.0]),
                None => {
                    return Err(DefError::Bad(format!(
                        "the {name} axis has positions or labels, not breakpoints in numbers, so nothing can be \
                         looked up along it"
                    )))
                }
            };
            points.map_err(|e| DefError::Bad(format!("the {name} axis: {e}")))
        };
        let (x, y) = (
            side(&t.x, t.z.cols, "column")?,
            side(&t.y, t.z.rows, "row")?,
        );
        Ok(Map::new(x, y, self.values(rom, &t.z)?)?)
    }

    /// Whether a flag is set.
    pub fn flag(&self, rom: &Rom, f: &Flag) -> Result<bool, DefError> {
        let raw = rom.read(self.offset(f.address)?, f.cell)? as i64 as u64;
        Ok(raw & f.mask != 0)
    }

    /// Switches a flag on or off (only its mask's bits change).
    pub fn set_flag(&self, rom: &mut Rom, f: &Flag, on: bool) -> Result<(), DefError> {
        let at = self.offset(f.address)?;
        let raw = rom.read(at, f.cell)? as i64 as u64;
        let new = if on { raw | f.mask } else { raw & !f.mask };
        rom.write(at, f.cell, new as f64)?;
        Ok(())
    }

    /// Which elements cover the bytes in `range` (file offsets): what a tune changed, by name. An element whose formula uses
    /// a value in `range` is among them (what it shows changed, though its own bytes did not).
    pub fn covering(&self, range: std::ops::Range<usize>) -> Vec<&Element> {
        self.elements
            .iter()
            .filter(|e| {
                let mut spans = Vec::new();
                self.spans_into(e, &mut spans, &mut Vec::new());
                spans
                    .iter()
                    .any(|s| s.start < range.end && range.start < s.end)
            })
            .collect()
    }

    /// The bytes an element's values come from: its cells, stored axes, linked axes' elements, and the values its formulas use
    /// (`seen` stops loops).
    fn spans_into(&self, e: &Element, out: &mut Vec<std::ops::Range<usize>>, seen: &mut Vec<u32>) {
        match &e.kind {
            Kind::Constant(d) => out.extend(self.span(d)),
            Kind::Table(t) => {
                out.extend(self.span(&t.z));
                for a in [&t.x, &t.y] {
                    match a {
                        Axis::Stored(d) => out.extend(self.span(d)),
                        // the breakpoints are another element's values: a change there moves this map's axis
                        Axis::Link { id, .. } if !seen.contains(id) => {
                            seen.push(*id);
                            if let Some(l) = self.by_id(*id) {
                                self.spans_into(l, out, seen);
                            }
                        }
                        _ => {}
                    }
                }
            }
            Kind::Flag(f) => out.extend(self.offset(f.address).ok().map(|o| o..o + f.cell.bytes())),
        }
        for v in var_lists(e).into_iter().flatten() {
            match &v.source {
                Source::Address { address, cell } => {
                    out.extend(self.offset(*address).ok().map(|o| o..o + cell.bytes()))
                }
                Source::Element(id) => {
                    if !seen.contains(id) {
                        seen.push(*id);
                        if let Some(l) = self.by_id(*id) {
                            self.spans_into(l, out, seen);
                        }
                    }
                }
            }
        }
    }

    /// The bytes `d` occupies (first to last cell).
    pub fn span(&self, d: &Data) -> Option<std::ops::Range<usize>> {
        let first = self.cell_offset(d, 0, 0).ok()?;
        let last = self
            .cell_offset(d, d.rows.checked_sub(1)?, d.cols.checked_sub(1)?)
            .ok()?;
        Some(first.min(last)..first.max(last) + d.cell.bytes())
    }
}

pub fn fmt_num(n: f64, decimals: u8) -> String {
    format!("{:.*}", decimals as usize, n)
}

/// Each formula's other variables in an element: its values', its stored axes' and its linked axes'.
fn var_lists(e: &Element) -> Vec<&[Var]> {
    match &e.kind {
        Kind::Constant(d) => vec![&d.vars],
        Kind::Table(t) => {
            let mut v: Vec<&[Var]> = vec![&t.z.vars];
            for a in [&t.x, &t.y] {
                match a {
                    Axis::Stored(d) => v.push(&d.vars),
                    Axis::Link { vars, .. } => v.push(vars),
                    _ => {}
                }
            }
            v
        }
        Kind::Flag(_) => vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data(address: u64, rows: usize, cols: usize, math: &str) -> Data {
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
            units: String::new(),
            decimals: 1,
            min: None,
            max: None,
        }
    }

    fn el(id: u32, title: &str, kind: Kind) -> Element {
        Element {
            id: Some(id),
            title: title.into(),
            description: String::new(),
            categories: vec![],
            kind,
        }
    }

    #[test]
    fn a_map_with_a_linked_axis_reads_in_real_units() {
        // image: rpm breakpoints at 0x10 (x/0.04 -> rpm = 40*X), a 2x3 map at 0x20 (X/2)
        let mut img = vec![0u8; 0x40];
        img[0x10..0x12].copy_from_slice(&[25, 50]);
        img[0x20..0x26].copy_from_slice(&[10, 20, 30, 40, 50, 60]);
        let def = Definition {
            base_offset: 0x10,
            elements: vec![
                el(
                    1,
                    "rpm axis",
                    Kind::Table(Table {
                        x: Axis::Index(1),
                        y: Axis::Index(2),
                        z: data(0x00, 2, 1, "40*X"),
                    }),
                ),
                el(
                    2,
                    "spark map",
                    Kind::Table(Table {
                        x: Axis::Labels(vec!["a".into(), "b".into(), "c".into()]),
                        y: Axis::Link {
                            id: 1,
                            math: Expr::identity(),
                            vars: vec![],
                            units: "rpm".into(),
                        },
                        z: data(0x10, 2, 3, "X/2"),
                    }),
                ),
            ],
            ..Default::default()
        };
        let rom = Rom::new(img);
        let Kind::Table(t) = &def.element("spark").unwrap().kind else {
            panic!()
        };
        let v = def.table(&rom, t).unwrap();
        assert_eq!(v.y, vec!["1000.0", "2000.0"]);
        assert_eq!(v.x, vec!["a", "b", "c"]);
        assert_eq!(v.z, vec![vec![5.0, 10.0, 15.0], vec![20.0, 25.0, 30.0]]);
        assert_eq!(
            def.covering(0x24..0x25)
                .iter()
                .map(|e| e.title.as_str())
                .collect::<Vec<_>>(),
            vec!["spark map"]
        );
        // only the linked axis's breakpoints changed (ICA-57): both the axis and the map that uses it are named
        assert_eq!(
            def.covering(0x10..0x11)
                .iter()
                .map(|e| e.title.as_str())
                .collect::<Vec<_>>(),
            vec!["rpm axis", "spark map"]
        );
    }

    /// ICA-120: a table read as numbers to look up in. The image and the definition are made up: load breakpoints
    /// stored at 0x10 (20, 60 %), rpm breakpoints as labels (1000, 3000), a 2x2 map at 0x20, and a curve over the load
    /// breakpoints at 0x30.
    #[test]
    fn a_table_is_looked_up_on_its_own_axes() {
        let mut img = vec![0u8; 0x40];
        img[0x10..0x12].copy_from_slice(&[20, 60]);
        img[0x20..0x24].copy_from_slice(&[10, 20, 30, 80]);
        img[0x30..0x32].copy_from_slice(&[40, 80]);
        let load = || Axis::Link {
            id: 1,
            math: Expr::identity(),
            vars: vec![],
            units: "%".into(),
        };
        let table = |x: Axis, y: Axis, z: Data| Kind::Table(Table { x, y, z });
        let mut def = Definition {
            base_offset: 0x10,
            elements: vec![
                el(
                    1,
                    "load axis",
                    table(Axis::Index(1), Axis::Index(2), data(0x00, 2, 1, "X")),
                ),
                el(
                    2,
                    "fuel map",
                    table(
                        Axis::Labels(vec!["1000".into(), " 3000".into()]),
                        load(),
                        data(0x10, 2, 2, "X"),
                    ),
                ),
                el(
                    3,
                    "warm-up curve",
                    table(load(), Axis::Index(1), data(0x20, 1, 2, "X")),
                ),
                el(
                    4,
                    "by gear",
                    table(
                        Axis::Labels(vec!["first".into(), "second".into()]),
                        load(),
                        data(0x10, 2, 2, "X"),
                    ),
                ),
                el(
                    5,
                    "short axis",
                    table(Axis::Index(1), load(), data(0x10, 1, 1, "X")),
                ),
            ],
            ..Default::default()
        };
        let rom = Rom::new(img);
        let map = |def: &Definition, title: &str| {
            let Kind::Table(t) = &def.element(title).unwrap().kind else {
                panic!()
            };
            def.map(&rom, t)
        };
        let m = map(&def, "fuel map").unwrap();
        assert_eq!(m.x().values(), &[1000.0, 3000.0]);
        assert_eq!(m.y().values(), &[20.0, 60.0]);
        assert_eq!(
            def.ends,
            Ends::Clamp,
            "a parsed definition holds the end value"
        );
        // a quarter along the columns, halfway down the rows (worked out in `table`'s own test)
        assert_eq!(m.at(1500.0, 40.0, def.ends), Some(27.5));
        assert_eq!(m.at(5000.0, 60.0, def.ends), Some(80.0));
        // a family known to carry the slope on: 30 to 80 over 2000 rpm, another 2000 past the end
        def.ends = Ends::Extrapolate;
        assert_eq!(m.at(5000.0, 60.0, def.ends), Some(130.0));
        let c = map(&def, "warm-up curve").unwrap();
        assert_eq!(c.along(30.0, Ends::Clamp), Some(50.0));
        // the unit of an axis: its own, else the linked element's
        let axes = |title: &str| {
            let Kind::Table(t) = &def.element(title).unwrap().kind else {
                panic!()
            };
            (def.axis_units(&t.x), def.axis_units(&t.y))
        };
        assert_eq!(axes("fuel map"), ("", "%"));
        assert_eq!(axes("warm-up curve"), ("%", ""));
        // a table said to be far larger than the image is refused, and no room is made for it
        let huge = Definition {
            elements: vec![el(
                1,
                "huge",
                table(
                    Axis::Index(usize::MAX / 2),
                    Axis::Index(usize::MAX / 2),
                    data(0, usize::MAX / 2, usize::MAX / 2, "X"),
                ),
            )],
            ..Default::default()
        };
        let Kind::Table(t) = &huge.elements[0].kind else {
            panic!()
        };
        assert!(huge.values(&rom, &t.z).is_err());
        let mut tall = t.z.clone();
        (tall.rows, tall.cols) = (1 << 40, 1);
        assert!(huge.values(&rom, &tall).is_err());
        assert_eq!(
            map(&def, "by gear").unwrap_err().to_string(),
            "the column axis has positions or labels, not breakpoints in numbers, so nothing can be looked up \
             along it"
        );
        assert_eq!(
            map(&def, "short axis").unwrap_err().to_string(),
            "the axes are for 2 rows of 1 values; there are 1 rows of 1"
        );
    }

    #[test]
    fn column_major_and_strides_place_cells() {
        let def = Definition::default();
        let mut d = data(0x100, 2, 3, "X");
        assert_eq!(def.cell_offset(&d, 1, 2).unwrap(), 0x105);
        d.column_major = true;
        assert_eq!(
            def.cell_offset(&d, 1, 2).unwrap(),
            0x105,
            "col 2 * 2 rows + row 1"
        );
        assert_eq!(def.cell_offset(&d, 1, 0).unwrap(), 0x101);
        d.column_major = false;
        d.major_stride_bits = 64; // each row starts 8 bytes after the last
        assert_eq!(def.cell_offset(&d, 1, 1).unwrap(), 0x109);
        assert!(def.cell_offset(&d, 2, 0).is_err());
    }

    #[test]
    fn edits_go_through_the_formula_and_respect_limits() {
        let def = Definition::default();
        let mut d = data(0, 1, 2, "0.375*X+12");
        d.max = Some(100.0);
        let mut rom = Rom::new(vec![0; 2]);
        assert_eq!(
            def.set(&mut rom, &d, 0, 1, 15.1).unwrap(),
            15.0,
            "the nearest value the cell can hold"
        );
        assert_eq!(rom.bytes(), &[0, 8]);
        assert!(
            def.set(&mut rom, &d, 0, 0, 120.0).is_err(),
            "above the definition's maximum"
        );
        assert_eq!(rom.changes(), vec![1..2]);
    }

    #[test]
    fn addresses_below_a_subtracted_base_are_errors() {
        let def = Definition {
            base_offset: 0x8000,
            base_subtract: true,
            ..Default::default()
        };
        assert_eq!(def.offset(0x8010).unwrap(), 0x10);
        assert!(def.offset(0x10).is_err());
    }

    #[test]
    fn formulas_that_use_each_other_in_a_loop_are_named_not_worked_out() {
        let uses = |math: &str, other: u32| {
            let mut d = data(0, 1, 1, "X");
            d.math = Expr::parse_with(math, &["Y"]).unwrap();
            d.vars = vec![Var {
                name: "Y".into(),
                source: Source::Element(other),
            }];
            d
        };
        let def = Definition {
            elements: vec![
                el(1, "a", Kind::Constant(uses("X+Y", 2))),
                el(2, "b", Kind::Constant(uses("X*Y", 1))),
                el(3, "c", Kind::Constant(uses("X-Y", 1))),
            ],
            ..Default::default()
        };
        let problems = def.formula_problems();
        assert_eq!(
            problems.iter().map(|p| p.0).collect::<Vec<_>>(),
            vec![0, 1, 2]
        );
        assert!(
            problems[2].1.contains("\"a\" uses \"b\" uses \"a\""),
            "{problems:?}"
        );
        let rom = Rom::new(vec![1]);
        let Kind::Constant(a) = &def.elements[0].kind else {
            panic!()
        };
        assert!(def
            .values(&rom, a)
            .unwrap_err()
            .to_string()
            .contains("loop"));
    }
}
