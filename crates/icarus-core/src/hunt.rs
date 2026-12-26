//! Looking into an image that has no definition (ICA-149): searching it for numbers, finding copies of a block, and
//! proposing where maps might be (a rising run of breakpoints followed by a smooth block of cells), and what a tune
//! changed. A data search, not disassembly. Nothing here changes an image; a proposal becomes a definition only when
//! it is saved as an XDF (`to_definition`, then `xdf::save`), which is a new file for TunerPro to open.

use crate::def::{Axis, Data, Definition, Element, Kind, Table};
use crate::expr::Expr;
use crate::rom::Cell;
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

/// The most copies of a block reported (a block of one repeated byte is "found" everywhere).
pub const MAX_COPIES: usize = 256;
/// The fewest breakpoints an axis of a proposed map has, and the most.
pub const MIN_AXIS: usize = 4;
pub const MAX_AXIS: usize = 64;
/// How rough a block may be and still be proposed: the mean difference between neighbors, as a part of the block's range.
const SMOOTH: f64 = 0.18;

fn cell(bits: u8, le: bool) -> Cell {
    Cell {
        bits,
        signed: false,
        little_endian: le,
        float: false,
    }
}

/// The unsigned number of `bits` (8, 16 or 32) at `at` in `img`, in the byte order given.
pub fn read(img: &[u8], at: usize, bits: u8, le: bool) -> Option<u64> {
    let n = bits as usize / 8;
    let b = img.get(at..at.checked_add(n)?)?;
    Some(if le {
        b.iter().rev().fold(0u64, |a, x| (a << 8) | *x as u64)
    } else {
        b.iter().fold(0u64, |a, x| (a << 8) | *x as u64)
    })
}

/// A search: `values` one after another as cells of `bits` (8, 16, 32) in the byte order `le`, each within `tolerance` of
/// the number asked for.
#[derive(Clone, Debug)]
pub struct Search {
    pub values: Vec<i64>,
    pub bits: u8,
    pub le: bool,
    pub tolerance: u64,
}

impl Search {
    /// Refuses what would search for something other than what was asked: a cell that is not 8, 16 or 32 bits, or a
    /// number the cell cannot hold (70000 in 16 bits would be looked for as 4464, -1 in 8 bits as 0xFF).
    pub fn check(&self) -> Result<(), String> {
        if !matches!(self.bits, 8 | 16 | 32) {
            return Err(format!("{} bits: a cell is 8, 16 or 32 bits", self.bits));
        }
        let top = (1u64 << self.bits) - 1;
        for v in &self.values {
            if *v < 0 || *v as u64 > top {
                return Err(format!(
                    "{v} does not fit a u{} cell (0 to {top}); choose a wider cell",
                    self.bits
                ));
            }
        }
        Ok(())
    }
}

/// The offsets where the run of `s.values` is in `img` (any offset, so a table not on a cell boundary is found too).
/// An error for a search `Search::check` refuses.
pub fn find(img: &[u8], s: &Search) -> Result<Vec<usize>, String> {
    s.check()?;
    let n = s.bits as usize / 8;
    if s.values.is_empty() || img.len() < n * s.values.len() {
        return Ok(Vec::new());
    }
    let want: Vec<u64> = s.values.iter().map(|v| *v as u64).collect();
    Ok((0..=img.len() - n * want.len())
        .filter(|&at| {
            want.iter().enumerate().all(|(i, w)| {
                read(img, at + i * n, s.bits, s.le)
                    .is_some_and(|got| got.abs_diff(*w) <= s.tolerance)
            })
        })
        .collect())
}

/// The most bytes `copies` compares before it stops (a block that nearly matches at every offset of a huge image).
const COPIES_WORK: u64 = 1 << 31;

/// The other offsets where the bytes of `block` (an offset range of `img`) are found again, for blocks mirrored in an image
/// (a table kept twice). At most `MAX_COPIES`; a block under 4 bytes has none reported. The first and last bytes are
/// compared before the rest, and the search stops after `COPIES_WORK` bytes compared.
pub fn copies(img: &[u8], block: Range<usize>) -> Vec<usize> {
    let Some(b) = img.get(block.clone()).filter(|b| b.len() >= 4) else {
        return Vec::new();
    };
    let (first, last) = (b[0], b[b.len() - 1]);
    let mut out = Vec::new();
    let mut work = 0u64;
    for at in 0..=img.len() - b.len() {
        if img[at] != first || img[at + b.len() - 1] != last || at == block.start {
            continue;
        }
        work += b.len() as u64;
        if work > COPIES_WORK {
            break;
        }
        if &img[at..at + b.len()] == b {
            out.push(at);
            if out.len() == MAX_COPIES {
                break;
            }
        }
    }
    out
}

/// One axis a candidate map was found with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AxisAt {
    pub offset: usize,
    pub count: usize,
}

/// A place that looks like a map or a curve: breakpoints rising, then the cells.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub bits: u8,
    pub le: bool,
    /// Across the top.
    pub x: AxisAt,
    /// Down the side (none: a curve).
    pub y: Option<AxisAt>,
    pub data: usize,
    pub rows: usize,
    pub cols: usize,
}

