//! Looking into an image that has no definition (ICA-149): searching it for numbers, finding copies of a block, and
//! proposing where maps might be (a rising run of breakpoints followed by a smooth block of cells), and what a tune
//! changed. A data search, not disassembly. Nothing here changes an image; a proposal becomes a definition only when
//! it is saved as an XDF (`to_definition`, then `xdf::save`), which is a new file for TunerPro to open.

use crate::def::{Axis, Data, Definition, Element, Kind, Table};
use crate::expr::Expr;
use crate::rom::Cell;
use std::ops::Range;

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

/// The offsets where the run of `s.values` is in `img` (any offset, so a table not on a cell boundary is found too).
pub fn find(img: &[u8], s: &Search) -> Vec<usize> {
    let n = s.bits as usize / 8;
    if s.values.is_empty() || n == 0 || img.len() < n * s.values.len() {
        return Vec::new();
    }
    let mask = if s.bits >= 64 {
        u64::MAX
    } else {
        (1u64 << s.bits) - 1
    };
    let want: Vec<u64> = s.values.iter().map(|v| (*v as u64) & mask).collect();
    (0..=img.len() - n * want.len())
        .filter(|&at| {
            want.iter().enumerate().all(|(i, w)| {
                read(img, at + i * n, s.bits, s.le)
                    .is_some_and(|got| got.abs_diff(*w) <= s.tolerance)
            })
        })
        .collect()
}

