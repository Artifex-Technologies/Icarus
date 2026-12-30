//! A definition: what the numbers in a ROM mean. Each element names a place in the image (a table, a single value, or a flag
//! bit), how its numbers are stored, and the formula from stored number to real unit. The same model is filled from a TunerPro
//! `.xdf` (see `xdf`), an ASAM `.a2l` (see `a2l`), an EcuFlash or RomRaider ROM definition (see `romxml`) and WinOLS's
//! map list or script (see `winols`); `load` reads any of them.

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

/// The largest definition file read: an A2L of a whole engine computer runs to tens of megabytes.
pub const MAX_BYTES: u64 = 256 << 20;

/// Reads a definition file: a TunerPro `.xdf`, an ASAM `.a2l` or an EcuFlash or RomRaider ROM definition (`.xml`, whose
/// bases are read from the same folder), told apart by what the file holds (XML with an `<XDFFORMAT>` or a `<rom>` root,
/// or ASAP2's `/begin` blocks) rather than by its name. Only a regular file of at most `MAX_BYTES` is read: never a
/// device, which could be endless, and so never a pipe either (`<(...)`, /dev/stdin): save it as a file first. Errors do
/// not repeat the path.
pub fn load(path: &Path) -> Result<Parsed, DefError> {
    load_with_files(path).map(|(p, _)| p)
}

/// `load`, and every file the definition was read from: `path` first, then each base an EcuFlash or RomRaider
/// definition was built from (`icarus def export` writes over none of them).
pub fn load_with_files(path: &Path) -> Result<(Parsed, Vec<std::path::PathBuf>), DefError> {
    let meta = std::fs::metadata(path).map_err(|e| DefError::Missing(e.to_string()))?;
    if !meta.is_file() {
        return Err(DefError::Bad("not a regular file".into()));
    }
    if meta.len() > MAX_BYTES {
        return Err(DefError::Bad(format!(
            "{} bytes, more than the {MAX_BYTES} a definition may be",
            meta.len()
        )));
    }
    let bytes = std::fs::read(path).map_err(|e| DefError::Missing(e.to_string()))?;
    let (parsed, bases) = parse_in(&bytes, Some(crate::romxml::folder_of(path)))?;
    let mut files = vec![path.to_path_buf()];
    files.extend(bases);
    Ok((parsed, files))
}

/// `load` for bytes already read. A ROM definition that names a base is refused here: its bases are looked for beside
/// the file, so it is read by its path (`load`).
pub fn parse_any(bytes: &[u8]) -> Result<Parsed, DefError> {
    parse_in(bytes, None).map(|(p, _)| p)
}

/// The definition in `bytes`, and the files its bases were read from.
fn parse_in(
    bytes: &[u8],
    folder: Option<&Path>,
) -> Result<(Parsed, Vec<std::path::PathBuf>), DefError> {
    // A2L files are often Latin-1 rather than UTF-8: each byte is then its own character
    let text = match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|b| *b as char).collect(),
    };
    let t = text.trim_start_matches('\u{feff}').trim_start();
    if crate::romxml::looks_like(t) {
        let l = crate::romxml::parse(t, folder)?;
        Ok((l.parsed, l.files))
    } else if t.starts_with('<') {
        Ok((crate::xdf::parse(t)?, vec![]))
    } else if crate::a2l::looks_like(t) {
        Ok((crate::a2l::parse(t)?, vec![]))
    } else if crate::winols::looks_like(t) {
        Ok((crate::winols::parse(t)?, vec![]))
    } else {
        Err(DefError::Bad(
            "neither a TunerPro definition (.xdf), an ASAM one (.a2l), an EcuFlash or RomRaider one (.xml) nor a \
             WinOLS map list (.csv, .json) or script. A WinOLS map pack (.kp) or a DAMOS file is not read: open it \
             in WinOLS and use Project, Export CSV/JSON map list, with all columns"
                .into(),
        ))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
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

#[derive(Clone, Debug, PartialEq)]
pub struct Element {
    /// The definition's own id (links between elements use it).
    pub id: Option<u32>,
    pub title: String,
    pub description: String,
    pub categories: Vec<String>,
    pub kind: Kind,
    /// What the reader assumed of this element that the model does not show and that has not been checked (an A2L's
    /// vendor-guide assumptions). Formulas that use other values are seen in the model itself, so they are not listed.
    pub rests_on: Vec<Unchecked>,
}

/// Something Icarus's reading of an element rests on that has not yet been checked against the program its format comes
/// from. Each is lifted by a check I make by hand, named by its backlog row (`check`); until that check is in
/// `CHECKS_DONE`, an element resting on it is shown but not edited (ICA-199): a value shown wrong could be stored wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unchecked {
    /// An XDF formula that uses another value (a `VAR` of type `link` or `address`), its own or an axis's, or a linked
    /// axis that takes its breakpoints from an element with one.
    LinkedFormula,
    /// An A2L map's order of values (`ROW_DIR` / `COLUMN_DIR`), read as a vendor guide describes it.
    ValueOrder,
    /// An A2L fixed axis (`FIX_AXIS_PAR`, `FIX_AXIS_PAR_DIST`, `FIX_AXIS_PAR_LIST`), its points converted by the axis's
    /// conversion as a vendor guide describes it.
    FixedAxis,
    /// An A2L address, placed in the image with the image taken to begin at the lowest memory segment that is not RAM.
    ImageBase,
    /// An A2L address taken as a file offset, the image taken to begin at address 0 (the A2L gives no memory segment).
    ImageStart,
    /// An EcuFlash or RomRaider 3D table's order of values (a row at a time, or a column at a time with `swapxy`), read
    /// as public descriptions of the format give it.
    RomTableOrder,
    /// A map from a WinOLS script or map list: the order of its values, and an exported list's column names, are not in
    /// WinOLS's manual.
    WinOls,
}

impl Unchecked {
    /// Every kind, for reading a name back (`from_name`).
    pub const ALL: [Unchecked; 7] = [
        Unchecked::LinkedFormula,
        Unchecked::ValueOrder,
        Unchecked::FixedAxis,
        Unchecked::ImageBase,
        Unchecked::ImageStart,
        Unchecked::RomTableOrder,
        Unchecked::WinOls,
    ];