impl Candidate {
    pub fn cells(&self) -> usize {
        self.rows * self.cols
    }
    /// Every byte the candidate takes: axes and cells.
    pub fn span(&self) -> Range<usize> {
        self.x.offset.min(self.data)..self.data_span().end
    }
    /// The bytes of the cells alone.
    pub fn data_span(&self) -> Range<usize> {
        self.data..self.data + self.cells() * (self.bits as usize / 8)
    }
    pub fn name(&self) -> String {
        let order = if self.bits == 8 {
            ""
        } else if self.le {
            " little-endian"
        } else {
            " big-endian"
        };
        format!(
            "0x{:X}: {}x{} u{}{order}",
            self.data, self.rows, self.cols, self.bits
        )
    }
}

/// The length of the strictly rising run of cells starting at `at` (at most `MAX_AXIS` + 1).
fn run_len(img: &[u8], at: usize, bits: u8, le: bool) -> usize {
    let w = bits as usize / 8;
    let mut n = 0;
    let mut last = None;
    while let Some(v) = read(img, at + n * w, bits, le) {
        if last.is_some_and(|l| v <= l) {
            break;
        }
        last = Some(v);
        n += 1;
        if n > MAX_AXIS {
            break;
        }
    }
    n
}

/// Buffers `roughness` reuses from one try to the next.
#[derive(Default)]
struct Scratch {
    z: Vec<f64>,
    steps: Vec<f64>,
}

/// How rough a block of `rows` x `cols` cells is: the mean difference between neighbors over the range (None: flat, or
/// beyond the image).
fn roughness(
    img: &[u8],
    at: usize,
    rows: usize,
    cols: usize,
    bits: u8,
    le: bool,
    sc: &mut Scratch,
) -> Option<f64> {
    let w = bits as usize / 8;
    // beyond the image: no cell is read
    if at.checked_add(rows * cols * w)? > img.len() {
        return None;
    }
    let z = &mut sc.z;
    z.clear();
    for i in 0..rows * cols {
        z.push(read(img, at + i * w, bits, le)? as f64);
    }
    let (lo, hi) = z
        .iter()
        .fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
    if hi <= lo {
        return None;
    }
    let steps = &mut sc.steps;
    steps.clear();
    for r in 0..rows {
        for c in 0..cols {
            if c + 1 < cols {
                steps.push((z[r * cols + c] - z[r * cols + c + 1]).abs());
            }
            if r + 1 < rows {
                steps.push((z[r * cols + c] - z[(r + 1) * cols + c]).abs());
            }
        }
    }
    let mean = steps.iter().sum::<f64>() / steps.len().max(1) as f64;
    steps.sort_by(f64::total_cmp);
    let median = steps.get(steps.len() / 2).copied()?;
    // a step far beyond the usual one is an edge (an axis's last breakpoint, then cells; cells, then something else),
    // not a smooth neighbor
    let biggest = steps.last().copied()?;
    (biggest <= 10.0 * median.max(1.0)).then_some(mean / (hi - lo))
}

/// The most cell reads a search spends in all (shared among the three readings), and at one start offset. Data full of
/// rising runs (a lookup ramp repeated) would otherwise cost millions of reads at every offset.
pub const WORK_BUDGET: u64 = 120_000_000;
const PER_START: u64 = 150_000;

/// Control of a candidate search that may run on another thread: a cancel flag, how far it is, and what it cost.
#[derive(Debug)]
pub struct Hunt {
    cancel: AtomicBool,
    /// Cell reads spent so far.
    pub work: AtomicU64,
    /// Start offsets looked at, of `total` (three readings of the image per search).
    pub done: AtomicUsize,
    pub total: AtomicUsize,
    budget: u64,
    truncated: AtomicBool,
}

impl Default for Hunt {
    fn default() -> Hunt {
        Hunt::with_budget(WORK_BUDGET)
    }
}

impl Hunt {
    pub fn with_budget(budget: u64) -> Hunt {
        Hunt {
            cancel: AtomicBool::new(false),
            work: AtomicU64::new(0),
            done: AtomicUsize::new(0),
            total: AtomicUsize::new(0),
            budget,
            truncated: AtomicBool::new(false),
        }
    }
    /// Asks the search to stop (it returns what it has found).
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    /// The search stopped short: cancelled, or out of its budget (so the list may be missing candidates).
    pub fn truncated(&self) -> bool {
        self.truncated.load(Ordering::Relaxed) || self.cancelled()
    }
}

/// Places in `img` that look like maps and curves: strictly rising breakpoints (8 or 16 bit, either byte order) with
/// the cells of the same width right after (the columns' breakpoints, then the rows', then rows x columns cells; or one
/// axis and a curve's cells), the cells smooth (neighbors near each other). Candidates that overlap are reduced to the
/// largest. A guess to be looked at, never an edit: it is a definition only once saved as one.
pub fn find_maps(img: &[u8]) -> Vec<Candidate> {
    find_maps_with(img, &Hunt::default())
}

