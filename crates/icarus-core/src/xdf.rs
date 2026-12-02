//! TunerPro definition files (`.xdf`, XML): the most common free format for factory ECU maps. Written from the format as it
//! appears in definition files, not from any program's source.
//!
//! What was checked against a real definition (a Siemens MS43 XDF, 2026-11-07): the header (`BASEOFFSET`, `DEFAULTS`, `REGION`,
//! categories, where `CATEGORYMEM category="N"` names the category with index N-1), `EMBEDDEDDATA` with `mmedtypeflags` 0x01
//! (signed) and 0x02 (least significant byte first), row and column counts (rows are the y axis), axes linked to another
//! element (`embedinfo type="3" linkobjid=...`) and `MATH equation="..."` in X. Read as believed but not yet seen in a real
//! file: 0x04 (column-major), 0x10000 (floating point), stored axis breakpoints, `LABEL` axes, strides and `XDFFLAG` masks.
//!
//! A formula can use other values besides X, each declared as a `VAR` of the `MATH`: `type="link" linkid="0x..."` is
//! another element's value in real units (the element with that `uniqueid`, a single value), `type="address"` the raw
//! number at `address` (`sizeinbits`, `flags` as in `EMBEDDEDDATA`). They are worked out first, in the order they use each
//! other; formulas that use each other in a loop, or a link to an element that is missing or not a single value, leave
//! the element out with the reason.
//!
//! `write` (ICA-148) writes a definition back as this format, refusing by name whatever it cannot hold, an element
//! resting on a check that is open included (TunerPro would let it be edited); `save` writes it to a file whole or not
//! at all, never over a file it was read from. `parse` still reads the `icarus_unchecked` children the first writer
//! wrote, so such an element keeps its gate in Icarus.
//!
//! Every number is read as written or refused (ICA-148's review): a fraction where a whole number belongs, a number
//! past what its place holds, a word, or a stride backward leaves that element out with the reason (the header's
//! numbers, the whole file); before, they were cut or dropped. A table whose count is past any image is left out too
//! (`Definition::oversized`).

pub use crate::def::Parsed;
use crate::def::{
    Axis, Data, DefError, Definition, Element, Flag, Kind, Source, Table, Unchecked, Var,
};
use crate::expr::Expr;
use crate::rom::Cell;
use roxmltree::{Document, Node};
use std::collections::HashMap;

pub const FLAG_SIGNED: u32 = 0x01;
pub const FLAG_LSB_FIRST: u32 = 0x02;
pub const FLAG_COLUMN_MAJOR: u32 = 0x04;
pub const FLAG_FLOAT: u32 = 0x10000;

#[derive(Clone, Copy)]
struct Defaults {
    bits: u8,
    signed: bool,
    lsb_first: bool,
    float: bool,
}

/// How deep the elements of a definition's XML may nest (an XDF needs 4, a ROM definition 3).
pub const MAX_DEPTH: usize = 64;

/// A definition's XML read, its nesting bounded (`MAX_DEPTH`). roxmltree itself refuses a DTD and so entities that grow.
pub(crate) fn read_xml(text: &str) -> Result<Document<'_>, DefError> {
    let doc = Document::parse(text.trim_start_matches('\u{feff}'))
        .map_err(|e| DefError::Bad(format!("not readable XML: {e}")))?;
    // each node's depth from its parent's, in one pass (the nodes come parent first)
    let mut depth = vec![0usize; doc.descendants().count()];
    for n in doc.descendants() {
        let d = n.parent().map_or(0, |p| depth[p.id().get_usize()] + 1);
        if d > MAX_DEPTH {
            return Err(DefError::Bad(format!(
                "its XML is nested more than {MAX_DEPTH} deep, deeper than any definition"
            )));
        }
        depth[n.id().get_usize()] = d;
    }
    Ok(doc)
}

pub fn parse(text: &str) -> Result<Parsed, DefError> {
    let doc = read_xml(text)?;
    let root = doc.root_element();
    if root.tag_name().name() != "XDFFORMAT" {
        return Err(DefError::Bad(format!(
            "not a TunerPro definition (the root is <{}>, not <XDFFORMAT>)",
            root.tag_name().name()
        )));
    }
    let mut def = Definition::default();
    let mut categories: HashMap<u32, String> = HashMap::new();
    let mut defaults = Defaults {
        bits: 8,
        signed: false,
        lsb_first: false,
        float: false,
    };
    // the header's numbers are the whole file's: one that does not read refuses the file
    if let Some(h) = child(root, "XDFHEADER") {
        def.title = text_of(h, "deftitle");
        def.description = text_of(h, "description");
        if let Some(b) = child(h, "BASEOFFSET") {
            def.base_offset = int::<u64>(b, "offset")?.unwrap_or(0);
            def.base_subtract = int::<i64>(b, "subtract")?.unwrap_or(0) != 0;
        }
        if let Some(d) = child(h, "DEFAULTS") {
            defaults = Defaults {
                bits: int::<u8>(d, "datasizeinbits")?.unwrap_or(8),
                signed: int::<i64>(d, "signed")?.unwrap_or(0) != 0,
                lsb_first: int::<i64>(d, "lsbfirst")?.unwrap_or(0) != 0,
                float: int::<i64>(d, "float")?.unwrap_or(0) != 0,
            };
        }
        if let Some(r) = child(h, "REGION") {
            def.image_size = int::<usize>(r, "size")?;
        }
        for c in h.children().filter(|n| n.has_tag_name("CATEGORY")) {
            if let (Some(i), Some(name)) = (int::<u32>(c, "index")?, c.attribute("name")) {
                categories.insert(i, name.to_string());
            }
        }
    }
    let mut skipped = Vec::new();
    for n in root.children().filter(|n| n.is_element()) {
        let kind = match n.tag_name().name() {
            "XDFTABLE" => table(n, defaults),
            "XDFCONSTANT" => embedded(n, defaults, 1, 1).map(Kind::Constant),
            "XDFFLAG" => flag(n, defaults),
            _ => continue,
        };
        let title = text_of(n, "title");
        let element = (|| -> Result<Element, DefError> {
            let mut cats = Vec::new();
            for c in n.children().filter(|c| c.has_tag_name("CATEGORYMEM")) {
                if let Some(k) = int::<u32>(c, "category")? {
                    if let Some(name) = categories.get(&k.wrapping_sub(1)) {
                        cats.push(name.clone());
                    }
                }
            }
            Ok(Element {
                id: int::<u32>(n, "uniqueid")?,
                title: title.clone(),
                description: text_of(n, "description"),
                categories: cats,
                kind: kind?,
                rests_on: rests_on(n)?,
            })
        })();
        match element {
            Ok(e) => def.elements.push(e),
            Err(e) => skipped.push(format!("{}: {e}", shown_title(title))),
        }
    }
    // formulas that use other elements: each one must lead to single values, never round in a loop (leaving one out can
    // leave another without its value, so until none is left)
    loop {
        let problems = def.formula_problems();
        if problems.is_empty() {
            break;
        }
        let mut out: Vec<String> = problems
            .iter()
            .rev()
            .map(|(i, why)| format!("{}: {why}", shown_title(def.elements.remove(*i).title)))
            .collect();
        out.reverse();
        skipped.extend(out);
    }
    skipped.extend(def.drop_oversized());
    Ok(Parsed {
        definition: def,
        skipped,
    })
}

/// What an element Icarus wrote rests on that has not been checked (`UNCHECKED` children; ICA-148's first writer wrote
/// them): it is still not edited while they are open. A name this Icarus does not know leaves the element out: it rests
/// on something that cannot be weighed.
fn rests_on(n: Node) -> Result<Vec<Unchecked>, DefError> {
    n.children()
        .filter(|c| c.has_tag_name(UNCHECKED))
        .map(|c| {
            let name = c.attribute("reading").unwrap_or("").trim();
            Unchecked::from_name(name).ok_or_else(|| {
                DefError::Bad(format!(
                    "it rests on a reading this Icarus does not know (\"{name}\"), so it may be shown wrong"
                ))
            })
        })
        .collect()
}

fn shown_title(title: String) -> String {
    if title.is_empty() {
        "(untitled)".to_string()
    } else {
        title
    }
}

fn child<'a, 'i>(n: Node<'a, 'i>, tag: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| c.has_tag_name(tag))
}

fn text_of(n: Node, tag: &str) -> String {
    child(n, tag)
        .and_then(|c| c.text())
        .unwrap_or("")
        .trim()
        .to_string()
}

/// A whole number as definition files write it: "0x5B5C", "23" or "12.000000". A fraction, a word, or a number past
/// what 64 bits hold is an error naming `what`, never a number guessed from it (ICA-148's review: "12.5" had been read
/// as 12, a size of 272 bits as 16).
fn whole(s: &str, what: &str) -> Result<i64, DefError> {
    let t = s.trim();
    let v = if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        u64::from_str_radix(h, 16)
            .ok()
            .and_then(|v| i64::try_from(v).ok())
    } else if let Ok(v) = t.parse::<i64>() {
        Some(v)
    } else {
        t.parse::<f64>()
            .ok()
            .filter(|f| f.fract() == 0.0 && f.abs() <= EXACT as f64)
            .map(|f| f as i64)
    };
    v.ok_or_else(|| {
        DefError::Bad(format!(
            "{what} is \"{t}\", not a whole number Icarus reads"
        ))
    })
}

/// `v` as the type a place holds, or an error naming the place.
fn fit<T: TryFrom<i64>>(v: i64, what: &str) -> Result<T, DefError> {
    T::try_from(v).map_err(|_| DefError::Bad(format!("{what} is {v}, past what it can be")))
}

/// Attribute `a` of `n` as a whole number of type `T` (None when it is not there).
fn int<T: TryFrom<i64>>(n: Node, a: &str) -> Result<Option<T>, DefError> {
    let Some(s) = n.attribute(a) else {
        return Ok(None);
    };
    let what = format!("{a} of <{}>", n.tag_name().name());
    fit(whole(s, &what)?, &what).map(Some)
}

/// The text of child `tag` of `n` as a whole number of type `T` (None when there is none or it is empty).
fn int_text<T: TryFrom<i64>>(n: Node, tag: &str) -> Result<Option<T>, DefError> {
    let s = text_of(n, tag);
    if s.is_empty() {
        return Ok(None);
    }
    let what = format!("<{tag}>");
    fit(whole(&s, &what)?, &what).map(Some)
}

/// The text of child `tag` of `n` as a number (None when there is none or it is empty); a word, or a number that is not
/// finite, is an error.
fn real_text(n: Node, tag: &str) -> Result<Option<f64>, DefError> {
    let s = text_of(n, tag);
    if s.is_empty() {
        return Ok(None);
    }
    let v = if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u64::from_str_radix(h, 16).ok().map(|v| v as f64)
    } else {
        s.parse::<f64>().ok()
    };
    v.filter(|v| v.is_finite())
        .map(Some)
        .ok_or_else(|| DefError::Bad(format!("<{tag}> is \"{s}\", not a number Icarus reads")))
}

