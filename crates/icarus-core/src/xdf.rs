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
//! `write` (ICA-148) writes a definition back as this format, refusing by name whatever it cannot hold; `save` writes it
//! to a file whole or not at all, never over the definition read. An element Icarus wrote keeps the readings it rests on
//! that are not checked (ICA-199) as `icarus_unchecked` children, which `parse` reads back.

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
    if let Some(h) = child(root, "XDFHEADER") {
        def.title = text_of(h, "deftitle");
        def.description = text_of(h, "description");
        if let Some(b) = child(h, "BASEOFFSET") {
            def.base_offset = attr_num(b, "offset").unwrap_or(0) as u64;
            def.base_subtract = attr_num(b, "subtract").unwrap_or(0) != 0;
        }
        if let Some(d) = child(h, "DEFAULTS") {
            defaults = Defaults {
                bits: attr_num(d, "datasizeinbits").unwrap_or(8) as u8,
                signed: attr_num(d, "signed").unwrap_or(0) != 0,
                lsb_first: attr_num(d, "lsbfirst").unwrap_or(0) != 0,
                float: attr_num(d, "float").unwrap_or(0) != 0,
            };
        }
        if let Some(r) = child(h, "REGION") {
            def.image_size = attr_num(r, "size").map(|s| s as usize);
        }
        for c in h.children().filter(|n| n.has_tag_name("CATEGORY")) {
            if let (Some(i), Some(name)) = (attr_num(c, "index"), c.attribute("name")) {
                categories.insert(i as u32, name.to_string());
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
        match kind.and_then(|k| Ok((k, rests_on(n)?))) {
            Ok((kind, rests_on)) => def.elements.push(Element {
                id: attr_num(n, "uniqueid").map(|v| v as u32),
                title,
                description: text_of(n, "description"),
                categories: n
                    .children()
                    .filter(|c| c.has_tag_name("CATEGORYMEM"))
                    .filter_map(|c| attr_num(c, "category"))
                    .filter_map(|k| categories.get(&((k as u32).wrapping_sub(1))).cloned())
                    .collect(),
                kind,
                rests_on,
            }),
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
    Ok(Parsed {
        definition: def,
        skipped,
    })
}

/// What an element Icarus wrote rests on that has not been checked (`UNCHECKED` children, ICA-148): an A2L's reading
/// keeps its open checks through an export, so it is still not edited while they are open. A name this Icarus does not
/// know leaves the element out: it rests on something that cannot be weighed.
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

/// "0x5B5C", "23" or "12.000000" as a number.
fn num(s: &str) -> Option<f64> {
    let s = s.trim();
    if let Some(h) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        return u64::from_str_radix(h, 16).ok().map(|v| v as f64);
    }
    s.parse::<f64>().ok()
}

fn attr_num(n: Node, a: &str) -> Option<i64> {
    n.attribute(a).and_then(num).map(|v| v as i64)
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
            "link" => Source::Element(
                attr_num(v, "linkid")
                    .filter(|l| (0..=u32::MAX as i64).contains(l))
                    .ok_or_else(|| {
                        DefError::Bad(format!(
                            "formula variable {id} links to no element (no linkid)"
                        ))
                    })? as u32,
            ),
            "address" => {
                let address = attr_num(v, "address").filter(|a| *a >= 0).ok_or_else(|| {
                    DefError::Bad(format!("formula variable {id} has no address"))
                })?;
                let flags = attr_num(v, "flags").map(|f| f as u32);
                let cell = Cell {
                    bits: attr_num(v, "sizeinbits").map_or(d.bits, |b| b as u8),
                    signed: flags.map_or(d.signed, |f| f & FLAG_SIGNED != 0),
                    little_endian: flags.map_or(d.lsb_first, |f| f & FLAG_LSB_FIRST != 0),
                    float: flags.map_or(d.float, |f| f & FLAG_FLOAT != 0),
                };
                cell.check()?;
                Source::Address {
                    address: address as u64,
                    cell,
                }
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
        attr_num(e, "mmedaddress").ok_or_else(|| DefError::Missing("no address".into()))?;
    if address < 0 {
        return Err(DefError::Bad("negative address".into()));
    }
    let flags = attr_num(e, "mmedtypeflags").map(|f| f as u32);
    let float = flags.map_or(d.float, |f| f & FLAG_FLOAT != 0);
    let cell = Cell {
        bits: attr_num(e, "mmedelementsizebits").map_or(d.bits, |b| b as u8),
        signed: flags.map_or(d.signed, |f| f & FLAG_SIGNED != 0),
        little_endian: flags.map_or(d.lsb_first, |f| f & FLAG_LSB_FIRST != 0),
        float,
    };
    cell.check()?;
    let count = |a: &str, default: usize| {
        attr_num(e, a)
            .filter(|v| *v > 0)
            .map_or(default, |v| v as usize)
    };
    let float_of = |tag: &str| child(n, tag).and_then(|c| c.text()).and_then(num);
    let (math, vars) = math(n, d)?;
    Ok(Data {
        address: address as u64,
        cell,
        rows: count("mmedrowcount", rows_default),
        cols: count("mmedcolcount", cols_default),
        column_major: flags.is_some_and(|f| f & FLAG_COLUMN_MAJOR != 0),
        minor_stride_bits: attr_num(e, "mmedminorstridebits").unwrap_or(0).max(0),
        major_stride_bits: attr_num(e, "mmedmajorstridebits").unwrap_or(0).max(0),
        math,
        vars,
        units: text_of(n, "units"),
        decimals: float_of("decimalpl").map_or(2, |v| v.clamp(0.0, 9.0) as u8),
        min: float_of("min"),
        max: float_of("max"),
    })
}

fn axis(n: Node, d: Defaults) -> Result<Axis, DefError> {
    let said = text_of(n, "indexcount")
        .parse::<usize>()
        .ok()
        .filter(|c| *c > 0);
    let count = said.unwrap_or(1);
    if let Some(link) = child(n, "embedinfo").and_then(|e| attr_num(e, "linkobjid")) {
        let (math, vars) = math(n, d)?;
        return Ok(Axis::Link {
            id: link as u32,
            math,
            vars,
            units: text_of(n, "units"),
        });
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
    let mut labels: Vec<(i64, String)> = n
        .children()
        .filter(|c| c.has_tag_name("LABEL"))
        .filter_map(|c| Some((attr_num(c, "index")?, c.attribute("value")?.to_string())))
        .collect();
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
    let mask = child(n, "mask")
        .and_then(|m| m.text())
        .and_then(num)
        .map_or(1, |m| m as u64);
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

/// The child an element Icarus writes names each open check with (`<icarus_unchecked reading="ImageBase" />`). TunerPro
/// passes over elements it does not know; Icarus reads them back (`rests_on`).
const UNCHECKED: &str = "icarus_unchecked";

/// The largest number an attribute is read back exactly (`num` reads through an f64).
const EXACT: u64 = 1 << 53;

/// A definition as a TunerPro XML definition (XDFFORMAT 1.70): the header (title, description, base offset, image size,
/// categories), constants, tables with their axes (positions, labels, stored breakpoints, links to another element),
/// switches, formulas with their variables, units, decimals and limits, and what each element rests on that has not been
/// checked. Reading the text back (`parse`) gives the same definition, except that an element with no id is given the
/// next one free (TunerPro links elements by id) and a stored axis written as a column is read as a row of the same
/// breakpoints.
///
/// Whatever the file cannot hold is refused, never left out: the error names each element and why, so a definition is
/// written whole or not at all. The text is ASCII (other characters as character references), so its encoding is never
/// in doubt.
pub fn write(def: &Definition) -> Result<String, DefError> {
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

    // ids: each element's own, and the next free for one with none
    let mut next = def
        .elements
        .iter()
        .filter_map(|e| e.id)
        .max()
        .map_or(1, |m| m.saturating_add(1));
    for e in &def.elements {
        let id = e.id.unwrap_or_else(|| {
            let id = next;
            next = next.saturating_add(1);
            id
        });
        let mut why = Vec::new();
        let mut el = Writer::default();
        el.element(e, id, &cats, &mut why);
        if why.is_empty() {
            w.out.push_str(&el.out);
        } else {
            let name = if e.title.is_empty() {
                "(untitled)"
            } else {
                &e.title
            };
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

/// Writes `def` as an XDF to `out` (`write`), whole or not at all (a new file in the same folder, then renamed over
/// `out`). Refused: `out` the same file as `input` (the definition read: a fix is saved as a new file, the one it came
/// from kept), and anything `write` refuses, before any file is made.
pub fn save(
    def: &Definition,
    input: Option<&std::path::Path>,
    out: &std::path::Path,
) -> Result<(), String> {
    if let Some(input) = input {
        if same_file(input, out) {
            return Err(format!(
                "{} is the definition being read: give the new XDF another name",
                out.display()
            ));
        }
    }
    let text = write(def).map_err(|e| e.to_string())?;
    crate::sidecar::write_whole(out, &text).map_err(|e| format!("{}: {e}", out.display()))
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
        for u in &e.rests_on {
            self.line(2, &format!("<{UNCHECKED} reading=\"{}\" />", u.name()));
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
    <icarus_unchecked reading="ValueOrder" />
    <icarus_unchecked reading="ImageStart" />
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
        // what ICA-135 classifies by (the title, the description, the categories) is kept, and so is what an element
        // rests on (ICA-199)
        let egr = back.element("EGR duty").unwrap();
        assert_eq!(egr.categories, ["EGR", "Emissions"]);
        assert_eq!(egr.description, "exhaust gas recirculation duty by gear");
        assert_eq!(egr.rests_on, [Unchecked::ValueOrder, Unchecked::ImageStart]);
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

    /// An element whose id is missing gets the next one free; a stored axis kept as a column is written as a row of the
    /// same breakpoints.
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
        assert!(save(&def, None, &out).is_err());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "no file made");

        // a reading a newer Icarus wrote leaves that element out, with the reason
        let newer = ROUND.replace("reading=\"ImageStart\"", "reading=\"SomethingNew\"");
        let p = parse(&newer).unwrap();
        assert!(p.definition.element("EGR duty").is_err());
        assert!(
            p.skipped[0].starts_with("EGR duty: it rests on a reading this Icarus does not know"),
            "{:?}",
            p.skipped
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `save` never writes over the definition read (however its path is written) and leaves only the new file.
    #[test]
    fn save_keeps_the_definition_read_and_writes_whole() {
        let dir = std::env::temp_dir().join(format!("icarus-xdf-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let input = dir.join("in.xdf");
        std::fs::write(&input, ROUND).unwrap();
        let def = parse(ROUND).unwrap().definition;
        for same in [
            input.clone(),
            dir.join("sub/../in.xdf"),
            dir.join("./in.xdf"),
        ] {
            let err = save(&def, Some(&input), &same).unwrap_err();
            assert!(err.contains("is the definition being read"), "{err}");
        }
        std::fs::hard_link(&input, dir.join("link.xdf")).unwrap();
        assert!(save(&def, Some(&input), &dir.join("link.xdf")).is_err());
        assert_eq!(std::fs::read_to_string(&input).unwrap(), ROUND, "untouched");

        let out = dir.join("out.xdf");
        std::fs::write(&out, "an older export").unwrap();
        save(&def, Some(&input), &out).unwrap();
        assert_eq!(
            parse(&std::fs::read_to_string(&out).unwrap())
                .unwrap()
                .definition,
            def
        );
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            ["in.xdf", "link.xdf", "out.xdf", "sub"],
            "no temporary file left"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