    /// Its name in a file Icarus writes (an exported XDF keeps what an element rests on, ICA-148).
    pub fn name(self) -> &'static str {
        match self {
            Unchecked::LinkedFormula => "LinkedFormula",
            Unchecked::ValueOrder => "ValueOrder",
            Unchecked::FixedAxis => "FixedAxis",
            Unchecked::ImageBase => "ImageBase",
            Unchecked::ImageStart => "ImageStart",
            Unchecked::RomTableOrder => "RomTableOrder",
            Unchecked::WinOls => "WinOls",
        }
    }

    /// The kind `name` names, if this Icarus knows it.
    pub fn from_name(name: &str) -> Option<Unchecked> {
        Unchecked::ALL.into_iter().find(|u| u.name() == name)
    }

    /// The check (backlog row) that lifts it.
    pub fn check(self) -> &'static str {
        match self {
            Unchecked::LinkedFormula => "ICA-54",
            Unchecked::ValueOrder
            | Unchecked::FixedAxis
            | Unchecked::ImageBase
            | Unchecked::ImageStart => "ICA-55",
            // checked against EcuFlash or RomRaider with a real image and its definition (ICA-147 built the reader;
            // the check is still mine to make)
            Unchecked::RomTableOrder => "ICA-147",
            // one real map list compared with what WinOLS shows of it
            Unchecked::WinOls => "ICA-311",
        }
    }

    pub(crate) fn reason(self) -> &'static str {
        match self {
            Unchecked::LinkedFormula => {
                "its values are worked out from another value (a TunerPro VAR of type link or address), and Icarus's \
                 reading of those has not been checked against TunerPro"
            }
            Unchecked::ValueOrder => {
                "the order of its values (the A2L's ROW_DIR or COLUMN_DIR) is read as a vendor guide describes it, \
                 not yet checked against a maker's tool"
            }
            Unchecked::FixedAxis => {
                "its fixed axis (the A2L's FIX_AXIS_PAR, FIX_AXIS_PAR_DIST or FIX_AXIS_PAR_LIST) is converted as a \
                 vendor guide describes it, not yet checked against a maker's tool"
            }
            Unchecked::ImageBase => {
                "its place in the image rests on the image beginning at the A2L's lowest memory segment that is not \
                 RAM, not yet checked against a maker's tool"
            }
            Unchecked::ImageStart => {
                "its place in the image rests on the image beginning at address 0 (the A2L gives no memory \
                 segment), not yet checked against a maker's tool"
            }
            Unchecked::RomTableOrder => {
                "the order of its values (a row at a time, or a column at a time with swapxy) is read as public \
                 descriptions of the EcuFlash and RomRaider format give it, not yet checked against either program"
            }
            Unchecked::WinOls => {
                "it is read from a WinOLS map list or script as its maker's manual describes them, not yet compared \
                 with what WinOLS shows"
            }
        }
    }
}

/// The checks done (backlog rows). A check is lifted by listing it here; an edit resting on a check not listed is refused
/// (`Definition::set`, `step`, `set_flag`).
pub const CHECKS_DONE: &[&str] = &[];

// Elements are built once per definition and matched by reference (`Constant(d) | Table(Table { z: d, .. })`); boxing Table saves little.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// One value.
    Constant(Data),
    /// A curve (one axis) or a map (two).
    Table(Table),
    /// One bit (or bits) of a byte or word: a switch.
    Flag(Flag),
}

/// Numbers stored in the image: `rows` x `cols` cells from `address`.
#[derive(Clone, Debug, PartialEq)]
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

#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    /// Across the top (columns).
    pub x: Axis,
    /// Down the side (rows).
    pub y: Axis,
    pub z: Data,
}

/// A table's axis: across the top (`X`, the columns) or down the side (`Y`, the rows).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    X,
    Y,
}