/// The other offsets where the bytes of `block` (an offset range of `img`) are found again, for blocks mirrored in an image
/// (a table kept twice). At most `MAX_COPIES`; a block under 4 bytes has none reported.
pub fn copies(img: &[u8], block: Range<usize>) -> Vec<usize> {
    let Some(b) = img.get(block.clone()).filter(|b| b.len() >= 4) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for at in 0..=img.len() - b.len() {
        if at != block.start && &img[at..at + b.len()] == b {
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

/// How rough a block of `rows` x `cols` cells is: the mean difference between neighbors over the range (None: flat, or
/// beyond the image).
fn roughness(img: &[u8], at: usize, rows: usize, cols: usize, bits: u8, le: bool) -> Option<f64> {
    let w = bits as usize / 8;
    let mut z = Vec::with_capacity(rows * cols);
    for i in 0..rows * cols {
        z.push(read(img, at + i * w, bits, le)? as f64);
    }
    let (lo, hi) = z
        .iter()
        .fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
    if hi <= lo {
        return None;
    }
    let mut steps = Vec::new();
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
    (biggest <= 10.0 * median.max(1.0)).then(|| mean / (hi - lo))
}

/// Places in `img` that look like maps and curves: strictly rising breakpoints (8 or 16 bit, either byte order) with
/// the cells of the same width right after (the columns' breakpoints, then the rows', then rows x columns cells; or one
/// axis and a curve's cells), the cells smooth (neighbors near each other). Candidates that overlap are reduced to the
/// largest. A guess to be looked at, never an edit: it is a definition only once saved as one.
pub fn find_maps(img: &[u8]) -> Vec<Candidate> {
    let mut found: Vec<(Candidate, f64)> = Vec::new();
    for (bits, le) in [(8u8, false), (16, false), (16, true)] {
        let w = bits as usize / 8;
        for s in 0..img.len() {
            // every offset is tried as a start: a byte before a table may happen to be smaller than its first
            // breakpoint and so run on into it
            let la = run_len(img, s, bits, le);
            if la < MIN_AXIS {
                continue;
            }
            let mut best: Option<(Candidate, f64)> = None;
            let mut consider = |c: Candidate| {
                let Some(r) =
                    roughness(img, c.data, c.rows, c.cols, bits, le).filter(|r| *r <= SMOOTH)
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
                    consider(Candidate {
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
                    });
                }
            }
            // a curve: one axis, its cells
            if (6..=MAX_AXIS).contains(&la) {
                consider(Candidate {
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
                });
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

/// What a stock and a tuned image differ by: the candidate maps (of either image) a change falls in, and the changed
/// runs in no candidate (each merged with changes under `gap` bytes away).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Proposal {
    pub maps: Vec<Candidate>,
    pub runs: Vec<Range<usize>>,
}

pub fn propose(stock: &[u8], tuned: &[u8], gap: usize) -> Proposal {
    let changes = crate::rom::diff(stock, tuned);
    let n = stock.len().min(tuned.len());
    let mut maps: Vec<Candidate> = Vec::new();
    for img in [stock, tuned] {
        for c in find_maps(&img[..n]) {
            let s = c.span();
            if changes.iter().any(|r| overlap(r, &s))
                && !maps.iter().any(|k| overlap(&s, &k.span()))
            {
                maps.push(c);
            }
        }
    }
    maps.sort_by_key(|c| c.span().start);
    let mut runs: Vec<Range<usize>> = Vec::new();
    for r in changes {
        if r.start >= n || maps.iter().any(|c| overlap(&r, &c.span())) {
            continue;
        }
        let r = r.start..r.end.min(n);
        match runs.last_mut() {
            Some(l) if r.start <= l.end + gap => l.end = l.end.max(r.end),
            _ => runs.push(r),
        }
    }
    Proposal { maps, runs }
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

    /// For each byte of `range`, the first element whose own numbers take it.
    pub fn owners(&self, range: Range<usize>) -> Vec<Option<usize>> {
        let mut v = vec![None; range.len()];
        for (i, e) in self.elements.iter().enumerate() {
            for r in self.own_bytes(e) {
                for at in r.start.max(range.start)..r.end.min(range.end) {
                    v[at - range.start].get_or_insert(i);
                }
            }
        }
        v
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

/// A stored number as the Maps page shows it in Raw: decimal and hex.
pub fn raw_text(raw: f64, bits: u8) -> String {
    let n = raw as i64;
    let digits = (bits as usize / 4).max(2);
    if n < 0 {
        format!("{n} / -0x{:0digits$X}", -(n as i128))
    } else {
        format!("{n} / 0x{n:0digits$X}")
    }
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
            find(&img, &s(8, false, &[0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC])),
            [0x100, 0x400]
        );
        assert_eq!(
            find(&img, &s(16, false, &[0x1234, 0x5678, 0x9ABC])),
            [0x100, 0x400]
        );
        // little-endian reads 0x3412 0x7856: not there in the order asked
        assert!(find(&img, &s(16, true, &[0x1234, 0x5678, 0x9ABC])).is_empty());
        assert_eq!(
            find(&img, &s(16, true, &[0x3412, 0x7856, 0xBC9A])),
            [0x100, 0x400]
        );
        // a tolerance finds the neighbors' numbers too
        let near = Search {
            tolerance: 2,
            ..s(16, false, &[0x1235, 0x5677, 0x9ABD])
        };
        assert_eq!(find(&img, &near), [0x100, 0x400]);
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
        let (img, _) = image_with_three();
        let maps = find_maps(&img);
        assert!(maps.len() >= 3);
        let def = to_definition("Candidates", &maps, img.len());
        let dir = crate::TestDir::new("hunt");
        let out = dir.join("c.xdf");
        crate::xdf::save(&def, &[], &out, false).unwrap();
        let back = crate::def::load(&out).unwrap();
        assert_eq!(back.definition.elements, def.elements);
        assert_eq!(back.definition.image_size, def.image_size);
        // the reloaded tables read the planted numbers
        let rom = Rom::new(img);
        let Kind::Table(t) = &back.definition.elements[0].kind else {
            panic!()
        };
        let v = back.definition.table(&rom, t).unwrap();
        assert_eq!(v.z.len(), maps[0].rows);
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
        assert_eq!(raw_text(255.0, 8), "255 / 0xFF");
        assert_eq!(raw_text(10.0, 16), "10 / 0x000A");
        assert_eq!(raw_text(-2.0, 8), "-2 / -0x02");
    }
}