/// A cell's flags (`mmedtypeflags`, a `VAR`'s `flags`) over the header's defaults.
fn cell_of(bits: Option<u8>, flags: Option<u32>, d: Defaults) -> Result<Cell, DefError> {
    let cell = Cell {
        bits: bits.unwrap_or(d.bits),
        signed: flags.map_or(d.signed, |f| f & FLAG_SIGNED != 0),
        little_endian: flags.map_or(d.lsb_first, |f| f & FLAG_LSB_FIRST != 0),
        float: flags.map_or(d.float, |f| f & FLAG_FLOAT != 0),
    };
    cell.check()?;
    Ok(cell)
}

/// A node's formula and its variables besides X (see the top of this file).
fn math(n: Node, d: Defaults) -> Result<(Expr, Vec<Var>), DefError> {
    let Some(m) = child(n, "MATH") else {
        return Ok((Expr::identity(), vec![]));
    };
    let mut vars = Vec::new();
    for v in m.children().filter(|c| c.has_tag_name("VAR")) {
        let id = v.attribute("id").unwrap_or("").trim();
        if id.eq_ignore_ascii_case("X") {
            continue;
        }
        if id.is_empty() {
            return Err(DefError::Bad("a formula variable has no name".into()));
        }
        let kind = v
            .attribute("type")
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let source = match kind.as_str() {
            "link" => Source::Element(int::<u32>(v, "linkid")?.ok_or_else(|| {
                DefError::Bad(format!(
                    "formula variable {id} links to no element (no linkid)"
                ))
            })?),
            "address" => {
                let address = int::<u64>(v, "address")?.ok_or_else(|| {
                    DefError::Bad(format!("formula variable {id} has no address"))
                })?;
                let cell = cell_of(int::<u8>(v, "sizeinbits")?, int::<u32>(v, "flags")?, d)?;
                Source::Address { address, cell }
            }
            "" => {
                return Err(DefError::Bad(format!(
                    "formula variable {id} does not say where its value comes from (no type)"
                )))
            }
            other => {
                return Err(DefError::Bad(format!(
                    "formula variable {id} is of type \"{other}\", which Icarus does not read"
                )))
            }
        };
        vars.push(Var {
            name: id.to_string(),
            source,
        });
    }
    let names: Vec<&str> = vars.iter().map(|v| v.name.as_str()).collect();
    let expr = Expr::parse_with(m.attribute("equation").unwrap_or("X"), &names)?;
    Ok((expr, vars))
}

/// The numbers of an element or axis node: its EMBEDDEDDATA, MATH, units and limits.
fn embedded(
    n: Node,
    d: Defaults,
    rows_default: usize,
    cols_default: usize,
) -> Result<Data, DefError> {
    let e = child(n, "EMBEDDEDDATA").ok_or_else(|| DefError::Missing("no EMBEDDEDDATA".into()))?;
    let address =
        int::<u64>(e, "mmedaddress")?.ok_or_else(|| DefError::Missing("no address".into()))?;
    let flags = int::<u32>(e, "mmedtypeflags")?;
    let cell = cell_of(int::<u8>(e, "mmedelementsizebits")?, flags, d)?;
    // a count of 0 is a count not given; a negative one is an error
    let count = |a: &str, default: usize| -> Result<usize, DefError> {
        Ok(int::<usize>(e, a)?.filter(|v| *v > 0).unwrap_or(default))
    };
    // a stride backward is not read as packed: it is refused
    let stride = |a: &str| -> Result<i64, DefError> {
        match int::<i64>(e, a)? {
            Some(s) if s < 0 => Err(DefError::Bad(format!(
                "{a} is {s}: a stride backward, which Icarus does not read"
            ))),
            s => Ok(s.unwrap_or(0)),
        }
    };
    let (math, vars) = math(n, d)?;
    Ok(Data {
        address,
        cell,
        rows: count("mmedrowcount", rows_default)?,
        cols: count("mmedcolcount", cols_default)?,
        column_major: flags.is_some_and(|f| f & FLAG_COLUMN_MAJOR != 0),
        minor_stride_bits: stride("mmedminorstridebits")?,
        major_stride_bits: stride("mmedmajorstridebits")?,
        math,
        vars,
        units: text_of(n, "units"),
        decimals: real_text(n, "decimalpl")?.map_or(2, |v| v.clamp(0.0, 9.0) as u8),
        min: real_text(n, "min")?,
        max: real_text(n, "max")?,
    })
}

fn axis(n: Node, d: Defaults) -> Result<Axis, DefError> {
    let said = int_text::<usize>(n, "indexcount")?.filter(|c| *c > 0);
    let count = said.unwrap_or(1);
    if let Some(e) = child(n, "embedinfo") {
        if let Some(link) = int::<u32>(e, "linkobjid")? {
            let (math, vars) = math(n, d)?;
            return Ok(Axis::Link {
                id: link,
                math,
                vars,
                units: text_of(n, "units"),
            });
        }
    }
    if child(n, "EMBEDDEDDATA").is_some_and(|e| e.attribute("mmedaddress").is_some()) {
        let mut stored = embedded(n, d, 1, count)?;
        // an axis is one line of `indexcount` breakpoints, whether the file writes them as a row or as a column: read
        // as rows x columns, an axis written as N rows would take N x N numbers, the extra ones whatever bytes follow
        if said.is_some() {
            (stored.rows, stored.cols) = (1, count);
        }
        return Ok(Axis::Stored(stored));
    }
    let mut labels: Vec<(i64, String)> = Vec::new();
    for c in n.children().filter(|c| c.has_tag_name("LABEL")) {
        let index = int::<i64>(c, "index")?
            .ok_or_else(|| DefError::Bad("an axis LABEL has no index".into()))?;
        let value = c
            .attribute("value")
            .ok_or_else(|| DefError::Bad(format!("the axis LABEL {index} has no value")))?;
        labels.push((index, value.to_string()));
    }
    if !labels.is_empty() {
        labels.sort_by_key(|l| l.0);
        return Ok(Axis::Labels(labels.into_iter().map(|l| l.1).collect()));
    }
    Ok(Axis::Index(count))
}

fn table(n: Node, d: Defaults) -> Result<Kind, DefError> {
    let axis_node = |id: &str| {
        n.children()
            .find(|c| c.has_tag_name("XDFAXIS") && c.attribute("id") == Some(id))
    };
    let z = embedded(
        axis_node("z").ok_or_else(|| DefError::Missing("no z axis".into()))?,
        d,
        1,
        1,
    )?;
    let x = axis_node("x")
        .map(|a| axis(a, d))
        .transpose()?
        .unwrap_or(Axis::Index(z.cols));
    let y = axis_node("y")
        .map(|a| axis(a, d))
        .transpose()?
        .unwrap_or(Axis::Index(z.rows));
    Ok(Kind::Table(Table { x, y, z }))
}

fn flag(n: Node, d: Defaults) -> Result<Kind, DefError> {
    let data = embedded(n, d, 1, 1)?;
    let mask = int_text::<u64>(n, "mask")?.unwrap_or(1);
    if mask == 0 {
        return Err(DefError::Bad("flag mask is 0".into()));
    }
    Ok(Kind::Flag(Flag {
        address: data.address,
        cell: data.cell,
        mask,
    }))
}

// ---- writing (ICA-148)

/// The child ICA-148's first writer named each open check with (`<icarus_unchecked reading="ImageBase" />`). The reader
/// still reads it back (`rests_on`); the writer no longer writes it: an element resting on an open check is not written
/// at all, since TunerPro would let it be edited (ICA-148's review).
const UNCHECKED: &str = "icarus_unchecked";

/// The largest number an attribute is read back exactly (`whole` reads a decimal with a point through an f64).
const EXACT: u64 = 1 << 53;

/// A definition as a TunerPro XML definition (XDFFORMAT 1.70): the header (title, description, base offset, image size,
/// categories), constants, tables with their axes (positions, labels, stored breakpoints, links to another element),
/// switches, formulas with their variables, units, decimals and limits. Reading the text back (`parse`) gives the same
/// definition, except that an element with no id is given one not in use (TunerPro links elements by id) and a stored
/// axis written as a column is read as a row of the same breakpoints.
///
/// Whatever the file cannot hold is refused, never left out: the error names each element and why, so a definition is
/// written whole or not at all. That includes an element whose reading rests on a check that is open (`Unchecked`): in
/// Icarus it is shown but not edited, and nothing in an XDF would stop TunerPro editing it, so it is not written
/// (`leave_out` takes such elements out, for `def export --partial`). The text is ASCII (other characters as
/// character references), so its encoding is never in doubt.
pub fn write(def: &Definition) -> Result<String, DefError> {
    write_with_checks(def, crate::def::CHECKS_DONE)
}

/// The open checks `e` rests on (`done` taken as the checks done), each with its reason.
fn open_gates(e: &Element, done: &[&str]) -> Vec<Unchecked> {
    let mut v: Vec<Unchecked> = e
        .rests_on
        .iter()
        .copied()
        .filter(|u| !done.contains(&u.check()))
        .collect();
    v.dedup();
    v
}

/// Why `e` is not written while its checks are open.
fn gate_reason(gates: &[Unchecked]) -> String {
    let u = gates[0];
    format!(
        "it is not edited in Icarus while check {} is open ({}), and an XDF cannot stop TunerPro editing it",
        u.check(),
        u.reason()
    )
}