/// `find_maps` under a `Hunt`: stops when cancelled or out of budget (see `Hunt::truncated`), with what it has found so far.
/// A start offset already inside a candidate found from an earlier start (of the same alignment) is not tried again, and
/// no one start costs more than a fixed number of cell reads.
pub fn find_maps_with(img: &[u8], hunt: &Hunt) -> Vec<Candidate> {
    let mut found: Vec<(Candidate, f64)> = Vec::new();
    let passes = [(8u8, false), (16, false), (16, true)];
    hunt.total
        .fetch_add(img.len() * passes.len(), Ordering::Relaxed);
    let pass_budget = hunt.budget / passes.len() as u64;
    let mut sc = Scratch::default();
    'passes: for (bits, le) in passes {
        let w = bits as usize / 8;
        let pass_work = std::cell::Cell::new(0u64);
        // where the last candidate found from a start of each alignment ends
        let mut covered = [0usize; 2];
        for s in 0..img.len() {
            if s % 4096 == 0 {
                hunt.done
                    .fetch_add(4096.min(img.len() - s), Ordering::Relaxed);
                if hunt.cancelled() {
                    break 'passes;
                }
            }
            if pass_work.get() >= pass_budget {
                // the rest of this reading goes unlooked at
                hunt.truncated.store(true, Ordering::Relaxed);
                hunt.done.fetch_add(
                    img.len() - (s / 4096 * 4096 + 4096).min(img.len()),
                    Ordering::Relaxed,
                );
                break;
            }
            if s < covered[s % w] {
                continue;
            }
            // every offset is tried as a start: a byte before a table may happen to be smaller than its first
            // breakpoint and so run on into it
            let la = run_len(img, s, bits, le);
            if la < MIN_AXIS {
                continue;
            }
            let start_work = std::cell::Cell::new(0u64);
            let mut best: Option<(Candidate, f64)> = None;
            let mut consider = |c: Candidate, sc: &mut Scratch| {
                let cost = c.cells() as u64;
                if start_work.get() >= PER_START || pass_work.get() >= pass_budget {
                    hunt.truncated.store(true, Ordering::Relaxed);
                    return;
                }
                start_work.set(start_work.get() + cost);
                pass_work.set(pass_work.get() + cost);
                hunt.work.fetch_add(cost, Ordering::Relaxed);
                let Some(r) =
                    roughness(img, c.data, c.rows, c.cols, bits, le, sc).filter(|r| *r <= SMOOTH)
                else {
                    return;
                };
                // an axis that runs on into the first cells, or stops short of them, makes a shifted table with a few
                // rougher neighbors: the smoothest wins, larger blocks a little ahead, a curve behind a map
                // (a column axis that stops where its run of rising numbers does is a likelier one than one that stops
                // short of it)
                let score = r / (c.cells() as f64).sqrt()
                    * if c.y.is_some() { 1.0 } else { 2.0 }
                    * if c.x.count == la { 0.6 } else { 1.0 };
                if best.as_ref().is_none_or(|b| score < b.1) {
                    best = Some((c, score));
                }
            };
            // the columns' breakpoints are the run or its first cells; the rows' follow as a run of their own (or the
            // rest of this one), of any length up to where it stops rising, then the cells
            for c in MIN_AXIS..=la {
                let ys = s + c * w;
                for r in MIN_AXIS..=run_len(img, ys, bits, le) {
                    if start_work.get() >= PER_START || pass_work.get() >= pass_budget {
                        break;
                    }
                    consider(
                        Candidate {
                            bits,
                            le,
                            x: AxisAt {
                                offset: s,
                                count: c,
                            },
                            y: Some(AxisAt {
                                offset: ys,
                                count: r,
                            }),
                            data: ys + r * w,
                            rows: r,
                            cols: c,
                        },
                        &mut sc,
                    );
                }
            }
            // a curve: one axis, its cells
            if (6..=MAX_AXIS).contains(&la) {
                consider(
                    Candidate {
                        bits,
                        le,
                        x: AxisAt {
                            offset: s,
                            count: la,
                        },
                        y: None,
                        data: s + la * w,
                        rows: 1,
                        cols: la,
                    },
                    &mut sc,
                );
            }
            if let Some(b) = &best {
                covered[s % w] = covered[s % w].max(b.0.span().end);
            }
            found.extend(best);
        }
    }
    reduce(found)
}

fn overlap(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start < b.end && b.start < a.end
}

/// Overlapping candidates reduced to one: cells on their own width's boundary first (a word table is not read half a word
/// off by a controller that cannot), then the earliest (a shifted reading of the same table starts later), then the best score; listed by offset.
fn reduce(mut v: Vec<(Candidate, f64)>) -> Vec<Candidate> {
    let aligned = |c: &Candidate| {
        c.data.is_multiple_of(c.bits as usize / 8) && c.x.offset.is_multiple_of(c.bits as usize / 8)
    };
    v.sort_by(|a, b| {
        aligned(&b.0)
            .cmp(&aligned(&a.0))
            .then(a.0.span().start.cmp(&b.0.span().start))
            .then(a.1.total_cmp(&b.1))
    });
    let v: Vec<Candidate> = v.into_iter().map(|c| c.0).collect();
    let mut kept: Vec<Candidate> = Vec::new();
    for c in v {
        if !kept.iter().any(|k| overlap(&c.span(), &k.span())) {
            kept.push(c);
        }
    }
    kept.sort_by_key(|c| c.span().start);
    kept
}