impl Side {
    pub fn name(self) -> &'static str {
        match self {
            Side::X => "column (x)",
            Side::Y => "row (y)",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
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

#[derive(Clone, Debug, PartialEq)]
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
    /// the edit is refused. So is an edit of a cell whose value Icarus may show wrong (`refusal`).
    pub fn set(
        &self,
        rom: &mut Rom,
        d: &Data,
        row: usize,
        col: usize,
        value: f64,
    ) -> Result<f64, DefError> {
        self.set_with_checks(rom, d, row, col, value, CHECKS_DONE)
    }

    /// `set` with `done` as the checks done.
    pub(crate) fn set_with_checks(
        &self,
        rom: &mut Rom,
        d: &Data,
        row: usize,
        col: usize,
        value: f64,
        done: &[&str],
    ) -> Result<f64, DefError> {
        if !value.is_finite() {
            return Err(DefError::Bad(format!(
                "{value} is not a number a cell can hold"
            )));
        }
        let at = self.cell_offset(d, row, col)?;
        self.refusal(Some(d), at..at + d.cell.bytes(), done)?;
        if d.min.is_some_and(|m| value < m) || d.max.is_some_and(|m| value > m) {
            return Err(DefError::Bad(format!(
                "{} is outside the definition's limits ({} to {})",
                said_num(value, d.decimals),
                d.min.map_or("-".into(), |m| said_num(m, d.decimals)),
                d.max.map_or("-".into(), |m| said_num(m, d.decimals))
            )));
        }
        let math = self.math(rom, d)?;
        let raw = if d.cell.float {
            let raw = math.invert_float(value)?;
            // a 32-bit cell holds the nearest 32-bit float: f32::MAX as usually written (3.4028235e38) is one
            if !raw.is_finite() || (d.cell.bits == 32 && !(raw as f32).is_finite()) {
                return Err(DefError::Bad(format!(
                    "{} is past what the cell can store (a {}-bit floating-point number)",
                    said_num(value, d.decimals),
                    d.cell.bits
                )));
            }
            raw
        } else {
            let (lo, hi) = d.cell.range();
            let raw = math.invert_int(value, lo, hi)? as f64;
            if !nearest(&math, raw, value) {
                return Err(DefError::Bad(format!(
                    "{} is past what the cell can store: the nearest value it holds is {}",
                    said_num(value, d.decimals),
                    fmt_num(math.eval(raw), d.decimals)
                )));
            }
            raw
        };
        let raw = self.inside_limits(&math, d, raw, value)?;
        rom.write(at, d.cell, raw)?;
        Ok(math.eval(rom.read(at, d.cell)?))
    }

    /// The stored number `raw` (picked for `value`) kept inside `d`'s limits: the value asked is checked against them
    /// before it is rounded to a number the cell holds, and the rounding can land past one (X/2 - 0.25 in a byte with a
    /// maximum of 59: 59 asked is 118.5 stored, which rounds to 119, 59.25; a 32-bit float rounds 0.1 up). Such a
    /// number is moved one toward the inside (the next integer, the next float of the cell's size) when that one is
    /// inside the limits and the cell's range, as near `value` as the cell holds inside them; otherwise refused.
    fn inside_limits(&self, math: &Expr, d: &Data, raw: f64, value: f64) -> Result<f64, DefError> {
        // what the cell will hold: a 32-bit float keeps the nearest 32-bit float
        let held = |r: f64| {
            if d.cell.float && d.cell.bits == 32 {
                r as f32 as f64
            } else {
                r
            }
        };
        let inside = |v: f64| {
            v.is_finite() && !d.min.is_some_and(|m| v < m) && !d.max.is_some_and(|m| v > m)
        };
        let got = math.eval(held(raw));
        if inside(got) {
            return Ok(raw);
        }
        let next = |r: f64, up: bool| -> Option<f64> {
            if d.cell.float {
                let n = if d.cell.bits == 32 {
                    let f = held(r) as f32;
                    (if up { f.next_up() } else { f.next_down() }) as f64
                } else if up {
                    r.next_up()
                } else {
                    r.next_down()
                };
                n.is_finite().then_some(n)
            } else {
                let (lo, hi) = d.cell.range();
                let n = if up { r + 1.0 } else { r - 1.0 };
                (n >= lo as f64 && n <= hi as f64).then_some(n)
            }
        };
        let best = [next(raw, true), next(raw, false)]
            .into_iter()
            .flatten()
            .filter(|r| inside(math.eval(held(*r))))
            .min_by(|a, b| {
                let da = (math.eval(held(*a)) - value).abs();
                let db = (math.eval(held(*b)) - value).abs();
                da.total_cmp(&db)
            });
        best.ok_or_else(|| {
            DefError::Bad(format!(
                "{} is stored as {}, the nearest value the cell holds, which is outside the definition's limits ({} \
                 to {}), and the cell holds none nearer inside them",
                said_num(value, d.decimals),
                said_num(got, d.decimals),
                d.min.map_or("-".into(), |m| said_num(m, d.decimals)),
                d.max.map_or("-".into(), |m| said_num(m, d.decimals))
            ))
        })
    }

    /// The stored breakpoints of `side` of table `t`, when it has them (`Axis::Stored`).
    pub fn stored_axis(t: &Table, side: Side) -> Option<&Data> {
        match (side, &t.x, &t.y) {
            (Side::X, Axis::Stored(d), _) | (Side::Y, _, Axis::Stored(d)) => Some(d),
            _ => None,
        }
    }

    /// Where breakpoint `index` (from 0) of the stored axis `d` sits: an axis is one row or one column of cells.
    pub(crate) fn axis_cell(d: &Data, index: usize) -> Result<(usize, usize), DefError> {
        if d.rows > 1 && d.cols > 1 {
            return Err(DefError::Bad(
                "a stored axis is a single row or column of breakpoints".into(),
            ));
        }
        let (r, c) = if d.rows == 1 { (0, index) } else { (index, 0) };
        if r >= d.rows || c >= d.cols {
            return Err(DefError::Bad(format!(
                "the axis has {} breakpoint(s): position {index} (from 0) is not one of them",
                d.rows * d.cols
            )));
        }
        Ok((r, c))
    }

    /// The other elements that read the bytes of breakpoint `index` of `side` of the table `e` (ICA-146): tables that
    /// share the axis, and anything else whose values come from those bytes. Editing the breakpoint changes what each
    /// shows, so they are listed before it is written.
    pub fn axis_sharers(
        &self,
        e: &Element,
        side: Side,
        index: usize,
    ) -> Result<Vec<&Element>, DefError> {
        let d = match &e.kind {
            Kind::Table(t) => Self::stored_axis(t, side),
            _ => None,
        }
        .ok_or_else(|| {
            DefError::Bad(format!(
                "\"{}\" has no stored {} axis",
                e.title,
                side.name()
            ))
        })?;
        let (r, c) = Self::axis_cell(d, index)?;
        let at = self.cell_offset(d, r, c)?;
        Ok(self
            .covering(at..at + d.cell.bytes())
            .into_iter()
            .filter(|x| !std::ptr::eq(*x, e))
            .collect())
    }

    /// Stores `value` (real units) as breakpoint `index` of the stored axis `side` of table `e`, once, however many
    /// elements share it (`axis_sharers` names them; the caller says so before the write). The breakpoints must stay
    /// rising: one that would not be (as asked, or as the cell stores it) is refused and the image is left as it was.
    /// Every gate of `set` applies: the definition's limits, the open checks (`refusal`, for each element that reads the
    /// bytes) and what the cell can hold.
    pub fn set_axis(
        &self,
        rom: &mut Rom,
        e: &Element,
        side: Side,
        index: usize,
        value: f64,
    ) -> Result<f64, DefError> {
        let d = match &e.kind {
            Kind::Table(t) => Self::stored_axis(t, side),
            _ => None,
        }
        .ok_or_else(|| {
            DefError::Bad(format!(
                "\"{}\" has no stored {} axis (its breakpoints are positions, labels or another element's values)",
                e.title,
                side.name()
            ))
        })?;
        let (r, c) = Self::axis_cell(d, index)?;
        let at = self.cell_offset(d, r, c)?;
        // the neighbors of the breakpoint: the pairs (index - 1, index) and (index, index + 1) that do not rise. Only
        // those are judged: an axis already not rising (equal breakpoints, stored descending) stays editable, and an edit
        // is refused only when it makes one of the two worse than it was
        let flat = |all: &[f64]| -> Vec<usize> {
            index
                .checked_sub(1)
                .into_iter()
                .chain([index])
                .filter(|i| {
                    *i + 1 < all.len()
                        && all[*i + 1].partial_cmp(&all[*i]) != Some(std::cmp::Ordering::Greater)
                })
                .collect()
        };
        let before: Vec<f64> = self.values(rom, d)?.concat();
        let had = flat(&before);
        let judge = |all: &[f64], what: &str| -> Result<(), DefError> {
            let now = flat(all);
            if now.len() <= had.len() && now.iter().all(|i| had.contains(i)) {
                return Ok(());
            }
            let i = *now.iter().find(|i| !had.contains(i)).unwrap_or(&now[0]);
            Err(DefError::Bad(format!(
                "{} as breakpoint {} would leave the {} axis not rising{what} (breakpoint {} is {}, breakpoint {} is {}): breakpoints must rise{}",
                said_num(all[index], d.decimals),
                index + 1,
                side.name(),
                i + 1,
                said_num(all[i], d.decimals),
                i + 2,
                said_num(all[i + 1], d.decimals),
                if had.is_empty() {
                    ""
                } else {
                    " (this axis already does not rise next to it, and this makes it no better)"
                }
            )))
        };
        let mut asked = before.clone();
        asked[index] = value;
        judge(&asked, "")?;
        let was = rom.read(at, d.cell)?;
        let stored = self.set(rom, d, r, c, value)?;
        let after: Vec<f64> = self.values(rom, d)?.concat();
        if let Err(x) = judge(&after, " as the cell stores it") {
            rom.write(at, d.cell, was)?;
            return Err(x);
        }
        Ok(stored)
    }

    /// Moves the stored number of cell (row, col) of `d` by `n` steps, in the direction its real value goes up (a formula
    /// with the values it uses as they are in `rom`); returns the value as stored. Refused: a step past the end of the
    /// cell's type or one the formula does not show (either changes nothing), a value past the definition's limits, and
    /// a cell whose value Icarus may show wrong (`refusal`).
    pub fn step(
        &self,
        rom: &mut Rom,
        d: &Data,
        row: usize,
        col: usize,
        n: i64,
    ) -> Result<f64, DefError> {
        self.step_with_checks(rom, d, row, col, n, CHECKS_DONE)
    }

    /// `step` with `done` as the checks done.
    pub(crate) fn step_with_checks(
        &self,
        rom: &mut Rom,
        d: &Data,
        row: usize,
        col: usize,
        n: i64,
        done: &[&str],
    ) -> Result<f64, DefError> {
        let at = self.cell_offset(d, row, col)?;
        self.refusal(Some(d), at..at + d.cell.bytes(), done)?;
        let raw = rom.read(at, d.cell)?;
        let math = self.math(rom, d)?;
        let up = math.eval(raw + 1.0) >= math.eval(raw);
        let mut new = raw + if up { n as f64 } else { -n as f64 };
        if d.cell.float {
            // what the cell will hold: a 32-bit float rounds the sum to its own precision
            if d.cell.bits == 32 {
                new = new as f32 as f64;
            }
            if new == raw || !new.is_finite() {
                return Err(DefError::Bad(format!(
                    "a step of {n} is finer than a {}-bit floating-point number holds at {raw}, so it changes \
                     nothing",
                    d.cell.bits
                )));
            }
        }
        let (lo, hi) = d.cell.range();
        if !d.cell.float && (new < lo as f64 || new > hi as f64) {
            return Err(DefError::Bad(format!(
                "the cell already holds its type's {} number ({raw}), so a step that way changes nothing",
                if new < lo as f64 { "lowest" } else { "highest" }
            )));
        }
        let real = math.eval(new);
        if real == math.eval(raw) {
            return Err(DefError::Bad(
                "the formula gives the same value whatever is stored here (with the values it uses as they are), so \
                 a step changes nothing that shows"
                    .into(),
            ));
        }
        if d.min.is_some_and(|m| real < m) || d.max.is_some_and(|m| real > m) {
            return Err(DefError::Bad(format!(
                "{} is outside the definition's limits",
                fmt_num(real, d.decimals)
            )));
        }
        rom.write(at, d.cell, new)?;
        Ok(math.eval(rom.read(at, d.cell)?))
    }

    /// For bytes changed other than through `set`, `step` and `set_flag` (a version's bytes put back as they were kept, an
    /// edit undone, redone or taken back), a line for each element whose own bytes they touch that an edit would be
    /// refused for now (`refusal`), naming it and the open check.
    pub fn unchecked_notes(&self, changes: &[std::ops::Range<usize>]) -> Vec<String> {
        self.elements
            .iter()
            .filter(|e| {
                self.own_spans(e)
                    .iter()
                    .any(|s| changes.iter().any(|c| s.start < c.end && c.start < s.end))
            })
            .filter_map(|e| {
                let mut rests = Vec::new();
                self.rests_on(e, &mut rests, &mut Vec::new());
                let u = rests
                    .into_iter()
                    .find(|u| !CHECKS_DONE.contains(&u.check()))?;
                Some(format!(
                    "\"{}\" is not edited while check {} is open ({}); these bytes change it as they were kept, not through an edit",
                    e.title,
                    u.check(),
                    u.reason()
                ))
            })
            .collect()
    }

    /// The open checks (backlog rows not in `CHECKS_DONE`) that `e`'s own reading rests on, each once: while any is
    /// open, an edit of its values is refused (ICA-199). The Maps page counts such maps in its status line.
    pub fn open_checks(&self, e: &Element) -> Vec<&'static str> {
        let mut rests = Vec::new();
        self.rests_on(e, &mut rests, &mut Vec::new());
        let mut out: Vec<&'static str> = rests
            .into_iter()
            .map(Unchecked::check)
            .filter(|c| !CHECKS_DONE.contains(c))
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Why an edit of the bytes `at` (of `d`, when it is a cell's) is refused, if it is: while a check is open
    /// (`CHECKS_DONE` with `done` in its place), no element resting on it is edited, the edited cell's own formula and
    /// every element whose own bytes (its values, its stored axes, a switch's byte) include `at` counted. A value Icarus
    /// may show wrong is itself a risk to the module the image goes to, so this errs toward refusing.
    fn refusal(
        &self,
        d: Option<&Data>,
        at: std::ops::Range<usize>,
        done: &[&str],
    ) -> Result<(), DefError> {
        let mut found: Vec<(Option<&str>, Unchecked)> = Vec::new();
        for e in &self.elements {
            if self
                .own_spans(e)
                .iter()
                .any(|s| s.start < at.end && at.start < s.end)
            {
                let mut rests = Vec::new();
                self.rests_on(e, &mut rests, &mut Vec::new());
                found.extend(rests.into_iter().map(|u| (Some(e.title.as_str()), u)));
            }
        }
        // a cell no element is known to hold still has its own formula
        if d.is_some_and(|d| !d.vars.is_empty()) {
            found.push((None, Unchecked::LinkedFormula));
        }
        match found.into_iter().find(|(_, u)| !done.contains(&u.check())) {
            None => Ok(()),
            Some((title, u)) => Err(DefError::Bad(format!(
                "{} is not edited while check {} is open: {}, so a value shown could be wrong",
                title.map_or("This cell".to_string(), |t| format!("\"{t}\"")),
                u.check(),
                u.reason()
            ))),
        }
    }

    /// What `e`'s reading rests on that has not been checked: what its reader listed, a formula of its own that uses other
    /// values, and what a linked axis's element rests on (`seen` stops loops).
    fn rests_on(&self, e: &Element, out: &mut Vec<Unchecked>, seen: &mut Vec<u32>) {
        out.extend(&e.rests_on);
        if var_lists(e).iter().any(|v| !v.is_empty()) {
            out.push(Unchecked::LinkedFormula);
        }
        if let Kind::Table(t) = &e.kind {
            for a in [&t.x, &t.y] {
                if let Axis::Link { id, .. } = a {
                    if !seen.contains(id) {
                        seen.push(*id);
                        if let Some(l) = self.by_id(*id) {
                            self.rests_on(l, out, seen);
                        }
                    }
                }
            }
        }
    }

    /// The bytes an element itself stores: its values, its stored axes' breakpoints, a switch's cell.
    fn own_spans(&self, e: &Element) -> Vec<std::ops::Range<usize>> {
        match &e.kind {
            Kind::Constant(d) => self.span(d).into_iter().collect(),
            Kind::Table(t) => {
                let mut v: Vec<_> = self.span(&t.z).into_iter().collect();
                for a in [&t.x, &t.y] {
                    if let Axis::Stored(d) = a {
                        v.extend(self.span(d));
                    }
                }
                v
            }
            Kind::Flag(f) => self
                .offset(f.address)
                .ok()
                .map(|o| o..o + f.cell.bytes())
                .into_iter()
                .collect(),
        }
    }

    /// An axis's breakpoints in real units and the decimals they are shown with; None for an axis that has none
    /// (positions only, or labels written in the definition).
    pub fn axis_numbers(&self, rom: &Rom, axis: &Axis) -> Result<Option<(Vec<f64>, u8)>, DefError> {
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

    pub(crate) fn axis_labels(
        &self,
        rom: &Rom,
        axis: &Axis,
        count: usize,
    ) -> Result<Vec<String>, DefError> {
        Ok(match (self.axis_numbers(rom, axis)?, axis) {
            (Some((v, decimals)), _) => v.into_iter().map(|n| fmt_num(n, decimals)).collect(),
            (None, Axis::Labels(l)) => l.clone(),
            (None, _) => (0..count).map(|i| i.to_string()).collect(),
        })
    }

    /// A table's axes and values. The values come first: reading them checks that the last cell lies in the image, so
    /// an axis of positions is never numbered past what the image holds (a count of 10^12 made 10^12 labels first).
    pub fn table(&self, rom: &Rom, t: &Table) -> Result<TableValues, DefError> {
        let z = self.values(rom, &t.z)?;
        Ok(TableValues {
            x: self.axis_labels(rom, &t.x, t.z.cols)?,
            y: self.axis_labels(rom, &t.y, t.z.rows)?,
            z,
        })
    }

    /// The elements whose numbers could not fit in any image Icarus opens (`identity::MAX_BYTES`), each with the
    /// reason: values or stored breakpoints of more rows times columns than that. Readers leave them out at load, so a
    /// count from a file never sizes anything before an image is read.
    pub fn oversized(&self) -> Vec<(usize, String)> {
        let limit = crate::identity::MAX_BYTES as u128;
        let fits = |d: &Data, what: &str| -> Result<(), String> {
            let bytes = (d.rows as u128) * (d.cols as u128) * d.cell.bytes() as u128;
            if bytes > limit {
                Err(format!(
                    "{what} are {} x {} cells, more than any image Icarus opens ({} MiB) holds",
                    d.rows,
                    d.cols,
                    limit >> 20
                ))
            } else {
                Ok(())
            }
        };
        let mut out = Vec::new();
        for (i, e) in self.elements.iter().enumerate() {
            let r = match &e.kind {
                Kind::Constant(d) => fits(d, "its values"),
                Kind::Table(t) => fits(&t.z, "its values").and_then(|_| {
                    for (a, name) in [
                        (&t.x, "its column axis's breakpoints"),
                        (&t.y, "its row axis's breakpoints"),
                    ] {
                        if let Axis::Stored(d) = a {
                            fits(d, name)?;
                        }
                    }
                    Ok(())
                }),
                Kind::Flag(_) => Ok(()),
            };
            if let Err(why) = r {
                out.push((i, why));
            }
        }
        out
    }

    /// Takes out the elements `oversized` names; returns a line for each ("title: why").
    pub(crate) fn drop_oversized(&mut self) -> Vec<String> {
        let mut out: Vec<String> = self
            .oversized()
            .into_iter()
            .rev()
            .map(|(i, why)| {
                let t = self.elements.remove(i).title;
                format!("{}: {why}", if t.is_empty() { "(untitled)" } else { &t })
            })
            .collect();
        out.reverse();
        out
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

    /// Switches a flag on or off (only its mask's bits change); refused where an element on its byte may be shown wrong
    /// (`refusal`).
    pub fn set_flag(&self, rom: &mut Rom, f: &Flag, on: bool) -> Result<(), DefError> {
        let at = self.offset(f.address)?;
        self.refusal(None, at..at + f.cell.bytes(), CHECKS_DONE)?;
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

    /// Per element, whether it covers any byte of `ranges` (as `covering`, for many ranges at once): the ranges merged and
    /// each element's spans worked out once, so a tune of thousands of changes is not a pass over every element for each.
    pub fn covered(&self, ranges: &[std::ops::Range<usize>]) -> Vec<bool> {
        let mut sorted: Vec<std::ops::Range<usize>> =
            ranges.iter().filter(|r| r.start < r.end).cloned().collect();
        sorted.sort_by_key(|r| r.start);
        let mut merged: Vec<std::ops::Range<usize>> = Vec::new();
        for r in sorted {
            match merged.last_mut() {
                Some(l) if r.start <= l.end => l.end = l.end.max(r.end),
                _ => merged.push(r),
            }
        }
        let mut spans = Vec::new();
        self.elements
            .iter()
            .map(|e| {
                spans.clear();
                self.spans_into(e, &mut spans, &mut Vec::new());
                spans.iter().any(|s| {
                    let i = merged.partition_point(|r| r.end <= s.start);
                    merged.get(i).is_some_and(|r| r.start < s.end)
                })
            })
            .collect()
    }

    /// How many bytes of `ranges` no element reads: the elements' spans worked out once and merged, then the ranges
    /// subtracted (not a pass over every element for each byte).
    pub fn unread_len(&self, ranges: &[std::ops::Range<usize>]) -> usize {
        let mut all = Vec::new();
        let mut seen = Vec::new();
        for e in &self.elements {
            seen.clear();
            self.spans_into(e, &mut all, &mut seen);
        }
        all.retain(|s| s.start < s.end);
        all.sort_by_key(|s| s.start);
        let mut union: Vec<std::ops::Range<usize>> = Vec::new();
        for s in all {
            match union.last_mut() {
                Some(l) if s.start <= l.end => l.end = l.end.max(s.end),
                _ => union.push(s),
            }
        }
        ranges
            .iter()
            .map(|r| {
                let mut left = r.len();
                let from = union.partition_point(|u| u.end <= r.start);
                for u in union[from..].iter().take_while(|u| u.start < r.end) {
                    left -= u.end.min(r.end) - u.start.max(r.start);
                }
                left
            })
            .sum()
    }

    /// Every byte range `e` reads (its cells, stored axes, linked elements and the values its formulas use): what a
    /// classification of the element covers (ICA-135).
    pub fn element_spans(&self, e: &Element) -> Vec<std::ops::Range<usize>> {
        let mut out = Vec::new();
        self.spans_into(e, &mut out, &mut Vec::new());
        out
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

/// Whether stored number `raw` shows the value nearest `value` that a cell can hold, not one held at the end of the
/// cell's type (`invert_int` keeps to the type) or stuck at a peak of a formula that turns: `value` lies within half a
/// step of what `raw` shows, the step taken toward `value` (to the stored number one more or one less, whichever shows a
/// value on `value`'s side). No such step (a peak), or one the formula does not give a number for (1000/X at 0), and a
/// value other than the one shown is refused.
fn nearest(math: &Expr, raw: f64, value: f64) -> bool {
    let got = math.eval(raw);
    let off = value - got;
    // the error of the arithmetic alone, so the half step decides everything else (a 32-bit cell near its top too)
    let slack = 4.0 * f64::EPSILON * got.abs();
    if off.abs() <= slack {
        return true;
    }
    [raw + 1.0, raw - 1.0]
        .iter()
        .map(|r| math.eval(*r) - got)
        .filter(|step| step.signum() == off.signum() && *step != 0.0)
        .reduce(|a, b| if a.abs() <= b.abs() { a } else { b })
        .is_some_and(|step| step.is_finite() && off.abs() <= step.abs() / 2.0 + slack)
}

/// `n` for a message (a refusal): to `decimals` and three more, the zeros at the end dropped ("71", "70.278"), never
/// -0; not a raw float's every digit.
pub fn said_num(n: f64, decimals: u8) -> String {
    let s = fmt_num(n, decimals.saturating_add(3));
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

/// `n` with `decimals` decimals; a value that rounds to zero is shown as 0, never -0.
pub fn fmt_num(n: f64, decimals: u8) -> String {
    let s = format!("{:.*}", decimals as usize, n);
    match s.strip_prefix('-') {
        Some(rest) if rest.chars().all(|c| c == '0' || c == '.') => rest.to_string(),
        _ => s,
    }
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
            rests_on: vec![],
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

    /// Two tables whose columns are the same stored axis (4 bytes at 0x00: 10, 20, 30, 40, a unit a step), each with
    /// its own values (0x10 and 0x20, 4 cells). Nothing from a vehicle.
    fn shared_axis() -> (Definition, Rom) {
        let axis = || Axis::Stored(data(0x00, 1, 4, "X"));
        let table = |id, title: &str, at| {
            el(
                id,
                title,
                Kind::Table(Table {
                    x: axis(),
                    y: Axis::Index(1),
                    z: data(at, 1, 4, "X"),
                }),
            )
        };
        let def = Definition {
            elements: vec![
                table(1, "Boost target", 0x10),
                table(2, "Boost limit", 0x20),
            ],
            ..Definition::default()
        };
        let mut img = vec![0u8; 0x30];
        img[..4].copy_from_slice(&[10, 20, 30, 40]);
        (def, Rom::new(img))
    }

    /// ICA-146: two tables read one stored axis; editing it names the other, writes the bytes once.
    #[test]
    fn a_shared_axis_is_listed_and_written_once() {
        let (def, mut rom) = shared_axis();
        let e = &def.elements[0];
        let shared = def.axis_sharers(e, Side::X, 2).unwrap();
        assert_eq!(shared.len(), 1);
        assert_eq!(shared[0].title, "Boost limit");
        assert_eq!(def.set_axis(&mut rom, e, Side::X, 2, 35.0).unwrap(), 35.0);
        assert_eq!(rom.changes(), vec![2..3], "one byte, once");
        // both tables now read 35 there
        for t in &def.elements {
            let Kind::Table(t) = &t.kind else { panic!() };
            assert_eq!(
                def.table(&rom, t).unwrap().x,
                ["10.0", "20.0", "35.0", "40.0"]
            );
        }
        // an axis that is not stored is not edited
        let mut other = def.elements[0].clone();
        if let Kind::Table(t) = &mut other.kind {
            t.x = Axis::Index(4);
        }
        assert!(def.set_axis(&mut rom, &other, Side::X, 0, 5.0).is_err());
    }

    #[test]
    fn a_breakpoint_that_is_not_rising_is_refused() {
        let (def, mut rom) = shared_axis();
        let e = &def.elements[0];
        for (i, v) in [(2, 20.0), (2, 45.0), (0, 25.0), (1, 5.0)] {
            let err = def.set_axis(&mut rom, e, Side::X, i, v).unwrap_err();
            assert!(err.to_string().contains("rising"), "{err}");
        }
        assert!(rom.changes().is_empty(), "nothing written");
        assert!(def.set_axis(&mut rom, e, Side::X, 4, 50.0).is_err());
        // the definition's limits still apply
        let mut limited = def.clone();
        if let Kind::Table(t) = &mut limited.elements[0].kind {
            if let Axis::Stored(d) = &mut t.x {
                d.max = Some(32.0);
            }
        }
        assert!(limited
            .set_axis(&mut rom, &limited.elements[0], Side::X, 2, 35.0)
            .is_err());
        assert!(rom.changes().is_empty());
    }

    /// An axis already not rising (equal breakpoints, or stored descending) is not locked: an edit that does not make the
    /// breakpoint's neighbors worse is made, one that does is refused and says so.
    #[test]
    fn an_axis_not_rising_can_still_be_repaired() {
        let (def, mut rom) = shared_axis();
        let e = &def.elements[0];
        rom.write(1, Cell::U8, 0.0).unwrap();
        rom.write(0, Cell::U8, 0.0).unwrap();
        // 0, 0, 30, 40: breakpoint 2 (index 1) repaired to 15
        assert_eq!(def.set_axis(&mut rom, e, Side::X, 1, 15.0).unwrap(), 15.0);
        assert_eq!(&rom.bytes()[..4], &[0, 15, 30, 40]);
        // 10, 20, 15, 40: the dip is stored as it is; editing past it that keeps it as it was is made, one that breaks a
        // pair that rose is refused
        for (i, v) in [10u8, 20, 15, 40].into_iter().enumerate() {
            rom.write(i, Cell::U8, v as f64).unwrap();
        }
        assert!(def.set_axis(&mut rom, e, Side::X, 3, 50.0).is_ok());
        let err = def.set_axis(&mut rom, e, Side::X, 3, 12.0).unwrap_err();
        assert!(err.to_string().contains("rising"), "{err}");
        assert_eq!(&rom.bytes()[..4], &[10, 20, 15, 50]);
    }

    /// The value asked rises, but the cell stores the nearest number it holds, which does not: the write is taken back.
    #[test]
    fn a_rounded_breakpoint_that_does_not_rise_is_rolled_back() {
        let def = Definition {
            elements: vec![el(
                1,
                "Fine axis",
                Kind::Table(Table {
                    x: Axis::Stored(data(0x00, 1, 3, "X/10")),
                    y: Axis::Index(1),
                    z: data(0x10, 1, 3, "X"),
                }),
            )],
            ..Definition::default()
        };
        let mut img = vec![0u8; 0x20];
        img[..3].copy_from_slice(&[10, 20, 30]);
        let mut rom = Rom::new(img);
        let e = &def.elements[0];
        // 1.04 asked is above 1.0, but 1.04 * 10 stores as 10: 1.0 again
        let err = def.set_axis(&mut rom, e, Side::X, 1, 1.04).unwrap_err();
        assert!(err.to_string().contains("as the cell stores it"), "{err}");
        assert_eq!(&rom.bytes()[..3], &[10, 20, 30], "rolled back");
        assert!(rom.changes().is_empty());
    }

    #[test]
    fn many_changed_ranges_find_the_elements_they_touch() {
        let (def, _) = shared_axis();
        // both tables read 0x00..0x04; Boost target's cells are 0x10..0x14, Boost limit's 0x20..0x24
        assert_eq!(def.covered(&[0x11..0x12, 0x30..0x31]), [true, false]);
        assert_eq!(
            def.covered(&[0x21..0x22, 0x20..0x23, 0x23..0x24]),
            [false, true]
        );
        assert_eq!(def.covered(&[2..3, 2..3]), [true, true]);
        assert_eq!(def.covered(&[]), [false, false]);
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

    /// An existing bug found in the review of ICA-142: the value asked was checked against the limits before it was
    /// rounded to a number the cell holds, so the rounding could store past a limit. With X/2 - 0.25 in a byte and a
    /// maximum of 59, 59 asked was 118.5 stored, rounded to 119: 59.25. Now the number is moved one toward the inside
    /// (118: 58.75), on the minimum's side too (a falling formula), and refused when the cell holds nothing nearer
    /// inside the limits. A 32-bit float that rounds past its limit (0.1 is just above 0.1 as a 32-bit float) is moved
    /// to the next float inside. A step past a limit was refused already (`step` checks what it stores).
    #[test]
    fn a_value_rounded_to_the_cell_stays_inside_the_limits() {
        let def = Definition::default();
        let mut d = data(0, 1, 2, "X/2-0.25");
        d.max = Some(59.0);
        let mut rom = Rom::new(vec![0; 2]);
        assert_eq!(def.set(&mut rom, &d, 0, 0, 59.0).unwrap(), 58.75);
        assert_eq!(rom.bytes()[0], 118);
        // every cell of a block goes the same way (`edit_cells` sets each through `set`)
        let e = el(
            1,
            "Limit",
            Kind::Table(Table {
                x: Axis::Index(2),
                y: Axis::Index(1),
                z: d.clone(),
            }),
        );
        let mut block_rom = Rom::new(vec![0; 2]);
        let changes = def
            .edit_cells(
                &mut block_rom,
                &e,
                crate::block::Block::whole(&d),
                &crate::block::Op::Set(59.0),
            )
            .unwrap();
        assert!(changes.iter().all(|c| c.new == 58.75), "{changes:?}");
        assert_eq!(block_rom.bytes(), &[118, 118]);
        let err = def.step(&mut rom, &d, 0, 0, 1).unwrap_err().to_string();
        assert!(err.contains("outside the definition's limits"), "{err}");
        assert_eq!(rom.bytes()[0], 118);
        // a falling formula: the minimum's side
        let mut down = data(0, 1, 2, "-X/2+0.25");
        down.min = Some(-59.0);
        assert_eq!(def.set(&mut rom, &down, 0, 1, -59.0).unwrap(), -58.75);
        assert_eq!(rom.bytes()[1], 118);
        // nothing the cell holds inside the limits near the value: refused, nothing written
        let mut narrow = data(0, 1, 2, "X/2-0.25");
        (narrow.min, narrow.max) = (Some(0.1), Some(0.2));
        let before = rom.bytes().to_vec();
        let err = def
            .set(&mut rom, &narrow, 0, 0, 0.15)
            .unwrap_err()
            .to_string();
        assert_eq!(
            err,
            "0.15 is stored as 0.25, the nearest value the cell holds, which is outside the definition's limits (0.1 \
             to 0.2), and the cell holds none nearer inside them"
        );
        assert_eq!(rom.bytes(), &before[..]);
        // a 32-bit float: 0.1 rounds up as one; the next float down is stored
        let mut f = data(0, 1, 1, "X");
        (f.cell.float, f.cell.bits, f.max) = (true, 32, Some(0.1));
        let mut rom = Rom::new(vec![0; 4]);
        assert!((0.1f32 as f64) > 0.1);
        let stored = def.set(&mut rom, &f, 0, 0, 0.1).unwrap();
        assert!(
            stored <= 0.1 && stored == (0.1f32.next_down() as f64),
            "{stored}"
        );
    }

    /// `set` itself (the command's single cell, and every cell of a block) stores only a number its cell can hold, as
    /// near the value asked as the cell allows: NaN and infinity are refused, a float past what 32 bits hold is refused
    /// (before, NaN went into a float cell as 7F C0 00 00), and an integer cell's number is not held at the end of its
    /// type or at the turn of a formula: the value must lie within half a step of what is stored, the step taken toward
    /// the value (1000/X near X = 0 has none).
    #[test]
    fn set_stores_only_what_the_cell_can_hold() {
        let def = Definition::default();
        let mut half = data(0, 1, 1, "X/2");
        let mut rom = Rom::new(vec![0; 4]);
        assert_eq!(def.set(&mut rom, &half, 0, 0, 127.6).unwrap(), 127.5);
        let err = def
            .set(&mut rom, &half, 0, 0, 300.0)
            .unwrap_err()
            .to_string();
        assert_eq!(
            err,
            "300 is past what the cell can store: the nearest value it holds is 127.5"
        );
        assert!(def.set(&mut rom, &half, 0, 0, -1.0).is_err());
        for v in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let err = def.set(&mut rom, &half, 0, 0, v).unwrap_err().to_string();
            assert!(err.ends_with("is not a number a cell can hold"), "{err}");
        }
        half.cell.float = true;
        half.cell.bits = 32;
        half.math = Expr::identity();
        let mut rom = Rom::new(vec![0; 4]);
        for v in [f64::NAN, f64::INFINITY, 1e39] {
            assert!(def.set(&mut rom, &half, 0, 0, v).is_err(), "{v}");
        }
        assert_eq!(rom.bytes(), &[0, 0, 0, 0], "no NaN or infinity stored");
        assert_eq!(def.set(&mut rom, &half, 0, 0, 2.5).unwrap(), 2.5);

        // 1000/X: 700 is nearest 500 (X = 2), within half the step up to 1000; 2000 is past 1000 (X = 1), whose step
        // up (X = 0) gives no number
        let inv = data(0, 1, 1, "1000/X");
        let mut rom = Rom::new(vec![0; 4]);
        assert_eq!(def.set(&mut rom, &inv, 0, 0, 700.0).unwrap(), 500.0);
        assert!(def.set(&mut rom, &inv, 0, 0, 2000.0).is_err());
        assert_eq!(rom.bytes()[0], 2);
        // (X-10)^2 turns at X = 10 (0): -5 is past it on neither side
        let turn = data(0, 1, 1, "(X-10)*(X-10)");
        let err = def
            .set(&mut rom, &turn, 0, 0, -5.0)
            .unwrap_err()
            .to_string();
        assert!(err.contains("the nearest value it holds is 0.0"), "{err}");
        assert_eq!(rom.bytes()[0], 2, "nothing stored");
    }

    /// The edges of what a cell holds: a 32-bit integer cell near its top (4294967299 is not 4294967295: the tolerance is
    /// the arithmetic's error only), the largest 32-bit float as it is usually written, a step too fine for a 32-bit
    /// float at 1e8 (refused, nothing stored), and -0 never shown.
    #[test]
    fn the_edges_of_what_a_cell_holds() {
        let def = Definition::default();
        let mut wide = data(0, 1, 1, "X");
        wide.cell.bits = 32;
        let mut rom = Rom::new(vec![0; 4]);
        assert_eq!(
            def.set(&mut rom, &wide, 0, 0, 4294967295.0).unwrap(),
            4294967295.0
        );
        assert!(def.set(&mut rom, &wide, 0, 0, 4294967299.0).is_err());
        assert!(def.set(&mut rom, &wide, 0, 0, 4294967295.6).is_err());
        assert_eq!(rom.bytes(), &[0xFF; 4]);

        let mut float = wide.clone();
        float.cell.float = true;
        let mut rom = Rom::new(vec![0; 4]);
        def.set(&mut rom, &float, 0, 0, 3.4028235e38).unwrap();
        assert_eq!(rom.bytes(), &f32::MAX.to_be_bytes());
        assert!(def.set(&mut rom, &float, 0, 0, 3.5e38).is_err());
        def.set(&mut rom, &float, 0, 0, 1e8).unwrap();
        let err = def.step(&mut rom, &float, 0, 0, 1).unwrap_err().to_string();
        assert!(
            err.contains("finer than a 32-bit floating-point number holds"),
            "{err}"
        );
        assert_eq!(rom.bytes(), &1e8f32.to_be_bytes(), "nothing stored");
        assert_eq!(def.step(&mut rom, &float, 0, 0, 8).unwrap(), 100000008.0);

        assert_eq!(fmt_num(-0.0, 0), "0");
        assert_eq!(fmt_num(-0.04, 1), "0.0");
        assert_eq!(fmt_num(-0.06, 1), "-0.1");
    }

    /// ICA-199: a step returns the value as stored, and a step that would change nothing is refused with the reason: one
    /// past the end of the cell's type, and one through a formula that gives the same value whatever is stored (a value
    /// it uses of 0 in X*Y, with ICA-54 taken as done so the formula's own refusal does not come first).
    #[test]
    fn a_step_that_changes_nothing_is_refused() {
        let def = Definition::default();
        let d = data(0, 1, 1, "X/2");
        let mut rom = Rom::new(vec![254, 0]);
        assert_eq!(def.step(&mut rom, &d, 0, 0, 1).unwrap(), 127.5);
        let err = def.step(&mut rom, &d, 0, 0, 1).unwrap_err().to_string();
        assert!(err.contains("type's highest number (255)"), "{err}");
        assert_eq!(rom.bytes()[0], 255, "nothing stored past it");
        rom = Rom::new(vec![0, 0]);
        let err = def.step(&mut rom, &d, 0, 0, -1).unwrap_err().to_string();
        assert!(err.contains("type's lowest number (0)"), "{err}");

        let mut flat = data(0, 1, 1, "X");
        flat.math = Expr::parse_with("X*Y", &["Y"]).unwrap();
        flat.vars = vec![Var {
            name: "Y".into(),
            source: Source::Address {
                address: 1,
                cell: Cell::U8,
            },
        }];
        let mut rom = Rom::new(vec![5, 0]);
        let err = def.step(&mut rom, &flat, 0, 0, 1).unwrap_err().to_string();
        assert!(err.contains("ICA-54"), "{err}");
        let err = def
            .step_with_checks(&mut rom, &flat, 0, 0, 1, &["ICA-54"])
            .unwrap_err()
            .to_string();
        assert!(err.contains("same value whatever is stored"), "{err}");
        assert!(rom.changes().is_empty(), "nothing stored");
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