/// `write` with `done` as the checks done.
pub(crate) fn write_with_checks(def: &Definition, done: &[&str]) -> Result<String, DefError> {
    let mut problems: Vec<String> = Vec::new();
    if def.ends != crate::table::Ends::default() {
        problems.push(
            "the definition's lookups past a table's ends (not the default, holding the end value): an XDF has no \
             place for them"
                .into(),
        );
    }
    let mut w = Writer::default();
    w.line(0, "<!-- Written by Icarus -->");
    w.line(0, "<XDFFORMAT version=\"1.70\">");
    w.line(1, "<XDFHEADER>");
    w.line(2, "<flags>0x1</flags>");
    w.text_el(2, "deftitle", &def.title, "the title", &mut problems);
    w.text_el(
        2,
        "description",
        &def.description,
        "the description",
        &mut problems,
    );
    if def.base_offset > EXACT {
        problems.push(format!(
            "the base offset 0x{:X} is past what an XDF reads back exactly",
            def.base_offset
        ));
    }
    w.line(
        2,
        &format!(
            "<BASEOFFSET offset=\"0x{:X}\" subtract=\"{}\" />",
            def.base_offset,
            u8::from(def.base_subtract)
        ),
    );
    w.line(
        2,
        "<DEFAULTS datasizeinbits=\"8\" sigdigits=\"2\" outputtype=\"1\" signed=\"0\" lsbfirst=\"0\" float=\"0\" />",
    );
    if let Some(size) = def.image_size {
        w.line(
            2,
            &format!(
                "<REGION type=\"0xFFFFFFFF\" startaddress=\"0x0\" size=\"0x{size:X}\" name=\"Binary File\" />"
            ),
        );
    }
    // categories in the order elements first name them
    let mut cats: Vec<&str> = Vec::new();
    for c in def.elements.iter().flat_map(|e| &e.categories) {
        if !cats.contains(&c.as_str()) {
            cats.push(c);
        }
    }
    for (i, c) in cats.iter().enumerate() {
        match attr(c) {
            Ok(a) => w.line(2, &format!("<CATEGORY index=\"0x{i:X}\" name=\"{a}\" />")),
            Err(why) => problems.push(format!("the category \"{c}\": {why}")),
        }
    }
    w.line(1, "</XDFHEADER>");

    // ids: each element's own, and for one with none an id no element has (the one after the highest first)
    let mut used: std::collections::HashSet<u32> =
        def.elements.iter().filter_map(|e| e.id).collect();
    let mut next = used
        .iter()
        .max()
        .map_or(1, |m| m.checked_add(1).unwrap_or(1));
    for e in &def.elements {
        let name = if e.title.is_empty() {
            "(untitled)"
        } else {
            &e.title
        };
        let id = match e.id {
            Some(id) => id,
            None => match free_id(&used, next) {
                Some(id) => {
                    used.insert(id);
                    next = id.wrapping_add(1);
                    id
                }
                None => {
                    problems.push(format!("\"{name}\": no id is left to give it"));
                    continue;
                }
            },
        };
        let mut why = Vec::new();
        let gates = open_gates(e, done);
        if !gates.is_empty() {
            why.push(gate_reason(&gates));
        }
        let mut el = Writer::default();
        el.element(e, id, &cats, &mut why);
        if why.is_empty() {
            w.out.push_str(&el.out);
        } else {
            problems.push(format!("\"{name}\": {}", why.join("; ")));
        }
    }
    w.line(0, "</XDFFORMAT>");
    if !problems.is_empty() {
        return Err(DefError::Bad(format!(
            "not written: a TunerPro definition cannot hold {} of this definition, and nothing is left out: {}",
            if problems.len() == 1 {
                "one part".to_string()
            } else {
                format!("{} parts", problems.len())
            },
            problems.join(" | ")
        )));
    }
    Ok(w.out)
}

/// The first id from `from` on (going round past u32::MAX to 0) that is not in `used`; None when every id is.
fn free_id(used: &std::collections::HashSet<u32>, from: u32) -> Option<u32> {
    let mut id = from;
    // at most `used.len()` ids are taken, so one more try than that finds a free one if there is any
    for _ in 0..=used.len() {
        if !used.contains(&id) {
            return Some(id);
        }
        id = id.wrapping_add(1);
    }
    None
}

/// `def` without the elements `write` would refuse for resting on a check that is open, and without the elements that
/// then use one of them (a linked axis, a formula's linked value), for `icarus def export --partial`. Returns the rest
/// and a line for each element taken out ("title: why").
pub fn leave_out(def: &Definition) -> (Definition, Vec<String>) {
    leave_out_with_checks(def, crate::def::CHECKS_DONE)
}

pub(crate) fn leave_out_with_checks(def: &Definition, done: &[&str]) -> (Definition, Vec<String>) {
    let shown = |e: &Element| {
        if e.title.is_empty() {
            "(untitled)".to_string()
        } else {
            e.title.clone()
        }
    };
    let mut out = def.clone();
    let mut why = Vec::new();
    let mut gone: Vec<u32> = Vec::new();
    out.elements.retain(|e| {
        let gates = open_gates(e, done);
        if gates.is_empty() {
            return true;
        }
        why.push(format!("{}: {}", shown(e), gate_reason(&gates)));
        gone.extend(e.id);
        false
    });
    // what used an element taken out has lost its axis or a value of its formula: out too, until nothing more goes
    loop {
        let uses_gone = |e: &Element| -> Option<u32> {
            let mut ids: Vec<u32> = Vec::new();
            let vars: Vec<&Var> = match &e.kind {
                Kind::Constant(d) => d.vars.iter().collect(),
                Kind::Table(t) => {
                    let mut v: Vec<&Var> = t.z.vars.iter().collect();
                    for a in [&t.x, &t.y] {
                        match a {
                            Axis::Stored(d) => v.extend(&d.vars),
                            Axis::Link { id, vars, .. } => {
                                ids.push(*id);
                                v.extend(vars);
                            }
                            _ => {}
                        }
                    }
                    v
                }
                Kind::Flag(_) => vec![],
            };
            ids.extend(vars.iter().filter_map(|v| match v.source {
                Source::Element(id) => Some(id),
                Source::Address { .. } => None,
            }));
            ids.into_iter().find(|id| gone.contains(id))
        };
        let Some(i) = out.elements.iter().position(|e| uses_gone(e).is_some()) else {
            break;
        };
        let e = out.elements.remove(i);
        let used = uses_gone(&e).unwrap_or(0);
        let name = def
            .by_id(used)
            .map_or(format!("0x{used:X}"), |u| format!("\"{}\"", u.title));
        why.push(format!("{}: it uses {name}, which is left out", shown(&e)));
        gone.extend(e.id);
    }
    (out, why)
}

/// Writes `def` as an XDF to `out` (`write`), whole or not at all. Refused before any file is made: anything `write`
/// refuses; `out` the same file as one of `sources` (the definition read and every base it was built from: a fix is
/// saved as a new file, the ones it came from kept); `out` a symbolic link, or anything but a regular file; and `out`
/// already there unless `replace` (a replaced file keeps its permissions). A new file is never put over one that
/// appeared meanwhile: it is linked into place, which fails if the name is taken.
pub fn save(
    def: &Definition,
    sources: &[&std::path::Path],
    out: &std::path::Path,
    replace: bool,
) -> Result<(), String> {
    let shown = out.display();
    for s in sources {
        if same_file(s, out) {
            return Err(format!(
                "{shown} is {}: give the new XDF another name",
                if sources.first() == Some(s) {
                    "the definition being read".to_string()
                } else {
                    format!("a file the definition is built from ({})", s.display())
                }
            ));
        }
    }
    let there = match std::fs::symlink_metadata(out) {
        Ok(m) if m.file_type().is_symlink() => {
            return Err(format!(
                "{shown} is a symbolic link: give the new XDF's own path"
            ))
        }
        Ok(m) if !m.is_file() => return Err(format!("{shown} is there and is not a regular file")),
        Ok(m) => Some(m),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("{shown}: {e}")),
    };
    if there.is_some() && !replace {
        return Err(format!(
            "{shown} is already there: pass --force to replace it"
        ));
    }
    let text = write(def).map_err(|e| e.to_string())?;
    put(out, &text, there.map(|m| m.permissions())).map_err(|e| format!("{shown}: {e}"))
}

/// Writes `text` to `out` through a new file in the same folder, flushed with its folder. With `replace` (the
/// permissions of the file there) the new file takes them and is renamed over it; without, it is linked into place (the
/// link fails when the name is taken, so nothing that appeared meanwhile is replaced). The new file is taken away on any
/// error.
fn put(
    out: &std::path::Path,
    text: &str,
    replace: Option<std::fs::Permissions>,
) -> std::io::Result<()> {
    use std::io::Write;
    let name = out
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = out.with_file_name(format!(".{name}.new-{}", std::process::id()));
    let sync_folder = || match out.parent().map(|p| {
        std::fs::File::open(if p.as_os_str().is_empty() {
            std::path::Path::new(".")
        } else {
            p
        })
    }) {
        Some(Ok(d)) => d.sync_all(),
        _ => Ok(()),
    };
    let made = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp);
    let mut f = made?;
    let written = (|| {
        f.write_all(text.as_bytes())?;
        if let Some(p) = &replace {
            f.set_permissions(p.clone())?;
        }
        f.sync_all()?;
        sync_folder()?;
        match replace {
            Some(_) => std::fs::rename(&tmp, out),
            None => match std::fs::hard_link(&tmp, out) {
                Ok(()) => std::fs::remove_file(&tmp),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(e),
                // a filesystem without hard links: the name checked once more, then the rename
                Err(_) if std::fs::symlink_metadata(out).is_err() => std::fs::rename(&tmp, out),
                Err(e) => Err(e),
            },
        }
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    sync_folder()
}

/// Whether `a` and `b` name one file (the same path written two ways, or two links to one file).
fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
        _ => {
            // `b` not there yet: the same name in the same folder as `a`
            let dir = match b.parent() {
                Some(p) if !p.as_os_str().is_empty() => p,
                _ => std::path::Path::new("."),
            };
            match (std::fs::canonicalize(a), std::fs::canonicalize(dir)) {
                (Ok(a), Ok(dir)) => b.file_name().is_some_and(|n| dir.join(n) == a),
                _ => false,
            }
        }
    }
}

#[derive(Default)]
struct Writer {
    out: String,
}

/// `s` for an attribute's value: `&`, `<`, `>` and quotes escaped, line ends and tabs and every character past ASCII as
/// character references. A character XML cannot hold at all is refused.
fn attr(s: &str) -> Result<String, String> {
    escape(s, true)
}

fn escape(s: &str, in_attr: bool) -> Result<String, String> {
    let mut o = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' if in_attr => o.push_str("&quot;"),
            '\n' | '\t' if !in_attr => o.push(ch),
            '\u{20}'..='\u{7E}' => o.push(ch),
            '\t'
            | '\n'
            | '\r'
            | '\u{80}'..='\u{D7FF}'
            | '\u{E000}'..='\u{FFFD}'
            | '\u{10000}'..='\u{10FFFF}' => o.push_str(&format!("&#x{:X};", ch as u32)),
            c => {
                return Err(format!(
                    "it holds a character XML cannot (U+{:04X})",
                    c as u32
                ))
            }
        }
    }
    Ok(o)
}

impl Writer {
    fn line(&mut self, depth: usize, s: &str) {
        for _ in 0..depth {
            self.out.push_str("  ");
        }
        self.out.push_str(s);
        self.out.push('\n');
    }

    /// `<tag>text</tag>` (nothing for empty text). The reader trims text, so text with spaces at either end is refused.
    fn text_el(&mut self, depth: usize, tag: &str, s: &str, what: &str, why: &mut Vec<String>) {
        if s.is_empty() {
            return;
        }
        if s.trim() != s {
            why.push(format!(
                "{what} begins or ends with spaces, which an XDF does not keep"
            ));
            return;
        }
        match escape(s, false) {
            Ok(t) => self.line(depth, &format!("<{tag}>{t}</{tag}>")),
            Err(e) => why.push(format!("{what}: {e}")),
        }
    }