/// The most changed runs `propose` lists (a tune of noise would otherwise list millions).
pub const MAX_RUNS: usize = 10_000;

/// What a stock and a tuned image differ by: the candidate maps (of either image) a change falls in, and the changed
/// runs in no candidate (each merged with changes under `gap` bytes away, at most `MAX_RUNS`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Proposal {
    pub maps: Vec<Candidate>,
    pub runs: Vec<Range<usize>>,
    /// The search was cancelled or ran out of its budget, or the runs were cut at `MAX_RUNS`: the lists are not all.
    pub truncated: bool,
}

/// Whether any of `sorted` (in order, none overlapping) overlaps `r`.
fn touches(sorted: &[Range<usize>], r: &Range<usize>) -> bool {
    let i = sorted.partition_point(|x| x.end <= r.start);
    sorted.get(i).is_some_and(|x| x.start < r.end)
}

pub fn propose(stock: &[u8], tuned: &[u8], gap: usize) -> Proposal {
    propose_with(stock, tuned, gap, &Hunt::default())
}

/// `propose` under a `Hunt` (cancel, progress, budget for each of the two searches).
pub fn propose_with(stock: &[u8], tuned: &[u8], gap: usize, hunt: &Hunt) -> Proposal {
    // in order and apart, so a candidate or a run is looked up by position, not against every other
    let changes = crate::rom::diff(stock, tuned);
    let n = stock.len().min(tuned.len());
    let mut maps: Vec<Candidate> = Vec::new();
    let mut spans: Vec<Range<usize>> = Vec::new();
    for img in [stock, tuned] {
        for c in find_maps_with(&img[..n], hunt) {
            let s = c.span();
            if touches(&changes, &s) && !spans.iter().any(|k| overlap(&s, k)) {
                spans.push(s);
                maps.push(c);
            }
        }
    }
    maps.sort_by_key(|c| c.span().start);
    spans = maps.iter().map(|c| c.span()).collect();
    let mut truncated = hunt.truncated();
    let mut runs: Vec<Range<usize>> = Vec::new();
    for r in changes {
        if r.start >= n || touches(&spans, &r) {
            continue;
        }
        let r = r.start..r.end.min(n);
        if let Some(l) = runs.last_mut().filter(|l| r.start <= l.end + gap) {
            l.end = l.end.max(r.end);
        } else if runs.len() >= MAX_RUNS {
            truncated = true;
            break;
        } else {
            runs.push(r);
        }
    }
    Proposal {
        maps,
        runs,
        truncated,
    }
}

fn data(at: usize, rows: usize, cols: usize, bits: u8, le: bool) -> Data {
    Data {
        address: at as u64,
        cell: cell(bits, le),
        rows,
        cols,
        column_major: false,
        minor_stride_bits: 0,
        major_stride_bits: 0,
        math: Expr::X,
        vars: Vec::new(),
        units: String::new(),
        decimals: 0,
        min: None,
        max: None,
    }
}

/// The candidates as a definition (an XDF once saved, `xdf::save`), each a table at its address with its breakpoints
/// stored in the image, in the stored numbers (no formula, no units: only the owner knows those).
pub fn to_definition(title: &str, maps: &[Candidate], image_len: usize) -> Definition {
    let elements = maps
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let axis = |a: AxisAt| Axis::Stored(data(a.offset, 1, a.count, c.bits, c.le));
            Element {
                id: Some(i as u32 + 1),
                title: format!("Candidate {}", c.name()),
                description:
                    "Found by a search of the image, not known to be a map: check it before trusting it"
                        .into(),
                categories: vec!["Candidates".into()],
                kind: Kind::Table(Table {
                    x: axis(c.x),
                    y: c.y.map_or(Axis::Index(c.rows), axis),
                    z: data(c.data, c.rows, c.cols, c.bits, c.le),
                }),
                rests_on: Vec::new(),
            }
        })
        .collect();
    Definition {
        title: title.to_string(),
        description: "Candidate maps found by a search".into(),
        image_size: Some(image_len),
        elements,
        ..Definition::default()
    }
}

impl Definition {
    /// The bytes an element's own numbers take (its cells and the breakpoints stored in the image), for shading a hex
    /// view: exactly the cells' bytes.
    pub fn own_bytes(&self, e: &Element) -> Vec<Range<usize>> {
        let mut out = Vec::new();
        let mut add = |d: &Data| {
            for r in 0..d.rows {
                for c in 0..d.cols {
                    if let Ok(o) = self.cell_offset(d, r, c) {
                        out.push(o..o + d.cell.bytes());
                    }
                }
            }
        };
        match &e.kind {
            Kind::Constant(d) => add(d),
            Kind::Table(t) => {
                add(&t.z);
                for a in [&t.x, &t.y] {
                    if let Axis::Stored(d) = a {
                        add(d);
                    }
                }
            }
            Kind::Flag(f) => out.extend(self.offset(f.address).ok().map(|o| o..o + f.cell.bytes())),
        }
        out
    }