    fn element(&mut self, e: &Element, id: u32, cats: &[&str], why: &mut Vec<String>) {
        let tag = match &e.kind {
            Kind::Constant(_) => "XDFCONSTANT",
            Kind::Table(_) => "XDFTABLE",
            Kind::Flag(_) => "XDFFLAG",
        };
        self.line(1, &format!("<{tag} uniqueid=\"0x{id:X}\">"));
        self.text_el(2, "title", &e.title, "the title", why);
        self.text_el(2, "description", &e.description, "the description", why);
        for (i, c) in e.categories.iter().enumerate() {
            let k = cats.iter().position(|x| x == c).unwrap_or(0) + 1;
            self.line(
                2,
                &format!("<CATEGORYMEM index=\"{i}\" category=\"{k}\" />"),
            );
        }
        match &e.kind {
            Kind::Constant(d) => {
                if d.rows == 0 || d.cols == 0 {
                    why.push("it holds no values (0 rows or columns)".into());
                }
                self.data(2, d, "its value", why);
            }
            Kind::Flag(f) => {
                if f.mask > EXACT {
                    why.push(format!(
                        "its mask 0x{:X} is past what an XDF reads back exactly",
                        f.mask
                    ));
                }
                self.embedded(2, f.address, f.cell, false, 1, 1, 0, 0, "the switch", why);
                self.line(2, &format!("<mask>0x{:X}</mask>", f.mask));
            }
            Kind::Table(t) => {
                if t.z.rows == 0 || t.z.cols == 0 {
                    why.push("it holds no values (0 rows or columns)".into());
                }
                self.axis(&t.x, "x", t.z.cols, why);
                self.axis(&t.y, "y", t.z.rows, why);
                self.line(2, "<XDFAXIS id=\"z\">");
                self.data(3, &t.z, "its values", why);
                self.line(2, "</XDFAXIS>");
            }
        }
        self.line(1, &format!("</{tag}>"));
    }

    fn axis(&mut self, a: &Axis, id: &str, count: usize, why: &mut Vec<String>) {
        let name = if id == "x" { "column axis" } else { "row axis" };
        self.line(2, &format!("<XDFAXIS id=\"{id}\" uniqueid=\"0x0\">"));
        match a {
            Axis::Index(n) => {
                if *n == 0 {
                    why.push(format!("its {name} has no positions"));
                }
                self.line(3, &format!("<indexcount>{n}</indexcount>"));
            }
            Axis::Labels(l) => {
                if l.is_empty() {
                    why.push(format!("its {name} has no labels"));
                }
                self.line(3, &format!("<indexcount>{}</indexcount>", l.len()));
                for (i, v) in l.iter().enumerate() {
                    match attr(v) {
                        Ok(v) => self.line(3, &format!("<LABEL index=\"{i}\" value=\"{v}\" />")),
                        Err(e) => why.push(format!("a label of its {name}: {e}")),
                    }
                }
            }
            Axis::Stored(d) => {
                // one line of breakpoints, read back as a row (the reader takes `indexcount` of them)
                let line = if d.cols != 1 || d.rows < 2 {
                    std::borrow::Cow::Borrowed(d)
                } else {
                    // a column: the same cells as a row, each the column's step after the last
                    let probe = Definition::default();
                    match (probe.cell_offset(d, 0, 0), probe.cell_offset(d, 1, 0)) {
                        (Ok(a), Ok(b)) => {
                            let step = 8 * (b - a) as i64;
                            let size = 8 * d.cell.bytes() as i64;
                            std::borrow::Cow::Owned(Data {
                                rows: 1,
                                cols: d.rows,
                                column_major: false,
                                minor_stride_bits: if step == size { 0 } else { step },
                                major_stride_bits: 0,
                                ..d.clone()
                            })
                        }
                        (Err(e), _) | (_, Err(e)) => {
                            why.push(format!("its {name}: {e}"));
                            std::borrow::Cow::Borrowed(d)
                        }
                    }
                };
                if line.rows != 1 {
                    why.push(format!(
                        "its {name} is stored as a block of {} x {}, not one line of breakpoints",
                        d.rows, d.cols
                    ));
                }
                self.line(3, &format!("<indexcount>{}</indexcount>", line.cols));
                self.data(3, &line, &format!("its {name}"), why);
            }
            Axis::Link {
                id: to,
                math,
                vars,
                units,
            } => {
                self.line(3, &format!("<indexcount>{count}</indexcount>"));
                self.line(
                    3,
                    &format!("<embedinfo type=\"3\" linkobjid=\"0x{to:X}\" />"),
                );
                self.text_el(3, "units", units, &format!("the units of its {name}"), why);
                self.math(3, math, vars, &format!("its {name}"), why);
            }
        }
        self.line(2, "</XDFAXIS>");
    }

    #[allow(clippy::too_many_arguments)]
    fn embedded(
        &mut self,
        depth: usize,
        address: u64,
        cell: Cell,
        column_major: bool,
        rows: usize,
        cols: usize,
        minor: i64,
        major: i64,
        what: &str,
        why: &mut Vec<String>,
    ) {
        if address > EXACT {
            why.push(format!(
                "{what}'s address 0x{address:X} is past what an XDF reads back exactly"
            ));
        }
        if let Err(e) = cell.check() {
            why.push(format!("{what}: {e}"));
        }
        if minor < 0 || major < 0 {
            why.push(format!("{what} is laid out backward (a negative stride)"));
        }
        let mut flags = 0;
        for (on, f) in [
            (cell.signed, FLAG_SIGNED),
            (cell.little_endian, FLAG_LSB_FIRST),
            (column_major, FLAG_COLUMN_MAJOR),
            (cell.float, FLAG_FLOAT),
        ] {
            if on {
                flags |= f;
            }
        }
        let mut s = format!(
            "<EMBEDDEDDATA mmedtypeflags=\"0x{flags:02X}\" mmedaddress=\"0x{address:X}\" mmedelementsizebits=\"{}\" \
             mmedrowcount=\"{rows}\" mmedcolcount=\"{cols}\"",
            cell.bits
        );
        if minor != 0 {
            s.push_str(&format!(" mmedminorstridebits=\"{minor}\""));
        }
        if major != 0 {
            s.push_str(&format!(" mmedmajorstridebits=\"{major}\""));
        }
        s.push_str(" />");
        self.line(depth, &s);
    }

    fn data(&mut self, depth: usize, d: &Data, what: &str, why: &mut Vec<String>) {
        self.embedded(
            depth,
            d.address,
            d.cell,
            d.column_major,
            d.rows,
            d.cols,
            d.minor_stride_bits,
            d.major_stride_bits,
            what,
            why,
        );
        self.text_el(
            depth,
            "units",
            &d.units,
            &format!("the units of {what}"),
            why,
        );
        if d.decimals > 9 {
            why.push(format!(
                "{what} shows {} decimals; an XDF read by Icarus keeps at most 9",
                d.decimals
            ));
        }
        self.line(depth, &format!("<decimalpl>{}</decimalpl>", d.decimals));
        for (tag, v) in [("min", d.min), ("max", d.max)] {
            match v {
                Some(v) if v.is_finite() => self.line(depth, &format!("<{tag}>{v}</{tag}>")),
                Some(v) => why.push(format!(
                    "{what} has a limit of {v}, which an XDF cannot hold"
                )),
                None => {}
            }
        }
        self.math(depth, &d.math, &d.vars, what, why);
    }