    /// The least and most an element's own bytes reach (cheap: two cells a numbers block, no walk of all of them).
    pub fn own_bounds(&self, e: &Element) -> Option<Range<usize>> {
        let mut parts: Vec<Option<Range<usize>>> = Vec::new();
        match &e.kind {
            Kind::Constant(d) => parts.push(self.span(d)),
            Kind::Table(t) => {
                parts.push(self.span(&t.z));
                for a in [&t.x, &t.y] {
                    if let Axis::Stored(d) = a {
                        parts.push(self.span(d));
                    }
                }
            }
            Kind::Flag(f) => parts.push(self.offset(f.address).ok().map(|o| o..o + f.cell.bytes())),
        }
        parts
            .into_iter()
            .flatten()
            .reduce(|a, b| a.start.min(b.start)..a.end.max(b.end))
    }

    /// For each byte of `range`, the first element whose own numbers take it. Only an element whose bounds reach into the
    /// range has its cells walked.
    pub fn owners(&self, range: Range<usize>) -> Vec<Option<usize>> {
        let mut v = vec![None; range.len()];
        for (i, e) in self.elements.iter().enumerate() {
            if !self.own_bounds(e).is_some_and(|b| overlap(&b, &range)) {
                continue;
            }
            for r in self.own_bytes(e) {
                for at in r.start.max(range.start)..r.end.min(range.end) {
                    v[at - range.start].get_or_insert(i);
                }
            }
        }
        v
    }

    /// The bytes of a table's cells when they are one packed block (a block kept twice has those same bytes); none for
    /// cells strided or interleaved with other bytes.
    pub fn packed_block(&self, d: &Data) -> Option<Range<usize>> {
        let span = self.span(d)?;
        (span.len() == d.rows.checked_mul(d.cols)?.checked_mul(d.cell.bytes())?).then_some(span)
    }
}

/// One byte of a hex view: its value and what it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HexByte {
    pub value: u8,
    /// The element (index in the definition) whose numbers take this byte.
    pub owner: Option<usize>,
    /// Differs from stock.
    pub changed: bool,
}

/// `len` bytes of `img` from `start`, each with its owner (when a definition is given) and whether it differs from `stock`.
pub fn hex_bytes(
    img: &[u8],
    stock: &[u8],
    def: Option<&Definition>,
    start: usize,
    len: usize,
) -> Vec<HexByte> {
    let end = start.saturating_add(len).min(img.len());
    let start = start.min(end);
    let owners = def.map(|d| d.owners(start..end));
    (start..end)
        .map(|at| HexByte {
            value: img[at],
            owner: owners.as_ref().and_then(|o| o[at - start]),
            changed: stock.get(at).is_some_and(|s| *s != img[at]),
        })
        .collect()
}