    fn math(&mut self, depth: usize, math: &Expr, vars: &[Var], what: &str, why: &mut Vec<String>) {
        let eq = match math
            .to_text()
            .map_err(|e| e.to_string())
            .and_then(|t| attr(&t))
        {
            Ok(t) => t,
            Err(e) => {
                why.push(format!("the formula of {what}: {e}"));
                return;
            }
        };
        let mut s = format!("<MATH equation=\"{eq}\"><VAR id=\"X\" />");
        for v in vars {
            if v.name.is_empty()
                || v.name.eq_ignore_ascii_case("X")
                || !v.name.starts_with(|c: char| c.is_ascii_alphabetic())
                || !v
                    .name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                why.push(format!(
                    "the formula of {what} has a variable named \"{}\", which a formula cannot name",
                    v.name
                ));
                continue;
            }
            match &v.source {
                Source::Element(id) => s.push_str(&format!(
                    "<VAR id=\"{}\" type=\"link\" linkid=\"0x{id:X}\" />",
                    v.name
                )),
                Source::Address { address, cell } => {
                    if *address > EXACT {
                        why.push(format!(
                            "the formula of {what} reads address 0x{address:X}, past what an XDF reads back exactly"
                        ));
                    }
                    let mut flags = 0;
                    for (on, f) in [
                        (cell.signed, FLAG_SIGNED),
                        (cell.little_endian, FLAG_LSB_FIRST),
                        (cell.float, FLAG_FLOAT),
                    ] {
                        if on {
                            flags |= f;
                        }
                    }
                    s.push_str(&format!(
                        "<VAR id=\"{}\" type=\"address\" address=\"0x{address:X}\" sizeinbits=\"{}\" flags=\"0x{flags:X}\" />",
                        v.name, cell.bits
                    ));
                }
            }
        }
        s.push_str("</MATH>");
        self.line(depth, &s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rom::Rom;

    /// A small definition written for these tests in the layout real XDF files use.
    const SAMPLE: &str = r#"<!-- Written by hand for Icarus's tests -->
<XDFFORMAT version="1.70">
  <XDFHEADER>
    <flags>0x1</flags>
    <deftitle>Test ECU</deftitle>
    <description>Made up</description>
    <BASEOFFSET offset="0x100" subtract="0" />
    <DEFAULTS datasizeinbits="8" sigdigits="2" outputtype="1" signed="0" lsbfirst="0" float="0" />
    <REGION type="0xFFFFFFFF" startaddress="0x0" size="0x200" name="Binary File" />
    <CATEGORY index="0x0" name="Axis" />
    <CATEGORY index="0x1" name="Ignition" />
  </XDFHEADER>
  <XDFTABLE uniqueid="0x10" flags="0x30">
    <title>rpm breakpoints</title>
    <CATEGORYMEM index="0" category="1" />
    <XDFAXIS id="x" uniqueid="0x0"><indexcount>1</indexcount></XDFAXIS>
    <XDFAXIS id="y" uniqueid="0x0"><indexcount>3</indexcount></XDFAXIS>
    <XDFAXIS id="z">
      <EMBEDDEDDATA mmedtypeflags="0x02" mmedaddress="0x00" mmedelementsizebits="16" mmedrowcount="3" mmedcolcount="1" />
      <decimalpl>0</decimalpl>
      <MATH equation="X"><VAR id="X" /></MATH>
    </XDFAXIS>
  </XDFTABLE>
  <XDFTABLE uniqueid="0x20" flags="0x30">
    <title>Spark advance</title>
    <description>Base timing &#xB0;BTDC</description>
    <CATEGORYMEM index="0" category="2" />
    <XDFAXIS id="x" uniqueid="0x0">
      <indexcount>2</indexcount>
      <LABEL index="1" value="high load" />
      <LABEL index="0" value="low load" />
    </XDFAXIS>
    <XDFAXIS id="y" uniqueid="0x0">
      <indexcount>3</indexcount>
      <embedinfo type="3" linkobjid="0x10" />
      <MATH equation="X"><VAR id="X" /></MATH>
    </XDFAXIS>
    <XDFAXIS id="z">
      <EMBEDDEDDATA mmedtypeflags="0x01" mmedaddress="0x10" mmedelementsizebits="8" mmedrowcount="3" mmedcolcount="2" />
      <units>&#xB0;</units>
      <decimalpl>1</decimalpl>
      <min>-20</min>
      <max>50</max>
      <MATH equation="0.5*X"><VAR id="X" /></MATH>
    </XDFAXIS>
  </XDFTABLE>
  <XDFCONSTANT uniqueid="0x30">
    <title>Rev limit</title>
    <EMBEDDEDDATA mmedtypeflags="0x00" mmedaddress="0x20" mmedelementsizebits="16" />
    <units>rpm</units>
    <MATH equation="X*4"><VAR id="X" /></MATH>
  </XDFCONSTANT>
  <XDFFLAG uniqueid="0x40">
    <title>Fan switch</title>
    <EMBEDDEDDATA mmedaddress="0x22" mmedelementsizebits="8" />
    <mask>0x04</mask>
  </XDFFLAG>
  <XDFCONSTANT uniqueid="0x50">
    <title>Needs another value</title>
    <EMBEDDEDDATA mmedaddress="0x24" mmedelementsizebits="8" />
    <MATH equation="X*Y"><VAR id="X" /><VAR id="Y" /></MATH>
  </XDFCONSTANT>
</XDFFORMAT>"#;

    fn image() -> Rom {
        let mut img = vec![0u8; 0x200];
        // rpm breakpoints, LSB first: 800, 2400, 6000
        img[0x100..0x106].copy_from_slice(&[0x20, 0x03, 0x60, 0x09, 0x70, 0x17]);
        // spark, signed, 0.5 deg/bit: rows 800 / 2400 / 6000, cols low / high load
        img[0x110..0x116].copy_from_slice(&[20, 10, 50, 30, 60, 0xF0]);
        // rev limit 1750*4 = 7000, big-endian
        img[0x120..0x122].copy_from_slice(&1750u16.to_be_bytes());
        img[0x122] = 0b0000_0100;
        Rom::new(img)
    }

    #[test]
    fn reads_tables_constants_and_flags() {
        let p = parse(SAMPLE).unwrap();
        let def = &p.definition;
        assert_eq!(
            (def.title.as_str(), def.base_offset, def.image_size),
            ("Test ECU", 0x100, Some(0x200))
        );
        assert_eq!(def.elements.len(), 4);
        assert_eq!(p.skipped.len(), 1);
        assert!(
            p.skipped[0].starts_with("Needs another value: "),
            "{:?}",
            p.skipped
        );
        let rom = image();
        let spark = def.element("Spark advance").unwrap();
        assert_eq!(spark.categories, vec!["Ignition"]);
        assert_eq!(spark.description, "Base timing °BTDC");
        let Kind::Table(t) = &spark.kind else {
            panic!()
        };
        let v = def.table(&rom, t).unwrap();
        assert_eq!(v.x, vec!["low load", "high load"], "labels in index order");
        assert_eq!(v.y, vec!["800", "2400", "6000"]);
        assert_eq!(
            v.z,
            vec![vec![10.0, 5.0], vec![25.0, 15.0], vec![30.0, -8.0]]
        );
        let Kind::Constant(rev) = &def.element("Rev limit").unwrap().kind else {
            panic!()
        };
        assert_eq!(def.values(&rom, rev).unwrap(), vec![vec![7000.0]]);
        let Kind::Flag(f) = &def.element("Fan switch").unwrap().kind else {
            panic!()
        };
        assert!(def.flag(&rom, f).unwrap());
    }

    /// A stored axis is `indexcount` breakpoints, however the file writes its rows and columns (made up: a 2 x 3 map
    /// whose row axis is written as 2 rows and whose column axis is written as 3 columns, and the same map with the
    /// row axis as the image's last two bytes).
    #[test]
    fn a_stored_axis_is_as_many_breakpoints_as_it_says() {
        let def = |rows_at: u32| {
            format!(
                r#"<XDFFORMAT version="1.70">
  <XDFHEADER><DEFAULTS datasizeinbits="8" sigdigits="2" outputtype="1" signed="0" lsbfirst="0" float="0" /></XDFHEADER>
  <XDFTABLE uniqueid="0x1">
    <title>Map</title>
    <XDFAXIS id="x">
      <EMBEDDEDDATA mmedaddress="0x00" mmedelementsizebits="8" mmedcolcount="3" />
      <indexcount>3</indexcount>
      <decimalpl>0</decimalpl>
      <MATH equation="X"><VAR id="X" /></MATH>
    </XDFAXIS>
    <XDFAXIS id="y">
      <EMBEDDEDDATA mmedaddress="0x{rows_at:X}" mmedelementsizebits="8" mmedrowcount="2" />
      <indexcount>2</indexcount>
      <decimalpl>0</decimalpl>
      <MATH equation="X"><VAR id="X" /></MATH>
    </XDFAXIS>
    <XDFAXIS id="z">
      <EMBEDDEDDATA mmedaddress="0x08" mmedelementsizebits="8" mmedrowcount="2" mmedcolcount="3" />
      <decimalpl>0</decimalpl>
      <MATH equation="X"><VAR id="X" /></MATH>
    </XDFAXIS>
  </XDFTABLE>
</XDFFORMAT>"#
            )
        };
        let mut img = vec![0u8; 0x20];
        img[0x00..0x03].copy_from_slice(&[10, 20, 30]);
        img[0x04..0x08].copy_from_slice(&[40, 80, 7, 3]);
        img[0x08..0x0E].copy_from_slice(&[1, 2, 3, 4, 5, 6]);
        img[0x1E..0x20].copy_from_slice(&[50, 90]);
        let rom = Rom::new(img);
        for (rows_at, rows) in [(0x04, ["40", "80"]), (0x1E, ["50", "90"])] {
            let p = parse(&def(rows_at)).unwrap();
            let Kind::Table(t) = &p.definition.element("Map").unwrap().kind else {
                panic!()
            };
            let Axis::Stored(y) = &t.y else { panic!() };
            assert_eq!((y.rows, y.cols), (1, 2));
            let v = p.definition.table(&rom, t).unwrap();
            assert_eq!(v.x, ["10", "20", "30"]);
            assert_eq!(v.y, rows, "two breakpoints, not the bytes after them");
            assert_eq!(v.z, [[1.0, 2.0, 3.0], [4.0, 5.0, 6.0]]);
            let m = p.definition.map(&rom, t).unwrap();
            // halfway along the first two columns and halfway down the rows: (1.5 + 4.5) / 2
            let halfway = (m.y().values()[0] + m.y().values()[1]) / 2.0;
            assert_eq!(m.at(15.0, halfway, Default::default()), Some(3.0));
        }
    }

    #[test]
    fn an_edit_lands_in_the_right_byte() {
        let p = parse(SAMPLE).unwrap();
        let def = &p.definition;
        let mut rom = image();
        let Kind::Table(t) = &def.element("Spark").unwrap().kind else {
            panic!()
        };
        assert_eq!(def.set(&mut rom, &t.z, 2, 1, -6.0).unwrap(), -6.0);
        assert_eq!(rom.changes(), vec![0x115..0x116]);
        assert_eq!(rom.bytes()[0x115] as i8, -12);
        assert!(
            def.set(&mut rom, &t.z, 0, 0, 60.0).is_err(),
            "above the definition's max of 50"
        );
        let names: Vec<_> = def
            .covering(0x115..0x116)
            .iter()
            .map(|e| e.title.clone())
            .collect();
        assert_eq!(names, vec!["Spark advance"]);
    }

    /// Formulas that use other values, written for this test: a map that uses a value that uses another value, a raw
    /// number from an address, and the cases that cannot be worked out.
    const LINKED: &str = r#"<!-- Written by hand for Icarus's tests -->
<XDFFORMAT version="1.70">
  <XDFHEADER>
    <deftitle>Linked formulas</deftitle>
    <BASEOFFSET offset="0" subtract="0" />
    <DEFAULTS datasizeinbits="8" sigdigits="2" outputtype="1" signed="0" lsbfirst="0" float="0" />
    <REGION type="0xFFFFFFFF" startaddress="0x0" size="0x20" name="Binary File" />
  </XDFHEADER>
  <XDFCONSTANT uniqueid="0x100">
    <title>Injector size</title>
    <EMBEDDEDDATA mmedtypeflags="0x02" mmedaddress="0x00" mmedelementsizebits="16" />
    <units>cc/min</units>
    <decimalpl>0</decimalpl>
    <MATH equation="X/2"><VAR id="X" /></MATH>
  </XDFCONSTANT>
  <XDFTABLE uniqueid="0x102">
    <title>Fuel map</title>
    <XDFAXIS id="x" uniqueid="0x0"><indexcount>2</indexcount></XDFAXIS>
    <XDFAXIS id="y" uniqueid="0x0"><indexcount>2</indexcount></XDFAXIS>
    <XDFAXIS id="z">
      <EMBEDDEDDATA mmedaddress="0x10" mmedelementsizebits="8" mmedrowcount="2" mmedcolcount="2" />
      <units>mg</units>
      <decimalpl>1</decimalpl>
      <MATH equation="X*Y/Scale">
        <VAR id="X" />
        <VAR id="Y" type="link" linkid="0x101" />
        <VAR id="Scale" type="address" address="0x04" sizeinbits="8" flags="0x0" />
      </MATH>
    </XDFAXIS>
  </XDFTABLE>
  <XDFCONSTANT uniqueid="0x101">
    <title>Fuel per pulse</title>
    <EMBEDDEDDATA mmedaddress="0x02" mmedelementsizebits="8" />
    <decimalpl>1</decimalpl>
    <MATH equation="X*Y/100"><VAR id="X" /><VAR id="Y" type="link" linkid="0x100" /></MATH>
  </XDFCONSTANT>
  <XDFCONSTANT uniqueid="0x103">
    <title>Scaled by zero</title>
    <EMBEDDEDDATA mmedaddress="0x07" mmedelementsizebits="8" />
    <MATH equation="X*X*Y"><VAR id="X" /><VAR id="Y" type="address" address="0x06" sizeinbits="8" /></MATH>
  </XDFCONSTANT>
  <XDFCONSTANT uniqueid="0x200">
    <title>Loop A</title>
    <EMBEDDEDDATA mmedaddress="0x08" mmedelementsizebits="8" />
    <MATH equation="X+Y"><VAR id="X" /><VAR id="Y" type="link" linkid="0x201" /></MATH>
  </XDFCONSTANT>
  <XDFCONSTANT uniqueid="0x201">
    <title>Loop B</title>
    <EMBEDDEDDATA mmedaddress="0x09" mmedelementsizebits="8" />
    <MATH equation="X+Y"><VAR id="X" /><VAR id="Y" type="link" linkid="0x200" /></MATH>
  </XDFCONSTANT>
  <XDFCONSTANT uniqueid="0x202">
    <title>Missing link</title>
    <EMBEDDEDDATA mmedaddress="0x0A" mmedelementsizebits="8" />
    <MATH equation="X+Y"><VAR id="X" /><VAR id="Y" type="link" linkid="0x999" /></MATH>
  </XDFCONSTANT>
  <XDFCONSTANT uniqueid="0x203">
    <title>Uses a map</title>
    <EMBEDDEDDATA mmedaddress="0x0B" mmedelementsizebits="8" />
    <MATH equation="X+Y"><VAR id="X" /><VAR id="Y" type="link" linkid="0x102" /></MATH>
  </XDFCONSTANT>
  <XDFCONSTANT uniqueid="0x204">
    <title>Unknown variable kind</title>
    <EMBEDDEDDATA mmedaddress="0x0C" mmedelementsizebits="8" />
    <MATH equation="X+Y"><VAR id="X" /><VAR id="Y" type="inputvar" /></MATH>
  </XDFCONSTANT>
</XDFFORMAT>"#;

    #[test]
    fn formulas_that_use_other_values_load_in_real_units() {
        let p = parse(LINKED).unwrap();
        let def = &p.definition;
        let titles: Vec<&str> = def.elements.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(
            titles,
            vec![
                "Injector size",
                "Fuel map",
                "Fuel per pulse",
                "Scaled by zero"
            ]
        );
        let why = |t: &str| {
            p.skipped
                .iter()
                .find(|s| s.starts_with(&format!("{t}: ")))
                .cloned()
                .unwrap_or_else(|| panic!("{t} not left out: {:?}", p.skipped))
        };
        assert!(why("Loop A").contains("\"Loop A\" uses \"Loop B\" uses \"Loop A\""));
        assert!(why("Loop B").contains("loop"));
        assert!(why("Missing link").contains("0x999, which the definition lacks"));
        assert!(why("Uses a map").contains("not a single value"));
        assert!(why("Unknown variable kind").contains("\"inputvar\""));
        assert_eq!(p.skipped.len(), 5);

        let mut img = vec![0u8; 0x20];
        img[0..2].copy_from_slice(&880u16.to_le_bytes()); // 440 cc/min
        img[2] = 50; // 50 * 440 / 100 = 220
        img[4] = 100; // the map's divisor, raw
        img[7] = 5;
        img[0x10..0x14].copy_from_slice(&[10, 20, 30, 40]); // X * 220 / 100
        let mut rom = Rom::new(img);
        let Kind::Constant(fpp) = &def.element("Fuel per pulse").unwrap().kind else {
            panic!()
        };
        assert_eq!(def.values(&rom, fpp).unwrap(), vec![vec![220.0]]);
        let Kind::Table(map) = &def.element("Fuel map").unwrap().kind else {
            panic!()
        };
        assert_eq!(
            def.table(&rom, map).unwrap().z,
            vec![vec![22.0, 44.0], vec![66.0, 88.0]],
            "worked out after the values it uses, in their order"
        );

        // refused while ICA-54 is open (ICA-199); then, with that check taken as done, stored from a shown value with the
        // linked values as they are: 33 mg / 2.2 = 15
        let err = def
            .set(&mut rom, &map.z, 0, 0, 33.0)
            .unwrap_err()
            .to_string();
        assert!(err.contains("ICA-54"), "{err}");
        assert!(rom.changes().is_empty());
        let done = &["ICA-54"];
        assert_eq!(
            def.set_with_checks(&mut rom, &map.z, 0, 0, 33.0, done)
                .unwrap(),
            33.0
        );
        assert_eq!(rom.bytes()[0x10], 15);
        // a change to the value at the start of the chain changes what the others show, not what they store
        let Kind::Constant(inj) = &def.element("Injector size").unwrap().kind else {
            panic!()
        };
        assert_eq!(def.set(&mut rom, inj, 0, 0, 220.0).unwrap(), 220.0);
        assert_eq!(def.values(&rom, fpp).unwrap(), vec![vec![110.0]]);
        assert_eq!(def.table(&rom, map).unwrap().z[0][0], 16.5);
        assert_eq!(rom.bytes()[0x10], 15);
        let changed: Vec<&str> = def
            .covering(0..2)
            .iter()
            .map(|e| e.title.as_str())
            .collect();
        assert_eq!(
            changed,
            vec!["Injector size", "Fuel map", "Fuel per pulse"],
            "what uses the changed value shows as changed too"
        );
        // with the value it uses at 0, the formula gives 0 whatever is stored: refused, never a guess
        let Kind::Constant(zero) = &def.element("Scaled by zero").unwrap().kind else {
            panic!()
        };
        assert_eq!(def.values(&rom, zero).unwrap(), vec![vec![0.0]]);
        let err = def
            .set_with_checks(&mut rom, zero, 0, 0, 3.0, done)
            .unwrap_err()
            .to_string();
        assert!(err.contains("same value whatever is stored"), "{err}");
        assert_eq!(rom.bytes()[7], 5, "nothing stored");
    }

    /// ICA-199: formulas that use other values, written for this test: a map whose column axis's formula uses another
    /// element's value (a link-formula axis), a map whose axis is linked to an element with such a formula, and two
    /// elements with none.
    const LINK_AXIS: &str = r#"<!-- Written by hand for Icarus's tests -->
<XDFFORMAT version="1.70">
  <XDFHEADER>
    <DEFAULTS datasizeinbits="8" sigdigits="2" outputtype="1" signed="0" lsbfirst="0" float="0" />
  </XDFHEADER>
  <XDFCONSTANT uniqueid="0x300">
    <title>Load scale</title>
    <EMBEDDEDDATA mmedaddress="0x00" mmedelementsizebits="8" />
    <decimalpl>0</decimalpl>
  </XDFCONSTANT>
  <XDFTABLE uniqueid="0x301">
    <title>Boost target</title>
    <XDFAXIS id="x">
      <EMBEDDEDDATA mmedaddress="0x04" mmedelementsizebits="8" mmedcolcount="2" />
      <indexcount>2</indexcount>
      <decimalpl>0</decimalpl>
      <MATH equation="X*Y"><VAR id="X" /><VAR id="Y" type="link" linkid="0x300" /></MATH>
    </XDFAXIS>
    <XDFAXIS id="y"><indexcount>1</indexcount></XDFAXIS>
    <XDFAXIS id="z">
      <EMBEDDEDDATA mmedaddress="0x08" mmedelementsizebits="8" mmedrowcount="1" mmedcolcount="2" />
      <decimalpl>0</decimalpl>
    </XDFAXIS>
  </XDFTABLE>
  <XDFTABLE uniqueid="0x302">
    <title>Load breakpoints</title>
    <XDFAXIS id="x"><indexcount>2</indexcount></XDFAXIS>
    <XDFAXIS id="y"><indexcount>1</indexcount></XDFAXIS>
    <XDFAXIS id="z">
      <EMBEDDEDDATA mmedaddress="0x10" mmedelementsizebits="8" mmedrowcount="1" mmedcolcount="2" />
      <MATH equation="X+Y"><VAR id="X" /><VAR id="Y" type="address" address="0x01" sizeinbits="8" /></MATH>
    </XDFAXIS>
  </XDFTABLE>
  <XDFTABLE uniqueid="0x303">
    <title>Wastegate duty</title>
    <XDFAXIS id="x"><indexcount>2</indexcount><embedinfo type="3" linkobjid="0x302" /></XDFAXIS>
    <XDFAXIS id="y"><indexcount>1</indexcount></XDFAXIS>
    <XDFAXIS id="z">
      <EMBEDDEDDATA mmedaddress="0x14" mmedelementsizebits="8" mmedrowcount="1" mmedcolcount="2" />
    </XDFAXIS>
  </XDFTABLE>
  <XDFCONSTANT uniqueid="0x304">
    <title>Rev limit</title>
    <EMBEDDEDDATA mmedaddress="0x18" mmedelementsizebits="8" />
    <MATH equation="X*50"><VAR id="X" /></MATH>
  </XDFCONSTANT>
</XDFFORMAT>"#;

    /// ICA-199: while ICA-54 is open, an edit of an element whose values come from a formula that uses another value (its
    /// own, an axis's, or a linked axis's element's) is refused with the reason and the check named, and nothing is
    /// stored; an edit of an element with no such formula goes ahead; with ICA-54 taken as done, the same edit goes ahead.
    #[test]
    fn an_edit_resting_on_a_link_formula_is_refused_until_ica_54_is_done() {
        let p = parse(LINK_AXIS).unwrap();
        assert!(p.skipped.is_empty(), "{:?}", p.skipped);
        let def = &p.definition;
        let mut img = vec![0u8; 0x20];
        img[0x00] = 2; // the scale the boost axis uses
        img[0x04..0x06].copy_from_slice(&[10, 20]); // the boost axis: 20, 40
        img[0x08..0x0A].copy_from_slice(&[5, 6]);
        img[0x10..0x12].copy_from_slice(&[30, 60]);
        img[0x14..0x16].copy_from_slice(&[7, 8]);
        img[0x18] = 120; // 6000 rpm
        let mut rom = Rom::new(img);
        let table = |t: &str| match &def.element(t).unwrap().kind {
            Kind::Table(t) => t.clone(),
            _ => panic!("{t} is a table"),
        };
        let boost = table("Boost target");
        let Axis::Stored(axis) = &boost.x else {
            panic!("a stored axis")
        };
        assert_eq!(
            def.table(&rom, &boost).unwrap().x,
            ["20", "40"],
            "the axis is shown through its formula"
        );

        // the link-formula axis's breakpoints, the map on that axis, and a map on an axis linked to such an element
        let err = def.set(&mut rom, axis, 0, 0, 30.0).unwrap_err().to_string();
        assert!(
            err.contains("\"Boost target\" is not edited while check ICA-54 is open")
                && err.contains("VAR of type link or address"),
            "{err}"
        );
        assert!(def
            .set(&mut rom, &boost.z, 0, 1, 9.0)
            .unwrap_err()
            .to_string()
            .contains("ICA-54"));
        assert!(def
            .step(&mut rom, &boost.z, 0, 1, 1)
            .unwrap_err()
            .to_string()
            .contains("ICA-54"));
        let duty = table("Wastegate duty");
        let err = def
            .set(&mut rom, &duty.z, 0, 0, 9.0)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("\"Wastegate duty\"") && err.contains("ICA-54"),
            "{err}"
        );
        assert!(rom.changes().is_empty(), "nothing stored");

        // elsewhere: a value with no such formula, even one another formula uses
        let Kind::Constant(rev) = &def.element("Rev limit").unwrap().kind else {
            panic!()
        };
        assert_eq!(def.set(&mut rom, rev, 0, 0, 6500.0).unwrap(), 6500.0);
        assert_eq!(def.step(&mut rom, rev, 0, 0, 1).unwrap(), 6550.0);
        let Kind::Constant(scale) = &def.element("Load scale").unwrap().kind else {
            panic!()
        };
        assert_eq!(def.set(&mut rom, scale, 0, 0, 3.0).unwrap(), 3.0);
        assert_eq!(rom.changes(), vec![0x00..0x01, 0x18..0x19]);

        // bytes put back as a version kept them, not through an edit: each element an edit would be refused for is named
        let notes = def.unchecked_notes(&[0x08..0x09, 0x15..0x16, 0x18..0x19]);
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(
            notes[0].starts_with("\"Boost target\" is not edited while check ICA-54 is open")
                && notes[1].starts_with("\"Wastegate duty\"")
                && notes[1].contains("these bytes change it as they were kept"),
            "{notes:?}"
        );
        assert!(
            def.unchecked_notes(&rom.changes()).is_empty(),
            "the scale and the rev limit may be edited"
        );

        // with ICA-54 marked done, the same edit goes ahead: 30 at a scale of 3 is stored as 10
        assert_eq!(
            def.set_with_checks(&mut rom, axis, 0, 0, 30.0, &["ICA-54"])
                .unwrap(),
            30.0
        );
        assert_eq!(rom.bytes()[0x04], 10);
        // a check done that is not this element's lifts nothing
        assert!(def
            .set_with_checks(&mut rom, axis, 0, 0, 30.0, &["ICA-55"])
            .is_err());
    }

    #[test]
    fn other_files_are_refused_clearly() {
        assert!(parse("<html><body/></html>")
            .unwrap_err()
            .to_string()
            .contains("not a TunerPro definition"));
        assert!(parse("not xml at all").is_err());
    }

    /// ICA-148: a definition written for this test with what the writer must keep: a header with characters to escape,
    /// a stored axis with a stride, a stored axis written as a column, labels, a linked axis, formulas that use other
    /// values, a float, a signed little-endian value, a column-major map, a switch, the readings an element rests on,
    /// and an element named and filed as emissions equipment (ICA-135 classifies by those words, so they must survive).
    const ROUND: &str = r#"<!-- Written by hand for Icarus's tests -->
<XDFFORMAT version="1.70">
  <XDFHEADER>
    <deftitle>Round &amp; trip</deftitle>
    <description>Made up: 20 &#xB0;C &lt;cold&gt;
second line</description>
    <BASEOFFSET offset="0x10" subtract="0" />
    <DEFAULTS datasizeinbits="8" sigdigits="2" outputtype="1" signed="0" lsbfirst="0" float="0" />
    <REGION type="0xFFFFFFFF" startaddress="0x0" size="0x80" name="Binary File" />
    <CATEGORY index="0x0" name="Fuel &quot;base&quot;" />
    <CATEGORY index="0x1" name="EGR" />
    <CATEGORY index="0x2" name="Emissions" />
  </XDFHEADER>
  <XDFTABLE uniqueid="0x1">
    <title>Fuel map</title>
    <CATEGORYMEM index="0" category="1" />
    <XDFAXIS id="x">
      <EMBEDDEDDATA mmedtypeflags="0x02" mmedaddress="0x00" mmedelementsizebits="16" mmedcolcount="3" mmedminorstridebits="32" />
      <indexcount>3</indexcount>
      <units>rpm</units>
      <decimalpl>0</decimalpl>
      <MATH equation="X*4"><VAR id="X" /></MATH>
    </XDFAXIS>
    <XDFAXIS id="y">
      <EMBEDDEDDATA mmedaddress="0x0C" mmedelementsizebits="8" mmedrowcount="2" />
      <indexcount>2</indexcount>
      <decimalpl>0</decimalpl>
      <MATH equation="X"><VAR id="X" /></MATH>
    </XDFAXIS>
    <XDFAXIS id="z">
      <EMBEDDEDDATA mmedtypeflags="0x05" mmedaddress="0x10" mmedelementsizebits="8" mmedrowcount="2" mmedcolcount="3" />
      <units>mg</units>
      <decimalpl>1</decimalpl>
      <min>-50</min>
      <max>60.5</max>
      <MATH equation="(X-4)/2"><VAR id="X" /></MATH>
    </XDFAXIS>
  </XDFTABLE>
  <XDFTABLE uniqueid="0x2">
    <title>EGR duty</title>
    <description>exhaust gas recirculation duty by gear</description>
    <CATEGORYMEM index="0" category="2" />
    <CATEGORYMEM index="1" category="3" />
    <XDFAXIS id="x"><indexcount>2</indexcount><LABEL index="0" value="first &amp; second" /><LABEL index="1" value="third" /></XDFAXIS>
    <XDFAXIS id="y"><indexcount>2</indexcount><embedinfo type="3" linkobjid="0x1" /><units>rpm</units><MATH equation="X/2"><VAR id="X" /></MATH></XDFAXIS>
    <XDFAXIS id="z">
      <EMBEDDEDDATA mmedtypeflags="0x00" mmedaddress="0x20" mmedelementsizebits="8" mmedrowcount="2" mmedcolcount="2" mmedmajorstridebits="32" />
      <units>%</units>
      <decimalpl>0</decimalpl>
      <MATH equation="X*Y/Scale">
        <VAR id="X" />
        <VAR id="Y" type="link" linkid="0x3" />
        <VAR id="Scale" type="address" address="0x30" sizeinbits="16" flags="0x2" />
      </MATH>
    </XDFAXIS>
  </XDFTABLE>
  <XDFCONSTANT uniqueid="0x3">
    <title>Gain</title>
    <EMBEDDEDDATA mmedtypeflags="0x10000" mmedaddress="0x34" mmedelementsizebits="32" />
    <decimalpl>3</decimalpl>
    <MATH equation="-X^2+0.001"><VAR id="X" /></MATH>
  </XDFCONSTANT>
  <XDFCONSTANT uniqueid="0x4">
    <title>Trim</title>
    <EMBEDDEDDATA mmedtypeflags="0x03" mmedaddress="0x38" mmedelementsizebits="16" />
    <decimalpl>2</decimalpl>
    <MATH equation="X/(2*X+1)-(-3)"><VAR id="X" /></MATH>
  </XDFCONSTANT>
  <XDFFLAG uniqueid="0x5">
    <title>Fan switch</title>
    <EMBEDDEDDATA mmedaddress="0x3A" mmedelementsizebits="8" />
    <mask>0x80</mask>
  </XDFFLAG>
</XDFFORMAT>"#;