/// A stored number as the Maps page shows it in Raw: what the cell holds as `stored` (its bytes read in the cell's order,
/// `read`), in decimal and in hex of the stored bits. A signed cell shows its signed decimal and the two's-complement
/// bits ("-2 / 0xFE"); a float cell shows its bits alone ("bits 0x3F800000").
pub fn raw_text(stored: u64, cell: &Cell) -> String {
    let digits = (cell.bytes() * 2).max(2);
    let bits = cell.bits.clamp(1, 64) as u32;
    let stored = if bits >= 64 {
        stored
    } else {
        stored & ((1u64 << bits) - 1)
    };
    if cell.float {
        return format!("bits 0x{stored:0digits$X}");
    }
    if cell.signed {
        let shift = 64 - bits;
        let n = ((stored << shift) as i64) >> shift;
        return format!("{n} / 0x{stored:0digits$X}");
    }
    format!("{stored} / 0x{stored:0digits$X}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rom::Rom;

    /// A made-up image: a plain pseudo-random filler no table in it resembles.
    fn filler(n: usize) -> Vec<u8> {
        let mut s = 0x2545_F491u32;
        (0..n)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                (s >> 11) as u8
            })
            .collect()
    }

    /// Plants a table of u16 cells (axes then cells) at `at`.
    fn plant(img: &mut [u8], at: usize, x: &[u16], y: &[u16], be: bool, base: u16) -> usize {
        let mut put = |at: &mut usize, v: u16| {
            let b = if be { v.to_be_bytes() } else { v.to_le_bytes() };
            img[*at..*at + 2].copy_from_slice(&b);
            *at += 2;
        };
        let mut p = at;
        for v in x {
            put(&mut p, *v);
        }
        for v in y {
            put(&mut p, *v);
        }
        let data = p;
        for r in 0..y.len() {
            for c in 0..x.len() {
                put(&mut p, base + (r * 40 + c * 25) as u16);
            }
        }
        data
    }

    #[test]
    fn a_run_is_found_at_both_places_and_nowhere_else() {
        let mut img = filler(2048);
        for at in [0x100, 0x400] {
            img[at..at + 6].copy_from_slice(&[0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC]);
        }
        let s = |bits, le, values: &[i64]| Search {
            values: values.to_vec(),
            bits,
            le,
            tolerance: 0,
        };
        assert_eq!(
            find(&img, &s(8, false, &[0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC])).unwrap(),
            [0x100, 0x400]
        );
        assert_eq!(
            find(&img, &s(16, false, &[0x1234, 0x5678, 0x9ABC])).unwrap(),
            [0x100, 0x400]
        );
        // little-endian reads 0x3412 0x7856: not there in the order asked
        assert!(find(&img, &s(16, true, &[0x1234, 0x5678, 0x9ABC]))
            .unwrap()
            .is_empty());
        assert_eq!(
            find(&img, &s(16, true, &[0x3412, 0x7856, 0xBC9A])).unwrap(),
            [0x100, 0x400]
        );
        // a tolerance finds the neighbors' numbers too
        let near = Search {
            tolerance: 2,
            ..s(16, false, &[0x1235, 0x5677, 0x9ABD])
        };
        assert_eq!(find(&img, &near).unwrap(), [0x100, 0x400]);
    }

    #[test]
    fn a_number_the_cell_cannot_hold_is_refused_not_masked() {
        let img = filler(512);
        let s = |bits, v: i64| Search {
            values: vec![v],
            bits,
            le: false,
            tolerance: 0,
        };
        assert!(find(&img, &s(16, 70000)).unwrap_err().contains("70000"));
        assert!(find(&img, &s(8, -1)).is_err());
        assert!(find(&img, &s(8, 256)).is_err());
        assert!(find(&img, &s(8, 255)).is_ok());
        assert!(find(&img, &s(12, 1)).unwrap_err().contains("8, 16 or 32"));
        assert!(find(&img, &s(64, 1)).is_err());
        assert!(find(&img, &s(32, 0xFFFF_FFFF)).is_ok());
    }

    #[test]
    fn a_table_copied_is_reported_as_a_copy() {
        let mut img = filler(2048);
        let x = [100, 200, 300, 400, 500];
        let y = [10, 20, 30, 40];
        let data = plant(&mut img, 0x80, &x, &y, true, 1000);
        let len = x.len() * y.len() * 2;
        let (a, b) = (0x80 + 18, 0x600 + 18);
        assert_eq!(a, data);
        let block = img[a..a + len].to_vec();
        img[b..b + len].copy_from_slice(&block);
        assert_eq!(copies(&img, a..a + len), [b]);
        assert_eq!(copies(&img, b..b + len), [a]);
        assert!(copies(&img, 0..2).is_empty());
    }

    fn image_with_three() -> (Vec<u8>, [usize; 3]) {
        let mut img = filler(8192);
        let a = plant(
            &mut img,
            0x200,
            &[500, 1000, 1500, 2000, 2500, 3000],
            &[20, 40, 60, 80, 100],
            true,
            3000,
        );
        let b = plant(
            &mut img,
            0x800,
            &[800, 1600, 2400, 3200, 4000],
            &[10, 20, 30, 40, 50, 60],
            false,
            6000,
        );
        let c = plant(
            &mut img,
            0x1400,
            &[1000, 2000, 3000, 4000],
            &[16, 32, 48, 64],
            true,
            9000,
        );
        (img, [a, b, c])
    }

    #[test]
    fn three_planted_tables_are_listed_with_their_axes() {
        let (img, at) = image_with_three();
        let found = find_maps(&img);
        for (data, rows, cols, x, le) in [
            (at[0], 5, 6, 0x200, false),
            (at[1], 6, 5, 0x800, true),
            (at[2], 4, 4, 0x1400, false),
        ] {
            let c = found
                .iter()
                .find(|c| c.data == data)
                .unwrap_or_else(|| panic!("table at 0x{data:X} not listed in {found:?}"));
            assert_eq!((c.rows, c.cols, c.bits, c.le), (rows, cols, 16, le));
            assert_eq!(
                c.x,
                AxisAt {
                    offset: x,
                    count: cols
                }
            );
            let y = c.y.unwrap();
            assert_eq!(y.offset, x + cols * 2);
            assert_eq!(y.count, rows);
        }
        // a bounded number of false positives in 8 KiB of filler
        assert!(
            found.len() <= 3 + 3,
            "{} candidates: {found:?}",
            found.len()
        );
    }

    #[test]
    fn a_diff_of_two_images_proposes_the_changed_table() {
        let (stock, at) = image_with_three();
        let mut tuned = stock.clone();
        // the second table's cells go up; a stray byte changes elsewhere
        for i in 0..12 {
            tuned[at[1] + i * 2 + 1] = tuned[at[1] + i * 2 + 1].saturating_add(1);
        }
        tuned[0x1F00] ^= 0xFF;
        let p = propose(&stock, &tuned, 8);
        assert!(p.maps.iter().any(|c| c.data == at[1]), "{p:?}");
        assert!(!p.maps.iter().any(|c| c.data == at[0] || c.data == at[2]));
        assert!(
            p.runs.contains(&(0x1F00..0x1F01)) || p.maps.iter().any(|c| c.span().contains(&0x1F00))
        );
    }

    #[test]
    fn a_proposal_saves_as_an_xdf_that_reloads_equal() {
        let (stock, at) = image_with_three();
        let mut tuned = stock.clone();
        // the first and third tables' cells change
        for t in [at[0], at[2]] {
            tuned[t + 1] = tuned[t + 1].wrapping_add(1);
        }
        let p = propose(&stock, &tuned, 8);
        assert_eq!(p.maps.len(), 2, "{p:?}");
        let def = to_definition("Candidates", &p.maps, tuned.len());
        let dir = crate::TestDir::new("hunt");
        let out = dir.join("c.xdf");
        crate::xdf::save(&def, &[], &out, false).unwrap();
        let back = crate::def::load(&out).unwrap();
        assert_eq!(back.definition.elements, def.elements);
        assert_eq!(back.definition.image_size, def.image_size);
        // the reloaded tables read the planted numbers: cell (r, c) of the first is 3000 + r*40 + c*25 (+1 for the
        // changed low byte of the tuned image), of the third 9000 + the same
        let rom = Rom::new(tuned);
        for (el, base, rows, cols) in [(0, 3000.0, 5, 6), (1, 9000.0, 4, 4)] {
            let Kind::Table(t) = &back.definition.elements[el].kind else {
                panic!()
            };
            let v = back.definition.table(&rom, t).unwrap();
            assert_eq!((v.z.len(), v.z[0].len()), (rows, cols));
            for (r, row) in v.z.iter().enumerate() {
                for (c, got) in row.iter().enumerate() {
                    let planted = base + (r * 40 + c * 25) as f64;
                    let want = if (r, c) == (0, 0) {
                        planted + 1.0
                    } else {
                        planted
                    };
                    assert_eq!(*got, want, "table {el} cell ({r}, {c})");
                }
            }
        }
    }

    #[test]
    fn the_hex_view_shades_exactly_the_elements_span() {
        let (img, at) = image_with_three();
        let maps = find_maps(&img);
        let def = to_definition("t", &maps[..1], img.len());
        let own = def.own_bytes(&def.elements[0]);
        let span = maps[0].span();
        let bytes = hex_bytes(&img, &img, Some(&def), 0, img.len());
        for (i, b) in bytes.iter().enumerate() {
            assert_eq!(b.value, img[i]);
            assert_eq!(b.owner.is_some(), span.contains(&i), "byte 0x{i:X}");
            assert_eq!(b.owner.is_some(), own.iter().any(|r| r.contains(&i)));
            assert!(!b.changed);
        }
        let mut tuned = img.clone();
        tuned[at[0]] ^= 1;
        let b = hex_bytes(&tuned, &img, Some(&def), at[0], 2);
        assert!(b[0].changed && !b[1].changed);
    }

    /// A definition written by hand: a gap between the axes and the cells, a column-major table, a strided one, and two
    /// elements over the same byte.
    #[test]
    fn the_hex_view_shades_a_layout_that_is_not_one_block() {
        let img = vec![0u8; 0x200];
        let table = |x: Data, y: Data, z: Data| {
            Kind::Table(Table {
                x: Axis::Stored(x),
                y: Axis::Stored(y),
                z,
            })
        };
        let el = |id: u32, kind: Kind| Element {
            id: Some(id),
            title: format!("e{id}"),
            description: String::new(),
            categories: Vec::new(),
            kind,
            rests_on: Vec::new(),
        };
        // element 0: axes at 0x10 (3 u8) and 0x13 (2 u8), a gap, then 2x3 u16 cells column-major at 0x40
        let mut z0 = data(0x40, 2, 3, 16, false);
        z0.column_major = true;
        // element 1: a strided u8 table: 2x2, a cell every 3 bytes, a row every 8, from 0x80
        let mut z1 = data(0x80, 2, 2, 8, false);
        z1.minor_stride_bits = 24;
        z1.major_stride_bits = 64;
        // element 2 lies over the last two cell bytes of element 0: the first element keeps them
        let z2 = data(0x4A, 1, 2, 8, false);
        let def = Definition {
            elements: vec![
                el(
                    1,
                    table(
                        data(0x10, 1, 3, 8, false),
                        data(0x13, 1, 2, 8, false),
                        z0.clone(),
                    ),
                ),
                el(
                    2,
                    table(
                        data(0x20, 1, 1, 8, false),
                        data(0x21, 1, 1, 8, false),
                        z1.clone(),
                    ),
                ),
                el(3, Kind::Constant(z2)),
            ],
            ..Definition::default()
        };
        let who = hex_bytes(&img, &img, Some(&def), 0, img.len());
        let owned = |i: usize| -> Vec<usize> {
            (0..img.len())
                .filter(|a| who[*a].owner == Some(i))
                .collect()
        };
        let mut first: Vec<usize> = vec![0x10, 0x11, 0x12, 0x13, 0x14];
        first.extend(0x40..0x4C);
        assert_eq!(owned(0), first);
        assert_eq!(owned(1), [0x20, 0x21, 0x80, 0x83, 0x88, 0x8B]);
        // the overlap goes to the first element only, and the third owns nothing
        assert!(owned(2).is_empty());
        assert_eq!(who[0x4B].owner, Some(0));
        // the gap, the bytes between strided cells and the byte after the block are nobody's
        for a in [0x15, 0x3F, 0x4C, 0x81, 0x82, 0x84, 0x89] {
            assert_eq!(who[a].owner, None, "byte 0x{a:X}");
        }
        // a window shows what the whole image does
        assert_eq!(def.owners(0x48..0x90), def.owners(0..0x200)[0x48..0x90]);
        // the bounds of an element cover its parts and not the bytes beyond
        assert_eq!(def.own_bounds(&def.elements[0]), Some(0x10..0x4C));
        // a block kept twice has its cells' bytes alone: the strided table has no such block, the column-major one does
        assert_eq!(def.packed_block(&z0), Some(0x40..0x4C));
        assert_eq!(def.packed_block(&z1), None);
    }

    #[test]
    fn filler_alone_proposes_next_to_nothing() {
        // 64 KiB of noise: a handful of chance candidates at most
        let found = find_maps(&filler(65536));
        assert!(found.len() <= 4, "{} candidates", found.len());
    }

    #[test]
    fn a_table_of_bytes_is_found() {
        let mut img = filler(1024);
        let x = [10u8, 20, 30, 40, 50];
        let y = [1u8, 2, 3, 4];
        img[0x100..0x105].copy_from_slice(&x);
        img[0x105..0x109].copy_from_slice(&y);
        for r in 0..4 {
            for c in 0..5 {
                img[0x109 + r * 5 + c] = 100 + (r * 7 + c * 5) as u8;
            }
        }
        let found = find_maps(&img);
        let c = found.iter().find(|c| c.data == 0x109).expect("listed");
        assert_eq!((c.rows, c.cols, c.bits), (4, 5, 8));
    }

    #[test]
    fn raw_numbers_show_in_decimal_and_hex() {
        let u = |bits| Cell {
            bits,
            signed: false,
            little_endian: false,
            float: false,
        };
        let sg = |bits| Cell {
            signed: true,
            ..u(bits)
        };
        assert_eq!(raw_text(255, &u(8)), "255 / 0xFF");
        assert_eq!(raw_text(10, &u(16)), "10 / 0x000A");
        // a signed cell: the signed number, and the bits the image holds
        assert_eq!(raw_text(0xFE, &sg(8)), "-2 / 0xFE");
        assert_eq!(raw_text(0xFFFE, &sg(16)), "-2 / 0xFFFE");
        assert_eq!(raw_text(0x7F, &sg(8)), "127 / 0x7F");
        assert_eq!(raw_text(0x8000_0000, &sg(32)), "-2147483648 / 0x80000000");
        // a float cell: its bits, never a number made of them
        let f = Cell {
            float: true,
            ..u(32)
        };
        assert_eq!(raw_text(1.0f32.to_bits() as u64, &f), "bits 0x3F800000");
        let img = [0xFEu8, 0x3F, 0x80, 0x00, 0x00];
        assert_eq!(
            raw_text(read(&img, 0, 8, false).unwrap(), &sg(8)),
            "-2 / 0xFE"
        );
        assert_eq!(
            raw_text(read(&img, 1, 32, false).unwrap(), &f),
            "bits 0x3F800000"
        );
    }

    #[test]
    fn a_ramp_image_costs_a_bounded_search() {
        // a 0x00..0xFF ramp over and over: a rising run at every offset
        let img: Vec<u8> = (0..(1usize << 20)).map(|i| i as u8).collect();
        let budget = 3_000_000;
        let h = Hunt::with_budget(budget);
        let _ = find_maps_with(&img, &h);
        let spent = h.work.load(Ordering::Relaxed);
        // a try that starts under the budget may end past it by its own cells (at most 4096)
        assert!(spent <= budget + 4096 * 4, "{spent} cell reads");
        assert!(h.truncated());
        assert_eq!(h.total.load(Ordering::Relaxed), 3 * img.len());
        // the proposal of two such images shares the bound
        let mut tuned = img.clone();
        tuned[1000] ^= 0xFF;
        let h = Hunt::with_budget(budget);
        let p = propose_with(&img, &tuned, 8, &h);
        assert!(h.work.load(Ordering::Relaxed) <= 2 * (budget + 4096 * 4));
        assert!(p.truncated);
    }

    #[test]
    fn a_cancelled_search_stops_at_once() {
        let img = filler(1 << 20);
        let h = Hunt::default();
        h.cancel();
        let _ = find_maps_with(&img, &h);
        assert!(h.truncated());
        assert!(h.done.load(Ordering::Relaxed) <= 4096);
    }

    #[test]
    fn a_noise_diff_lists_a_bounded_number_of_runs() {
        let a = vec![0u8; 100_000];
        // every other byte differs: 50,000 runs apart (gap 0)
        let b: Vec<u8> = (0..a.len()).map(|i| (i % 2) as u8).collect();
        let p = propose(&a, &b, 0);
        assert_eq!(p.runs.len(), MAX_RUNS);
        assert!(p.truncated);
    }

    #[test]
    fn copies_of_a_nearly_matching_block_are_cheap_and_bounded() {
        // zeros with a different last byte: nothing matches the block, and no offset is compared in full
        let mut img = vec![0u8; 1 << 20];
        let n = img.len();
        img[n / 2] = 7;
        assert!(copies(&img, 0..n / 4).len() <= MAX_COPIES);
        assert!(copies(&img, n / 4..n / 2 + 1).is_empty());
    }

    #[test]
    fn a_strided_table_has_no_packed_block() {
        let mut d = data(0x100, 3, 4, 16, false);
        let def = Definition::default();
        assert_eq!(def.packed_block(&d), Some(0x100..0x118));
        d.column_major = true;
        assert_eq!(def.packed_block(&d), Some(0x100..0x118));
        // a cell in every other 16 bits: the span holds bytes that are not cells
        d.minor_stride_bits = 32;
        assert_eq!(def.packed_block(&d), None);
    }
}