    /// ICA-148's done: reading a written XDF, writing it and reading it again gives an equal definition (and the same
    /// text), for each test definition in this file; a definition whose elements all have ids reads back equal to
    /// itself after one write.
    #[test]
    fn a_written_xdf_reads_back_equal() {
        for (name, text) in [
            ("SAMPLE", SAMPLE),
            ("LINKED", LINKED),
            ("LINK_AXIS", LINK_AXIS),
            ("ROUND", ROUND),
        ] {
            let d0 = parse(text).unwrap().definition;
            let x1 = write(&d0).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(x1.is_ascii(), "{name}");
            let p1 = parse(&x1).unwrap();
            assert!(p1.skipped.is_empty(), "{name}: {:?}", p1.skipped);
            assert_eq!(p1.definition, d0, "{name}: read back as it was");
            let x2 = write(&p1.definition).unwrap();
            assert_eq!(x1, x2, "{name}");
            assert_eq!(parse(&x2).unwrap().definition, p1.definition, "{name}");
        }

        let def = parse(ROUND).unwrap().definition;
        assert_eq!(def.description, "Made up: 20 °C <cold>\nsecond line");
        let back = parse(&write(&def).unwrap()).unwrap().definition;
        // what ICA-135 classifies by (the title, the description, the categories) is kept
        let egr = back.element("EGR duty").unwrap();
        assert_eq!(egr.categories, ["EGR", "Emissions"]);
        assert_eq!(egr.description, "exhaust gas recirculation duty by gear");
        assert_eq!(
            back.element("Fuel map").unwrap().categories,
            ["Fuel \"base\""]
        );
        // the same values from the same image
        let mut img = vec![0u8; 0x80];
        for (i, b) in (0..0x60u8).enumerate() {
            img[0x10 + i] = b.wrapping_mul(7);
        }
        img[0x40..0x42].copy_from_slice(&3u16.to_le_bytes());
        img[0x44..0x48].copy_from_slice(&1.5f32.to_be_bytes());
        let rom = Rom::new(img);
        for e in &def.elements {
            let b = back.element(&e.title).unwrap();
            match (&e.kind, &b.kind) {
                (Kind::Table(t), Kind::Table(u)) => {
                    assert_eq!(def.table(&rom, t).unwrap(), back.table(&rom, u).unwrap())
                }
                (Kind::Constant(d), Kind::Constant(c)) => {
                    assert_eq!(def.values(&rom, d).unwrap(), back.values(&rom, c).unwrap())
                }
                (Kind::Flag(f), Kind::Flag(g)) => {
                    assert_eq!(def.flag(&rom, f).unwrap(), back.flag(&rom, g).unwrap())
                }
                _ => panic!("{}: another kind", e.title),
            }
        }
    }

    /// ICA-148's review: an element that Icarus shows but does not edit while a check is open is not written (TunerPro
    /// would edit it): refused by name with the check, written once the check is done (without the gate, which then
    /// has no use); `leave_out` takes it out and what uses it, naming each.
    #[test]
    fn an_element_resting_on_an_open_check_is_not_written() {
        let mut def = parse(ROUND).unwrap().definition;
        def.elements[0].rests_on = vec![Unchecked::ValueOrder, Unchecked::ImageStart];
        let err = write(&def).unwrap_err().to_string();
        assert!(
            err.contains("\"Fuel map\": it is not edited in Icarus while check ICA-55 is open")
                && err.contains("cannot stop TunerPro editing it"),
            "{err}"
        );
        assert!(err.contains("cannot hold one part"), "{err}");
        let text = write_with_checks(&def, &["ICA-55"]).unwrap();
        assert!(!text.contains(UNCHECKED));
        assert!(parse(&text).unwrap().definition.element("Fuel map").is_ok());

        // the map whose row axis is linked to it goes with it
        let (rest, why) = leave_out(&def);
        let titles: Vec<&str> = rest.elements.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(titles, ["Gain", "Trim", "Fan switch"]);
        assert_eq!(why.len(), 2, "{why:?}");
        assert!(why[0].starts_with("Fuel map: it is not edited in Icarus while check ICA-55"));
        assert_eq!(why[1], "EGR duty: it uses \"Fuel map\", which is left out");
        let back = parse(&write(&rest).unwrap()).unwrap().definition;
        assert_eq!(back, rest);
        assert_eq!(leave_out(&rest).1, Vec::<String>::new());
    }

    /// An element whose id is missing gets one not in use (the one after the highest, or from the start when the
    /// highest is the last there is); a stored axis kept as a column is written as a row of the same breakpoints.
    #[test]
    fn ids_are_given_and_a_column_axis_is_written_as_a_row() {
        let mut def = parse(ROUND).unwrap().definition;
        def.elements[4].id = None;
        let Kind::Table(t) = &mut def.elements[0].kind else {
            panic!()
        };
        let Axis::Stored(x) = &mut t.x else { panic!() };
        // the same three breakpoints, every 4 bytes, as one column
        (x.rows, x.cols, x.minor_stride_bits, x.major_stride_bits) = (3, 1, 0, 32);
        let back = parse(&write(&def).unwrap()).unwrap().definition;
        assert_eq!(back.elements[4].id, Some(5));
        let mut img = vec![0u8; 0x80];
        img[0x10..0x1C].copy_from_slice(&[1, 0, 9, 9, 2, 0, 9, 9, 3, 0, 9, 9]);
        let rom = Rom::new(img);
        let (Kind::Table(a), Kind::Table(b)) = (&def.elements[0].kind, &back.elements[0].kind)
        else {
            panic!()
        };
        assert_eq!(def.table(&rom, a).unwrap().x, ["4", "8", "12"]);
        assert_eq!(back.table(&rom, b).unwrap().x, ["4", "8", "12"]);

        // the highest id is u32::MAX: two elements with none get two ids no element has (before, both got u32::MAX)
        let mut def = parse(ROUND).unwrap().definition;
        def.elements[2].id = Some(u32::MAX);
        def.elements[3].id = None;
        def.elements[4].id = None;
        let ids: Vec<Option<u32>> = parse(&write(&def).unwrap())
            .unwrap()
            .definition
            .elements
            .iter()
            .map(|e| e.id)
            .collect();
        assert_eq!(ids, [Some(1), Some(2), Some(u32::MAX), Some(3), Some(4)]);
        let used: std::collections::HashSet<u32> = [1, 2, 3].into();
        assert_eq!(free_id(&used, 1), Some(4));
        assert_eq!(free_id(&used, u32::MAX), Some(u32::MAX));
    }

    /// What an XDF cannot hold is refused by the element's name, all of them at once, and no file is made.
    #[test]
    fn what_an_xdf_cannot_hold_is_refused_by_name() {
        let mut def = parse(ROUND).unwrap().definition;
        let Kind::Table(t) = &mut def.elements[0].kind else {
            panic!()
        };
        let Axis::Stored(x) = &mut t.x else { panic!() };
        (x.rows, x.cols) = (2, 2);
        let Kind::Constant(gain) = &mut def.elements[2].kind else {
            panic!()
        };
        gain.math = Expr::Bin(
            crate::expr::Op::Mul,
            Box::new(Expr::X),
            Box::new(Expr::Num(f64::INFINITY)),
        );
        def.elements[3].title = "Bell\u{7}".into();
        let err = write(&def).unwrap_err().to_string();
        assert!(
            err.starts_with("not written: a TunerPro definition cannot hold 3 parts"),
            "{err}"
        );
        assert!(
            err.contains("\"Fuel map\": its column axis is stored as a block of 2 x 2"),
            "{err}"
        );
        assert!(
            err.contains("\"Gain\": the formula of its value: inf"),
            "{err}"
        );
        assert!(
            err.contains("the title: it holds a character XML cannot (U+0007)"),
            "{err}"
        );
        assert!(!err.contains("EGR duty"), "{err}");

        let dir = std::env::temp_dir().join(format!("icarus-xdf-refused-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("out.xdf");
        assert!(save(&def, &[], &out, false).is_err());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "no file made");

        // a reading a newer Icarus wrote leaves that element out, with the reason; one this Icarus knows is read
        for (reading, kept) in [("SomethingNew", false), ("ImageStart", true)] {
            let text = ROUND.replace(
                "<title>EGR duty</title>",
                &format!("<title>EGR duty</title><icarus_unchecked reading=\"{reading}\" />"),
            );
            let p = parse(&text).unwrap();
            assert_eq!(p.definition.element("EGR duty").is_ok(), kept);
            if kept {
                assert_eq!(
                    p.definition.element("EGR duty").unwrap().rests_on,
                    [Unchecked::ImageStart]
                );
            } else {
                assert!(
                    p.skipped[0]
                        .starts_with("EGR duty: it rests on a reading this Icarus does not know"),
                    "{:?}",
                    p.skipped
                );
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `save` never writes over a file the definition was read from (however its path is written, a base included),
    /// a symbolic link, or a file already there without `replace`; with it, the file is replaced whole and keeps its
    /// permissions; only the new file is left.
    #[test]
    fn save_keeps_what_it_should_and_writes_whole() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("icarus-xdf-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let input = dir.join("in.xdf");
        let base = dir.join("base.xml");
        std::fs::write(&input, ROUND).unwrap();
        std::fs::write(&base, "a base").unwrap();
        let def = parse(ROUND).unwrap().definition;
        for same in [
            input.clone(),
            dir.join("sub/../in.xdf"),
            dir.join("./in.xdf"),
        ] {
            for replace in [false, true] {
                let err = save(&def, &[&input, &base], &same, replace).unwrap_err();
                assert!(err.contains("is the definition being read"), "{err}");
            }
        }
        let err = save(&def, &[&input, &base], &base, true).unwrap_err();
        assert!(err.contains("a file the definition is built from"), "{err}");
        std::fs::hard_link(&input, dir.join("link.xdf")).unwrap();
        assert!(save(&def, &[&input], &dir.join("link.xdf"), true).is_err());
        std::os::unix::fs::symlink(dir.join("elsewhere.xdf"), dir.join("sym.xdf")).unwrap();
        let err = save(&def, &[&input], &dir.join("sym.xdf"), true).unwrap_err();
        assert!(err.contains("is a symbolic link"), "{err}");
        assert!(!dir.join("elsewhere.xdf").exists());
        assert_eq!(std::fs::read_to_string(&input).unwrap(), ROUND, "untouched");
        assert_eq!(
            std::fs::read_to_string(&base).unwrap(),
            "a base",
            "untouched"
        );

        let out = dir.join("out.xdf");
        std::fs::write(&out, "an older export").unwrap();
        std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o600)).unwrap();
        let err = save(&def, &[&input], &out, false).unwrap_err();
        assert!(err.contains("is already there: pass --force"), "{err}");
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "an older export");
        save(&def, &[&input], &out, true).unwrap();
        assert_eq!(
            parse(&std::fs::read_to_string(&out).unwrap())
                .unwrap()
                .definition,
            def
        );
        assert_eq!(
            std::fs::metadata(&out).unwrap().permissions().mode() & 0o777,
            0o600,
            "the replaced file's permissions kept"
        );
        save(&def, &[&input], &dir.join("new.xdf"), false).unwrap();
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["base.xml", "in.xdf", "link.xdf", "new.xdf", "out.xdf", "sub", "sym.xdf"],
            "no temporary file left"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ICA-148's review (bugs in the reader before it): numbers are read as written or refused, never cut to fit. A
    /// size of 272 bits (was read as 16), an id past 32 bits (was cut), a fraction for an address (was 16 for 16.5), a
    /// word for a limit (was dropped, so no limit), and a stride backward (was read as packed) each leave their element
    /// out with the reason; "12.000000" is still 12.
    #[test]
    fn numbers_are_read_as_written_or_refused() {
        let one = |embedded: &str, extra: &str| {
            format!(
                r#"<XDFFORMAT version="1.70"><XDFHEADER /><XDFCONSTANT uniqueid="0x1"><title>V</title>
                <EMBEDDEDDATA {embedded} />{extra}</XDFCONSTANT></XDFFORMAT>"#
            )
        };
        let why = |text: String| {
            let p = parse(&text).unwrap();
            assert!(p.definition.elements.is_empty(), "{text}");
            p.skipped[0].clone()
        };
        let w = why(one(r#"mmedaddress="0x10" mmedelementsizebits="272""#, ""));
        assert!(
            w.contains("mmedelementsizebits of <EMBEDDEDDATA> is 272, past what it can be"),
            "{w}"
        );
        let w = why(one(r#"mmedaddress="16.5""#, ""));
        assert!(
            w.contains("mmedaddress of <EMBEDDEDDATA> is \"16.5\", not a whole number"),
            "{w}"
        );
        let w = why(one(r#"mmedaddress="0x10""#, "<max>lots</max>"));
        assert!(w.contains("<max> is \"lots\""), "{w}");
        let w = why(one(r#"mmedaddress="0x10" mmedminorstridebits="-8""#, ""));
        assert!(w.contains("a stride backward"), "{w}");
        let w = why(one(r#"mmedaddress="0x10""#, "")
            .replace("uniqueid=\"0x1\"", "uniqueid=\"0x100000000\""));
        assert!(
            w.contains("uniqueid of <XDFCONSTANT> is 4294967296, past what it can be"),
            "{w}"
        );
        let p = parse(&one(
            r#"mmedaddress="12.000000" mmedelementsizebits="16""#,
            "",
        ))
        .unwrap();
        let Kind::Constant(d) = &p.definition.elements[0].kind else {
            panic!()
        };
        assert_eq!((d.address, d.cell.bits), (12, 16));
        // a header number that does not read refuses the file
        assert!(parse(
            r#"<XDFFORMAT><XDFHEADER><BASEOFFSET offset="-1" /></XDFHEADER></XDFFORMAT>"#
        )
        .unwrap_err()
        .to_string()
        .contains("offset of <BASEOFFSET> is -1"));
    }

    /// ICA-148's review (a bug in the reader before it): a table whose count is past any image is left out at load,
    /// by name, and a table read from an image numbers its axes only after its values are read, so a huge count never
    /// makes that many labels.
    #[test]
    fn a_table_past_any_image_is_left_out() {
        let text = r#"<XDFFORMAT version="1.70"><XDFHEADER />
  <XDFTABLE uniqueid="0x1"><title>Huge</title>
    <XDFAXIS id="z"><EMBEDDEDDATA mmedaddress="0x0" mmedelementsizebits="8" mmedrowcount="1000000000000" mmedcolcount="1" /></XDFAXIS>
  </XDFTABLE>
  <XDFTABLE uniqueid="0x2"><title>Small</title>
    <XDFAXIS id="z"><EMBEDDEDDATA mmedaddress="0x0" mmedelementsizebits="8" mmedrowcount="2" mmedcolcount="1" /></XDFAXIS>
  </XDFTABLE>
</XDFFORMAT>"#;
        let p = parse(text).unwrap();
        assert_eq!(p.definition.elements.len(), 1);
        assert!(
            p.skipped[0]
                .starts_with("Huge: its values are 1000000000000 x 1 cells, more than any image"),
            "{:?}",
            p.skipped
        );
        // built by hand, past the readers' check: the image is too small, and no label is made first
        let mut def = p.definition;
        let Kind::Table(t) = &mut def.elements[0].kind else {
            panic!()
        };
        t.z.rows = 1_000_000_000_000;
        t.y = Axis::Index(1_000_000_000_000);
        let t = t.clone();
        let started = std::time::Instant::now();
        assert!(def.table(&Rom::new(vec![0; 16]), &t).is_err());
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
    }
}
