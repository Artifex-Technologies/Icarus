//! EcuFlash and RomRaider ROM definitions (XML; the root is `<rom>`, or RomRaider's `<roms>` of several): the format
//! Subaru and EcuFlash users share. Written from public descriptions of the format and the layout of shared definition
//! files, not from either program's source (docs/REFERENCES.md).
//!
//! What is read:
//! - `romid`: `xmlid`, `internalidaddress` (hex), `internalidstring` (`RomId`, for a later check that an image is the
//!   ROM a definition is for; nothing uses it yet), `filesize` ("512kb") as the image size, and make, model and year as
//!   the description;
//! - bases: EcuFlash's `<include>XMLID</include>` and RomRaider's `<rom base="XMLID">`, looked for in the same file
//!   (RomRaider), then as `XMLID.xml` in the same folder, then in the `romid` of every `.xml` file there. A base's
//!   tables and scalings come first; the including file's add to them and change them, a table matched by its name, an
//!   axis by its `type`, by its name, or by EcuFlash's short names `X` and `Y`. A loop of bases, a base not found, or
//!   bases deeper than `MAX_INCLUDES` are refused with the reason;
//! - scalings: EcuFlash's named `<scaling>` (a table's `scaling="NAME"`) and RomRaider's own `<scaling>` inside a table:
//!   the expression to the real value (`toexpr` / `expression`), the one back to the stored number (`frexpr` /
//!   `to_byte`, which must agree with it), `storagetype` (`int8` to `uint32`, `float`), `endian` (`big`, `little`; on
//!   the table or its scaling, needed for anything wider than a byte), `units`, `format` (`%.2f` or `0.00` give the
//!   decimals), `min` and `max`;
//! - tables: `1D` (one value), `2D` (one axis), `3D` (an `X Axis` across, a `Y Axis` down), at `address` (EcuFlash,
//!   hex) or `storageaddress` (RomRaider), with axes stored in the image (`X Axis`, `Y Axis`, their count from
//!   `elements`, or the table's `sizex` / `sizey`) or written in the definition (`Static X Axis`, `Static Y Axis`, their
//!   `<data>` labels); `category` and `<description>`. A 3D table's values are read a row (one `Y Axis` breakpoint) at
//!   a time, or a column at a time with `swapxy="true"`: that order is read as public descriptions give it, not checked
//!   against either program, so a map of more than one row and column is not edited while that check is open
//!   (`Unchecked::RomTableOrder`).
//!
//! Formulas go through Icarus's own formula reader (`expr`), as for XDF and A2L: an expression it cannot read leaves
//! that table out, by name, not the file. So do switches (RomRaider's `Switch` of byte patterns), lists of named values
//! (`bloblist`), and what the format does not confirm (ICA-147's review): `flipx` / `flipy`, a table its ROM describes
//! twice, several `<scaling>`s in one table, an axis whose count disagrees with the table's size, scaling expressions
//! no stored number could compare, and anything else not listed here. A nonzero RomRaider `ramoffset` refuses the
//! definition. A base's table that the ROM gives no address is not in this ROM; it is counted (`Loaded::unplaced`), not
//! listed as left out. Each base is read and merged once however often it is included, at most `MAX_BASES` of them.
//! Each file is at most `MAX_BYTES` and nested at most `crate::xdf::MAX_DEPTH` deep.

use crate::def::{Axis, Data, DefError, Definition, Element, Kind, Parsed, Table, Unchecked};
use crate::expr::Expr;
use crate::rom::Cell;
use roxmltree::Node;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// The largest definition file read, a base included: the same bound as any definition (`def::MAX_BYTES`), so a base
/// is never refused where the same file would be read as the definition itself.
pub const MAX_BYTES: u64 = crate::def::MAX_BYTES;
/// The longest chain of bases (a ROM, its base, that base's base...).
pub const MAX_INCLUDES: usize = 16;
/// The most bases one definition is built from (each read and merged once, however often it is included).
pub const MAX_BASES: usize = 256;
/// The most files of a folder looked through for a base.
const MAX_FOLDER_FILES: usize = 4096;

/// What a ROM definition says the ROM is: the id a definition is known by, and where in the image its own id is
/// written and what it says (EcuFlash's and RomRaider's check that an image is this ROM).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RomId {
    pub xmlid: String,
    pub internal_id_address: Option<u64>,
    pub internal_id_string: String,
}

/// A ROM definition read with its bases.
#[derive(Debug)]
pub struct Loaded {
    pub parsed: Parsed,
    pub rom_id: RomId,
    /// The bases it was built on, by xmlid, in the order they were read (a base before what includes it).
    pub bases: Vec<String>,
    /// The tables the bases describe that this ROM gives no address (not in this ROM).
    pub unplaced: usize,
    /// The files its bases were read from (the definition's own file not among them; a base in the same file neither).
    pub files: Vec<PathBuf>,
}

/// The root element's name, without reading the whole file: what follows the XML declaration, comments and a DOCTYPE.
pub fn root_name(text: &str) -> Option<&str> {
    let mut t = text.trim_start_matches('\u{feff}').trim_start();
    loop {
        if let Some(r) = t.strip_prefix("<?") {
            t = r.split_once("?>")?.1.trim_start();
        } else if let Some(r) = t.strip_prefix("<!--") {
            t = r.split_once("-->")?.1.trim_start();
        } else if let Some(r) = t.strip_prefix("<!") {
            t = r.split_once('>')?.1.trim_start();
        } else {
            let r = t.strip_prefix('<')?;
            let end = r
                .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
                .unwrap_or(r.len());
            return Some(&r[..end]);
        }
    }
}

/// Whether `text` is a ROM definition (its root is `<rom>` or `<roms>`).
pub fn looks_like(text: &str) -> bool {
    matches!(root_name(text), Some("rom" | "roms"))
}

/// Reads the ROM definition at `path`, its bases from the same folder (the current folder for a bare file name).
pub fn load(path: &Path) -> Result<Loaded, DefError> {
    let text = read_file(path)?;
    parse(&text, Some(folder_of(path)))
}

/// The folder a file is in: `Path::parent` gives "" for a bare file name, which names no folder to look in.
pub(crate) fn folder_of(path: &Path) -> &Path {
    match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    }
}

/// Reads a ROM definition's text; its bases are looked for in `folder` (None: a definition with bases is refused, as
/// there is nowhere to look).
pub fn parse(text: &str, folder: Option<&Path>) -> Result<Loaded, DefError> {
    let doc = crate::xdf::read_xml(text)?;
    let root = doc.root_element();
    let roms: Vec<RomDef> = match root.tag_name().name() {
        "rom" => vec![rom_def(root)?],
        "roms" => root
            .children()
            .filter(|c| c.has_tag_name("rom"))
            .map(rom_def)
            .collect::<Result<_, _>>()?,
        other => {
            return Err(DefError::Bad(format!(
                "not an EcuFlash or RomRaider definition (the root is <{other}>, not <rom>)"
            )))
        }
    };
    // the ROM itself: the one no other ROM of the file is built on
    let leaves: Vec<&RomDef> = roms
        .iter()
        .filter(|r| !roms.iter().any(|o| o.includes.contains(&r.id.xmlid)))
        .collect();
    let leaf = match leaves.as_slice() {
        [one] => (*one).clone(),
        [] => return Err(DefError::Bad("the file holds no ROM".into())),
        many => {
            let names: Vec<&str> = many.iter().take(5).map(|r| r.id.xmlid.as_str()).collect();
            return Err(DefError::Bad(format!(
                "the file describes {} ROMs ({}{}); Icarus reads a file of one ROM and its bases",
                many.len(),
                names.join(", "),
                if many.len() > 5 { ", ..." } else { "" }
            )));
        }
    };
    let mut lib = Library {
        folder,
        same_file: roms,
        index: None,
        resolved: HashMap::new(),
        resolves: 0,
        files: Vec::new(),
    };
    let mut stack = Vec::new();
    let merged = lib.resolve(&leaf, &mut stack)?;
    let mut loaded = build(&leaf, &merged)?;
    loaded.files = lib.files;
    Ok(loaded)
}

type Attrs = BTreeMap<String, String>;

#[derive(Clone, Debug, Default)]
struct TableDef {
    attrs: Attrs,
    /// RomRaider's own `<scaling>` inside the table.
    scaling: Option<Attrs>,
    description: Option<String>,
    /// A static axis's `<data>` labels.
    data: Option<Vec<String>>,
    /// RomRaider's switch states (`<state>`).
    states: bool,
    /// How many `<scaling>` children it has (more than one: which holds is not known).
    scaling_count: usize,
    subs: Vec<TableDef>,
}

impl TableDef {
    fn get(&self, k: &str) -> Option<&str> {
        self.attrs.get(k).map(String::as_str)
    }

    fn name(&self) -> &str {
        self.get("name").unwrap_or("")
    }

    fn kind(&self) -> String {
        self.get("type").unwrap_or("").trim().to_ascii_lowercase()
    }
}

#[derive(Clone, Debug, Default)]
struct RomDef {
    id: RomId,
    includes: Vec<String>,
    filesize: Option<usize>,
    about: Vec<String>,
    scalings: Vec<(String, Attrs)>,
    tables: Vec<TableDef>,
    /// Table names this ROM describes more than once (which description holds is not known).
    twice: BTreeSet<String>,
}

#[derive(Default)]
struct Merged {
    scalings: Vec<(String, Attrs)>,
    tables: Vec<TableDef>,
    filesize: Option<usize>,
    bases: Vec<String>,
    /// Table names a ROM of the chain describes more than once, with that ROM's xmlid.
    twice: BTreeMap<String, String>,
}

/// The xmlid in a `<rom>`'s `romid`, read alone (to find a base without reading every ROM whole).
fn xmlid_of(n: Node) -> Option<String> {
    let romid = n.children().find(|c| c.has_tag_name("romid"))?;
    let x = romid.children().find(|c| c.has_tag_name("xmlid"))?;
    Some(text(x))
}

fn attrs(n: Node) -> Attrs {
    n.attributes()
        .map(|a| (a.name().to_ascii_lowercase(), a.value().to_string()))
        .collect()
}

fn text(n: Node) -> String {
    n.text().unwrap_or("").trim().to_string()
}

fn rom_def(n: Node) -> Result<RomDef, DefError> {
    let mut r = RomDef::default();
    if let Some(base) = n.attribute("base") {
        if !base.trim().is_empty() {
            r.includes.push(base.trim().to_string());
        }
    }
    for c in n.children().filter(|c| c.is_element()) {
        match c.tag_name().name() {
            "romid" => {
                for f in c.children().filter(|f| f.is_element()) {
                    let v = text(f);
                    match f.tag_name().name() {
                        "xmlid" => r.id.xmlid = v,
                        "internalidaddress" => {
                            r.id.internal_id_address = Some(hex(&v).ok_or_else(|| {
                                DefError::Bad(format!(
                                    "the romid's internalidaddress \"{v}\" is not a hex number"
                                ))
                            })?)
                        }
                        "internalidstring" => r.id.internal_id_string = v,
                        // RomRaider's RAM offset: what it does to an address is not confirmed, so a nonzero one is
                        // refused rather than guessed at
                        "ramoffset" => {
                            let off = hex(&v).ok_or_else(|| {
                                DefError::Bad(format!(
                                    "the romid's ramoffset \"{v}\" is not a hex number"
                                ))
                            })?;
                            if off != 0 {
                                return Err(DefError::Bad(format!(
                                    "{} has a ramoffset of 0x{off:X} (RomRaider's), which Icarus does not read yet: \
                                     where its tables lie is not known",
                                    xmlid_of(n).unwrap_or_default()
                                )));
                            }
                        }
                        "filesize" => r.filesize = file_size(&v),
                        "make" | "model" | "submodel" | "year" | "market" | "transmission"
                            if !v.is_empty() =>
                        {
                            r.about.push(v)
                        }
                        _ => {}
                    }
                }
            }
            "include" => {
                let v = text(c);
                if !v.is_empty() {
                    r.includes.push(v);
                }
            }
            "scaling" => {
                let a = attrs(c);
                if let Some(name) = a.get("name").cloned() {
                    r.scalings.push((name, a));
                }
            }
            "table" => {
                let t = table_def(c);
                if r.tables.iter().any(|o| o.name() == t.name()) {
                    r.twice.insert(t.name().to_string());
                } else {
                    r.tables.push(t);
                }
            }
            _ => {}
        }
    }
    if r.id.xmlid.is_empty() {
        return Err(DefError::Bad("a ROM has no romid xmlid".into()));
    }
    Ok(r)
}

fn table_def(n: Node) -> TableDef {
    let mut t = TableDef {
        attrs: attrs(n),
        ..Default::default()
    };
    for c in n.children().filter(|c| c.is_element()) {
        match c.tag_name().name() {
            "table" => t.subs.push(table_def(c)),
            "scaling" => {
                t.scaling = Some(attrs(c));
                t.scaling_count += 1;
            }
            "description" => t.description = Some(text(c)),
            "data" => t.data.get_or_insert_with(Vec::new).push(text(c)),
            "state" => t.states = true,
            _ => {}
        }
    }
    t
}

/// "2B506", "0x2B506": addresses and ids are hex in both formats.
fn hex(s: &str) -> Option<u64> {
    let s = s.trim();
    let h = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s);
    u64::from_str_radix(h, 16).ok()
}

/// "512kb", "1mb", "196608".
fn file_size(s: &str) -> Option<usize> {
    let l = s.trim().to_ascii_lowercase();
    let (n, mult) = if let Some(n) = l.strip_suffix("kb") {
        (n, 1usize << 10)
    } else if let Some(n) = l.strip_suffix("mb") {
        (n, 1 << 20)
    } else {
        (l.as_str(), 1)
    };
    n.trim().parse::<usize>().ok()?.checked_mul(mult)
}

/// A file of at most `MAX_BYTES`, never a device; Latin-1 when it is not UTF-8.
fn read_file(path: &Path) -> Result<String, DefError> {
    let meta = std::fs::metadata(path).map_err(|e| DefError::Missing(e.to_string()))?;
    if !meta.is_file() {
        return Err(DefError::Bad("not a regular file".into()));
    }
    if meta.len() > MAX_BYTES {
        return Err(DefError::Bad(format!(
            "{} bytes, more than the {} a definition may be",
            meta.len(),
            MAX_BYTES
        )));
    }
    let bytes = std::fs::read(path).map_err(|e| DefError::Missing(e.to_string()))?;
    Ok(match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => e.into_bytes().iter().map(|b| *b as char).collect(),
    })
}

/// A folder's ROMs by xmlid: each the ROM (or why it does not read) and the file it is in.
type FolderIndex = HashMap<String, (Result<RomDef, String>, PathBuf)>;

/// Where a load finds its bases, and what it has read: each base read and merged once, however often it is included
/// (ICA-147's review: ten layers each including the next four times had been 4^10 merges, and each base looked for
/// read the folder again).
struct Library<'a> {
    folder: Option<&'a Path>,
    same_file: Vec<RomDef>,
    /// The folder's ROMs by xmlid, read once, when a base is not `XMLID.xml`: each the ROM (or why it does not read)
    /// and its file.
    index: Option<FolderIndex>,
    /// Each base merged with its own bases, by xmlid.
    resolved: HashMap<String, Rc<Merged>>,
    resolves: usize,
    files: Vec<PathBuf>,
}

/// The ROMs of one definition file's text, each by its xmlid (or why it does not read).
fn roms_in(text: &str) -> Vec<(String, Result<RomDef, String>)> {
    let Ok(doc) = crate::xdf::read_xml(text) else {
        return vec![];
    };
    let root = doc.root_element();
    let roms: Vec<Node> = if root.has_tag_name("rom") {
        vec![root]
    } else if root.has_tag_name("roms") {
        root.children().filter(|c| c.has_tag_name("rom")).collect()
    } else {
        vec![]
    };
    roms.into_iter()
        .filter_map(|r| Some((xmlid_of(r)?, rom_def(r).map_err(|e| e.to_string()))))
        .collect()
}

impl Library<'_> {
    /// The ROM `xmlid`, which `by` includes, and the file it is in (None: the definition's own file).
    fn find(&mut self, xmlid: &str, by: &str) -> Result<(RomDef, Option<PathBuf>), DefError> {
        if let Some(r) = self.same_file.iter().find(|r| r.id.xmlid == xmlid) {
            return Ok((r.clone(), None));
        }
        let Some(folder) = self.folder else {
            return Err(DefError::Missing(format!(
                "{by} includes {xmlid}, which is looked for in the definition's folder: open the definition by its \
                 path"
            )));
        };
        if xmlid.contains(['/', '\\', '\0']) || xmlid.starts_with('.') {
            return Err(DefError::Bad(format!(
                "{by} includes \"{xmlid}\", which cannot be the name of a file beside it"
            )));
        }
        let found = |r: Result<RomDef, String>, p: PathBuf| match r {
            Ok(r) => Ok((r, Some(p))),
            Err(why) => Err(DefError::Bad(format!(
                "{by} includes {xmlid}, which does not read ({}): {why}",
                p.display()
            ))),
        };
        // XMLID.xml first
        let named = folder.join(format!("{xmlid}.xml"));
        if named.is_file() {
            if let Ok(text) = read_file(&named) {
                if let Some((_, r)) = roms_in(&text).into_iter().find(|(x, _)| x == xmlid) {
                    return found(r, named);
                }
            }
        }
        // else the folder's files, each read once for the whole load
        if self.index.is_none() {
            let mut index = HashMap::new();
            if let Ok(entries) = std::fs::read_dir(folder) {
                let mut paths: Vec<PathBuf> = entries
                    .filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("xml")))
                    .take(MAX_FOLDER_FILES)
                    .collect();
                paths.sort();
                for p in paths {
                    let Ok(text) = read_file(&p) else { continue };
                    if !looks_like(&text) {
                        continue;
                    }
                    for (x, r) in roms_in(&text) {
                        index.entry(x).or_insert_with(|| (r, p.clone()));
                    }
                }
            }
            self.index = Some(index);
        }
        match self.index.as_ref().and_then(|i| i.get(xmlid)) {
            Some((r, p)) => found(r.clone(), p.clone()),
            None => Err(DefError::Missing(format!(
                "{by} includes {xmlid}, which is not in {} (looked for {xmlid}.xml and the romid of every .xml file \
                 there)",
                folder.display()
            ))),
        }
    }

    /// `rom` with its bases merged in, bases first. A base already merged (included twice, by this ROM or through
    /// another base) is not merged again; each base is read and merged with its own bases once for the whole load.
    fn resolve(&mut self, rom: &RomDef, stack: &mut Vec<String>) -> Result<Rc<Merged>, DefError> {
        if let Some(m) = self.resolved.get(&rom.id.xmlid) {
            return Ok(m.clone());
        }
        self.resolves += 1;
        if self.resolves > MAX_BASES + 1 {
            return Err(DefError::Bad(format!(
                "the definition is built from more than {MAX_BASES} bases"
            )));
        }
        stack.push(rom.id.xmlid.clone());
        if stack.len() > MAX_INCLUDES {
            return Err(DefError::Bad(format!(
                "the bases go deeper than {MAX_INCLUDES} ({})",
                stack.join(" includes ")
            )));
        }
        let mut m = Merged::default();
        for inc in &rom.includes {
            if stack.contains(inc) {
                let from = stack.iter().position(|s| s == inc).unwrap_or(0);
                let mut chain: Vec<&str> = stack[from..].iter().map(String::as_str).collect();
                chain.push(inc);
                return Err(DefError::Bad(format!(
                    "the definitions include each other in a loop ({}), so none of them can be read",
                    chain.join(" includes ")
                )));
            }
            if m.bases.contains(inc) {
                continue;
            }
            let b = match self.resolved.get(inc) {
                Some(b) => b.clone(),
                None => {
                    let (base, file) = self.find(inc, &rom.id.xmlid)?;
                    if let Some(f) = file {
                        if !self.files.contains(&f) {
                            self.files.push(f);
                        }
                    }
                    self.resolve(&base, stack)?
                }
            };
            for (name, s) in &b.scalings {
                put_scaling(&mut m.scalings, name.clone(), s.clone());
            }
            for t in &b.tables {
                put_table(&mut m.tables, t);
            }
            m.filesize = b.filesize.or(m.filesize);
            for x in &b.bases {
                if !m.bases.contains(x) {
                    m.bases.push(x.clone());
                }
            }
            if !m.bases.contains(inc) {
                m.bases.push(inc.clone());
            }
            for (k, v) in &b.twice {
                m.twice.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
        for (name, s) in &rom.scalings {
            put_scaling(&mut m.scalings, name.clone(), s.clone());
        }
        for t in &rom.tables {
            put_table(&mut m.tables, t);
        }
        for t in &rom.twice {
            m.twice
                .entry(t.clone())
                .or_insert_with(|| rom.id.xmlid.clone());
        }
        m.filesize = rom.filesize.or(m.filesize);
        stack.pop();
        let m = Rc::new(m);
        self.resolved.insert(rom.id.xmlid.clone(), m.clone());
        Ok(m)
    }
}

fn put_scaling(list: &mut Vec<(String, Attrs)>, name: String, s: Attrs) {
    match list.iter_mut().find(|(n, _)| *n == name) {
        Some(e) => e.1 = s,
        None => list.push((name, s)),
    }
}

fn put_table(list: &mut Vec<TableDef>, t: &TableDef) {
    match list.iter_mut().find(|b| b.name() == t.name()) {
        Some(b) => overlay(b, t),
        None => list.push(t.clone()),
    }
}

/// `child`'s description of a table laid over its base's: what it says replaces what the base says.
fn overlay(base: &mut TableDef, child: &TableDef) {
    for (k, v) in &child.attrs {
        base.attrs.insert(k.clone(), v.clone());
    }
    if child.scaling.is_some() {
        base.scaling.clone_from(&child.scaling);
        base.scaling_count = child.scaling_count;
    }
    if child.description.is_some() {
        base.description.clone_from(&child.description);
    }
    if child.data.is_some() {
        base.data.clone_from(&child.data);
    }
    base.states |= child.states;
    for sub in &child.subs {
        let kind = sub.kind();
        let by_type = (!kind.is_empty())
            .then(|| base.subs.iter().position(|b| b.kind() == kind))
            .flatten();
        let by_name = || base.subs.iter().position(|b| b.name() == sub.name());
        // EcuFlash's short names: "X" is the table's X axis, "Y" its Y axis
        let short = || {
            let end = match sub.name() {
                "X" | "x" => "x axis",
                "Y" | "y" => "y axis",
                _ => return None,
            };
            base.subs.iter().position(|b| b.kind().ends_with(end))
        };
        if let Some(i) = by_type.or_else(by_name) {
            overlay(&mut base.subs[i], sub);
        } else if let Some(i) = short() {
            let mut s = sub.clone();
            s.attrs.remove("name");
            overlay(&mut base.subs[i], &s);
        } else {
            base.subs.push(sub.clone());
        }
    }
}

fn build(leaf: &RomDef, m: &Merged) -> Result<Loaded, DefError> {
    let mut def = Definition {
        title: leaf.id.xmlid.clone(),
        description: leaf.about.join(", "),
        image_size: m.filesize,
        ..Default::default()
    };
    let mut skipped = Vec::new();
    let mut unplaced = 0;
    for t in &m.tables {
        if t.get("address").or(t.get("storageaddress")).is_none() {
            unplaced += 1;
            continue;
        }
        let name = t.name().to_string();
        let r = match m.twice.get(&name) {
            Some(rom) => Err(format!(
                "{rom} describes it twice, so which description holds is not known"
            )),
            None => element(t, &m.scalings),
        };
        match r {
            Ok((kind, rests_on)) => def.elements.push(Element {
                id: None,
                title: name,
                // a `<description>` child, else EcuFlash's `description` attribute
                description: t
                    .description
                    .clone()
                    .or_else(|| t.get("description").map(|d| d.trim().to_string()))
                    .unwrap_or_default(),
                categories: t
                    .get("category")
                    .filter(|c| !c.trim().is_empty())
                    .map(|c| vec![c.to_string()])
                    .unwrap_or_default(),
                kind,
                rests_on,
            }),
            Err(why) => skipped.push(format!(
                "{}: {why}",
                if name.is_empty() { "(untitled)" } else { &name }
            )),
        }
    }
    // a table named twice that the ROM does not place is not in it either way
    skipped.extend(def.drop_oversized());
    Ok(Loaded {
        parsed: Parsed {
            definition: def,
            skipped,
        },
        rom_id: leaf.id.clone(),
        bases: m.bases.clone(),
        unplaced,
        files: Vec::new(),
    })
}

fn address(t: &TableDef, what: &str) -> Result<u64, String> {
    let a = t
        .get("address")
        .or(t.get("storageaddress"))
        .ok_or_else(|| format!("{what} has no address"))?;
    hex(a).ok_or_else(|| format!("the address of {what} (\"{a}\") is not a hex number"))
}

fn count(s: Option<&str>) -> Option<usize> {
    s.and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n > 0)
}

fn element(t: &TableDef, scalings: &[(String, Attrs)]) -> Result<(Kind, Vec<Unchecked>), String> {
    if t.states {
        return Err("a switch of named byte patterns, which Icarus does not read".into());
    }
    // RomRaider's flipx / flipy: what it changes is not confirmed (the display, or the order read), so not guessed
    for x in std::iter::once(t).chain(&t.subs) {
        for flip in ["flipx", "flipy"] {
            if let Some(v) = x.get(flip) {
                if !v.trim().eq_ignore_ascii_case("false") {
                    return Err(format!(
                        "it carries {flip}=\"{v}\" (RomRaider's), which Icarus does not read yet"
                    ));
                }
            }
        }
    }
    let at = address(t, "the table")?;
    let z = |rows: usize, cols: usize| data(t, scalings, at, rows, cols, "the table");
    let kind = t.kind();
    match kind.as_str() {
        "1d" => Ok((Kind::Constant(z(1, 1)?), vec![])),
        "2d" => {
            let axis = t.subs.iter().find(|s| s.kind().ends_with("axis"));
            let Some(a) = axis else {
                let n = count(t.get("elements"))
                    .or(count(t.get("sizey")))
                    .ok_or("it has no axis and does not say how many values it holds")?;
                return Ok((
                    Kind::Table(Table {
                        x: Axis::Index(1),
                        y: Axis::Index(n),
                        z: z(n, 1)?,
                    }),
                    vec![],
                ));
            };
            let across = a.kind().ends_with("x axis");
            let (ax, n) = axis_of(a, t, scalings, if across { 'x' } else { 'y' })?;
            let table = if across {
                Table {
                    x: ax,
                    y: Axis::Index(1),
                    z: z(1, n)?,
                }
            } else {
                Table {
                    x: Axis::Index(1),
                    y: ax,
                    z: z(n, 1)?,
                }
            };
            Ok((Kind::Table(table), vec![]))
        }
        "3d" => {
            let find = |end: &str| t.subs.iter().find(|s| s.kind().ends_with(end));
            let xs = find("x axis").ok_or("it has no X axis")?;
            let ys = find("y axis").ok_or("it has no Y axis")?;
            let (x, nx) = axis_of(xs, t, scalings, 'x')?;
            let (y, ny) = axis_of(ys, t, scalings, 'y')?;
            let mut values = z(ny, nx)?;
            values.column_major = t
                .get("swapxy")
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("true"));
            let rests = if nx > 1 && ny > 1 {
                vec![Unchecked::RomTableOrder]
            } else {
                vec![]
            };
            Ok((Kind::Table(Table { x, y, z: values }), rests))
        }
        "switch" | "bitwiseswitch" => {
            Err("a switch of named byte patterns, which Icarus does not read".into())
        }
        "" => Err("it does not say what kind of table it is (no type)".into()),
        other => Err(format!(
            "it is of type \"{other}\", which Icarus does not read"
        )),
    }
}

/// An axis of `parent` and its number of breakpoints.
fn axis_of(
    a: &TableDef,
    parent: &TableDef,
    scalings: &[(String, Attrs)],
    which: char,
) -> Result<(Axis, usize), String> {
    let what = format!("the {} axis", which.to_ascii_uppercase());
    let kind = a.kind();
    let size = if which == 'x' { "sizex" } else { "sizey" };
    let (own, table) = (count(a.get("elements")), count(parent.get(size)));
    if let (Some(n), Some(m)) = (own, table) {
        if n != m {
            return Err(format!(
                "{what} says {n} breakpoints and the table's {size} {m}, and which holds is not known"
            ));
        }
    }
    let said = own.or(table);
    if kind.starts_with("static") {
        let labels = a.data.clone().unwrap_or_default();
        if labels.is_empty() {
            return Err(format!("{what} is static but lists no values"));
        }
        if said.is_some_and(|n| n != labels.len()) {
            return Err(format!(
                "{what} says {} breakpoints but lists {}",
                said.unwrap_or(0),
                labels.len()
            ));
        }
        let n = labels.len();
        return Ok((Axis::Labels(labels), n));
    }
    if kind == "x axis" || kind == "y axis" {
        let n = said.ok_or_else(|| format!("{what} does not say how many breakpoints it has"))?;
        let at = address(a, &what)?;
        let d = data(a, scalings, at, 1, n, &what)?;
        return Ok((Axis::Stored(d), n));
    }
    Err(format!(
        "{what} is of type \"{kind}\", which Icarus does not read"
    ))
}

fn scaling_of<'a>(
    t: &'a TableDef,
    scalings: &'a [(String, Attrs)],
    what: &str,
) -> Result<&'a Attrs, String> {
    if let Some(s) = &t.scaling {
        return Ok(s);
    }
    let name = t
        .get("scaling")
        .ok_or_else(|| format!("{what} has no scaling"))?;
    scalings
        .iter()
        .rev()
        .find(|(n, _)| n == name)
        .map(|(_, s)| s)
        .ok_or_else(|| {
            format!("the scaling \"{name}\" of {what} is in neither the definition nor its bases")
        })
}

/// The numbers of a table or axis `t` at `at`: its cell from the storage type and byte order (the table's own, else its
/// scaling's), its formula, units, decimals and limits from its scaling.
fn data(
    t: &TableDef,
    scalings: &[(String, Attrs)],
    at: u64,
    rows: usize,
    cols: usize,
    what: &str,
) -> Result<Data, String> {
    if t.scaling_count > 1 {
        return Err(format!(
            "{what} has {} scalings of its own, and which holds is not known",
            t.scaling_count
        ));
    }
    let s = scaling_of(t, scalings, what)?;
    let get = |k: &str| t.get(k).or(s.get(k).map(String::as_str));
    let storage = get("storagetype")
        .ok_or_else(|| format!("{what} does not say how its numbers are stored (no storagetype)"))?
        .trim()
        .to_ascii_lowercase();
    let (bits, signed, float) = match storage.as_str() {
        "int8" => (8, true, false),
        "uint8" => (8, false, false),
        "int16" => (16, true, false),
        "uint16" => (16, false, false),
        "int32" => (32, true, false),
        "uint32" => (32, false, false),
        "float" => (32, false, true),
        "bloblist" => {
            return Err(format!(
                "{what} is a list of named values (bloblist), which Icarus does not read"
            ))
        }
        other => {
            return Err(format!(
                "{what} is stored as \"{other}\", which Icarus does not read"
            ))
        }
    };
    let little_endian = match get("endian").map(|e| e.trim().to_ascii_lowercase()) {
        _ if bits == 8 => false,
        Some(e) if e == "big" => false,
        Some(e) if e == "little" => true,
        Some(e) => {
            return Err(format!(
                "the byte order of {what} (\"{e}\") is neither big nor little"
            ))
        }
        None => {
            return Err(format!(
                "{what} does not say its byte order (no endian), and nothing is guessed"
            ))
        }
    };
    let cell = Cell {
        bits,
        signed,
        little_endian,
        float,
    };
    let to_text = s
        .get("toexpr")
        .or(s.get("expression"))
        .ok_or_else(|| format!("the scaling of {what} has no expression"))?;
    let to = Expr::parse(to_text).map_err(|e| {
        format!(
            "the scaling expression of {what} (\"{to_text}\") is not a formula Icarus reads ({e})"
        )
    })?;
    if let Some(from_text) = s.get("frexpr").or(s.get("to_byte")) {
        let from = Expr::parse(from_text).map_err(|e| {
            format!(
                "the scaling expression of {what} back to the stored number (\"{from_text}\") is not a \
                 formula Icarus reads ({e})"
            )
        })?;
        agree(&to, &from, cell).map_err(|e| {
            format!("the scaling of {what}: {e} (\"{to_text}\" and \"{from_text}\")")
        })?;
    }
    let num = |k: &str| {
        s.get(k)
            .and_then(|v| v.trim().parse::<f64>().ok())
            .filter(|v| v.is_finite())
    };
    Ok(Data {
        address: at,
        cell,
        rows,
        cols,
        column_major: false,
        minor_stride_bits: 0,
        major_stride_bits: 0,
        math: to,
        vars: vec![],
        units: s
            .get("units")
            .map(|u| u.trim().to_string())
            .unwrap_or_default(),
        decimals: s.get("format").map_or(2, |f| decimals(f)),
        min: num("min"),
        max: num("max"),
    })
}

/// Whether the expression back to the stored number undoes the one to the real value, at stored numbers across the
/// cell's range: EcuFlash and RomRaider store a value through the second, Icarus by turning the first around, so where
/// they disagree a value would be stored differently.
fn agree(to: &Expr, from: &Expr, cell: Cell) -> Result<(), String> {
    let (lo, hi) = cell.range();
    let points: Vec<f64> = if cell.float {
        vec![-100.0, -1.0, 0.0, 0.5, 1.0, 2.0, 10.0, 1000.0]
    } else {
        [lo, lo + 1, 0, 1, 2, 10, 100, 255, 1000, hi - 1, hi]
            .into_iter()
            .filter(|r| (lo..=hi).contains(r))
            .map(|r| r as f64)
            .collect()
    };
    let mut compared = 0;
    for raw in points {
        let real = to.eval(raw);
        if !real.is_finite() {
            continue;
        }
        compared += 1;
        let back = from.eval(real);
        let close = (back - raw).abs() <= 1e-6 * raw.abs().max(1.0);
        if !close {
            return Err(format!(
                "the two expressions disagree: a stored {raw} reads as {real}, which goes back as {back}"
            ));
        }
    }
    if compared == 0 {
        return Err(
            "no stored number tried gives a real value, so the two expressions could not be compared".into(),
        );
    }
    Ok(())
}

/// The decimals a format shows: printf's ("%.2f", "%d") or a Java decimal format's ("0.00", "#").
fn decimals(f: &str) -> u8 {
    let f = f.trim();
    let n = if let Some(p) = f.find('%') {
        let spec = &f[p + 1..];
        match spec.find(['f', 'F', 'e', 'g']) {
            Some(end) => match spec[..end].split_once('.') {
                Some((_, prec)) => prec.parse::<usize>().unwrap_or(0),
                None => 6,
            },
            None => 0,
        }
    } else if let Some((_, frac)) = f.split_once('.') {
        frac.chars().take_while(|c| *c == '0' || *c == '#').count()
    } else {
        0
    };
    n.min(9) as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rom::Rom;
    use std::path::PathBuf;

    /// A base definition written for these tests in EcuFlash's layout: named scalings, and tables without addresses.
    const BASE: &str = r#"<!-- Written by hand for Icarus's tests -->
<rom>
  <romid>
    <xmlid>TESTBASE</xmlid>
    <make>Made-up</make>
  </romid>
  <scaling name="RPM" units="rpm" toexpr="x/4" frexpr="x*4" format="%.0f" min="0" max="8000" inc="50" storagetype="uint16" endian="big" />
  <scaling name="Load" units="%" toexpr="x/2" frexpr="x*2" format="%.1f" min="0" max="120" storagetype="uint8" />
  <scaling name="Timing" units="degrees" toexpr="x*.5" frexpr="x/.5" format="%.1f" min="-20" max="50" storagetype="int8" />
  <scaling name="Coolant" units="degC" toexpr="x-40" frexpr="x+40" format="%d" storagetype="uint8" />
  <scaling name="Fuel" units="ms" toexpr="x*0.01" frexpr="x/0.01" format="%.2f" storagetype="uint16" endian="little" />
  <scaling name="Odd" units="" toexpr="sqrt(x)" frexpr="x*x" format="%.1f" storagetype="uint8" />
  <scaling name="Sloppy" units="" toexpr="x*0.39" frexpr="x/0.4" format="%.1f" storagetype="uint8" />
  <scaling name="Wide" units="" toexpr="x" frexpr="x" format="%d" storagetype="uint16" />
  <table name="Rev Limit" category="Limits" type="1D" scaling="RPM" description="Fuel cut above this speed" />
  <table name="Warm-up Fuel" category="Fueling" type="2D" scaling="Fuel">
    <table name="Coolant Temperature" type="Y Axis" elements="3" scaling="Coolant" />
    <description>Extra fuel while cold</description>
  </table>
  <table name="Base Timing" category="Ignition" type="3D" scaling="Timing">
    <table name="Engine Load" type="X Axis" elements="3" scaling="Load" />
    <table name="Engine Speed" type="Y Axis" elements="2" scaling="RPM" />
  </table>
  <table name="Gear Trim" category="Fueling" type="2D" scaling="Load">
    <table name="Gear" type="Static Y Axis" elements="2"><data>1st</data><data>2nd</data></table>
  </table>
  <table name="Not In This ROM" type="1D" scaling="RPM" />
  <table name="Odd Formula" type="1D" scaling="Odd" />
  <table name="Sloppy Scaling" type="1D" scaling="Sloppy" />
  <table name="No Byte Order" type="1D" scaling="Wide" />
</rom>"#;

    /// The ROM, on the base: addresses, an axis by EcuFlash's short name and one by its own, and the romid.
    const CHILD: &str = r#"<!-- Written by hand for Icarus's tests -->
<rom>
  <romid>
    <xmlid>TESTROM1</xmlid>
    <internalidaddress>1f0</internalidaddress>
    <internalidstring>TESTROM1</internalidstring>
    <make>Made-up</make>
    <model>Test car</model>
    <year>99</year>
    <filesize>1kb</filesize>
  </romid>
  <include>TESTBASE</include>
  <table name="Rev Limit" address="10" />
  <table name="Warm-up Fuel" address="20">
    <table name="Y" address="30" />
  </table>
  <table name="Base Timing" address="40">
    <table name="X" address="50" />
    <table name="Engine Speed" address="0x54" />
  </table>
  <table name="Gear Trim" address="60" />
  <table name="Odd Formula" address="70" />
  <table name="Sloppy Scaling" address="71" />
  <table name="No Byte Order" address="72" />
</rom>"#;

    /// The same tables as a TunerPro definition, written for this test.
    const TWIN_XDF: &str = r#"<!-- Written by hand for Icarus's tests: the twin of CHILD on BASE -->
<XDFFORMAT version="1.70">
  <XDFHEADER>
    <deftitle>TESTROM1</deftitle>
    <BASEOFFSET offset="0" subtract="0" />
    <DEFAULTS datasizeinbits="8" sigdigits="2" outputtype="1" signed="0" lsbfirst="0" float="0" />
    <REGION type="0xFFFFFFFF" startaddress="0x0" size="0x400" name="Binary File" />
  </XDFHEADER>
  <XDFCONSTANT uniqueid="0x1">
    <title>Rev Limit</title>
    <EMBEDDEDDATA mmedtypeflags="0x00" mmedaddress="0x10" mmedelementsizebits="16" />
    <units>rpm</units>
    <decimalpl>0</decimalpl>
    <min>0</min>
    <max>8000</max>
    <MATH equation="X/4"><VAR id="X" /></MATH>
  </XDFCONSTANT>
  <XDFTABLE uniqueid="0x2">
    <title>Warm-up Fuel</title>
    <XDFAXIS id="x"><indexcount>1</indexcount></XDFAXIS>
    <XDFAXIS id="y">
      <EMBEDDEDDATA mmedaddress="0x30" mmedelementsizebits="8" mmedrowcount="3" />
      <indexcount>3</indexcount>
      <units>degC</units>
      <decimalpl>0</decimalpl>
      <MATH equation="X-40"><VAR id="X" /></MATH>
    </XDFAXIS>
    <XDFAXIS id="z">
      <EMBEDDEDDATA mmedtypeflags="0x02" mmedaddress="0x20" mmedelementsizebits="16" mmedrowcount="3" mmedcolcount="1" />
      <units>ms</units>
      <decimalpl>2</decimalpl>
      <MATH equation="X*0.01"><VAR id="X" /></MATH>
    </XDFAXIS>
  </XDFTABLE>
  <XDFTABLE uniqueid="0x3">
    <title>Base Timing</title>
    <XDFAXIS id="x">
      <EMBEDDEDDATA mmedaddress="0x50" mmedelementsizebits="8" mmedcolcount="3" />
      <indexcount>3</indexcount>
      <units>%</units>
      <decimalpl>1</decimalpl>
      <min>0</min>
      <max>120</max>
      <MATH equation="X/2"><VAR id="X" /></MATH>
    </XDFAXIS>
    <XDFAXIS id="y">
      <EMBEDDEDDATA mmedaddress="0x54" mmedelementsizebits="16" mmedcolcount="2" />
      <indexcount>2</indexcount>
      <units>rpm</units>
      <decimalpl>0</decimalpl>
      <min>0</min>
      <max>8000</max>
      <MATH equation="X/4"><VAR id="X" /></MATH>
    </XDFAXIS>
    <XDFAXIS id="z">
      <EMBEDDEDDATA mmedtypeflags="0x01" mmedaddress="0x40" mmedelementsizebits="8" mmedrowcount="2" mmedcolcount="3" />
      <units>degrees</units>
      <decimalpl>1</decimalpl>
      <min>-20</min>
      <max>50</max>
      <MATH equation="X*.5"><VAR id="X" /></MATH>
    </XDFAXIS>
  </XDFTABLE>
  <XDFTABLE uniqueid="0x4">
    <title>Gear Trim</title>
    <XDFAXIS id="x"><indexcount>1</indexcount></XDFAXIS>
    <XDFAXIS id="y"><indexcount>2</indexcount><LABEL index="0" value="1st" /><LABEL index="1" value="2nd" /></XDFAXIS>
    <XDFAXIS id="z">
      <EMBEDDEDDATA mmedaddress="0x60" mmedelementsizebits="8" mmedrowcount="2" mmedcolcount="1" />
      <units>%</units>
      <decimalpl>1</decimalpl>
      <min>0</min>
      <max>120</max>
      <MATH equation="X/2"><VAR id="X" /></MATH>
    </XDFAXIS>
  </XDFTABLE>
</XDFFORMAT>"#;

    /// A folder of the test's own, empty, in the temp folder.
    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("icarus-romxml-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn image() -> Rom {
        let mut img = vec![0u8; 0x400];
        img[0x10..0x12].copy_from_slice(&28000u16.to_be_bytes()); // 7000 rpm
        for (i, v) in [500u16, 300, 100].iter().enumerate() {
            img[0x20 + 2 * i..0x22 + 2 * i].copy_from_slice(&v.to_le_bytes()); // 5, 3, 1 ms
        }
        img[0x30..0x33].copy_from_slice(&[40, 80, 120]); // 0, 40, 80 degC
        img[0x40..0x46].copy_from_slice(&[10, 20, 30, 40, 50, 0xF0]); // a row per engine speed
        img[0x50..0x53].copy_from_slice(&[40, 100, 160]); // 20, 50, 80 %
        img[0x54..0x56].copy_from_slice(&3200u16.to_be_bytes()); // 800 rpm
        img[0x56..0x58].copy_from_slice(&16000u16.to_be_bytes()); // 4000 rpm
        img[0x60..0x62].copy_from_slice(&[100, 110]);
        Rom::new(img)
    }

    /// ICA-147's done: a ROM definition with a scaling, a 2D and a 3D table and an inherited base loads (by its path,
    /// the base found in the same folder by its romid), and its tables are the same as the same tables described in an
    /// XDF: the same layout and formulas, and the same values from the same image. What it cannot read is left out by
    /// name; the base's table this ROM does not place is counted, not listed.
    #[test]
    fn a_rom_definition_on_a_base_matches_its_xdf_twin() {
        let dir = folder("twin");
        // the base under another name: found by the romid of the folder's files
        std::fs::write(dir.join("bases.xml"), BASE).unwrap();
        std::fs::write(dir.join("TESTROM1.xml"), CHILD).unwrap();
        let l = load(&dir.join("TESTROM1.xml")).unwrap();
        assert_eq!(
            l.rom_id,
            RomId {
                xmlid: "TESTROM1".into(),
                internal_id_address: Some(0x1F0),
                internal_id_string: "TESTROM1".into(),
            }
        );
        assert_eq!(l.bases, ["TESTBASE"]);
        assert_eq!(l.unplaced, 1, "Not In This ROM");
        let skipped = &l.parsed.skipped;
        assert_eq!(skipped.len(), 3, "{skipped:?}");
        assert!(
            skipped[0].starts_with(
                "Odd Formula: the scaling expression of the table (\"sqrt(x)\") is not a formula"
            ),
            "{skipped:?}"
        );
        assert!(
            skipped[1].starts_with(
                "Sloppy Scaling: the scaling of the table: the two expressions disagree"
            ),
            "{skipped:?}"
        );
        assert!(
            skipped[2].starts_with("No Byte Order: the table does not say its byte order"),
            "{skipped:?}"
        );

        let def = &l.parsed.definition;
        assert_eq!(
            (def.title.as_str(), def.description.as_str(), def.image_size),
            ("TESTROM1", "Made-up, Test car, 99", Some(1024))
        );
        let twin = crate::xdf::parse(TWIN_XDF).unwrap().definition;
        let titles: Vec<&str> = def.elements.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(
            titles,
            ["Rev Limit", "Warm-up Fuel", "Base Timing", "Gear Trim"]
        );
        let rom = image();
        for e in &def.elements {
            let x = twin.element(&e.title).unwrap();
            assert_eq!(
                e.kind, x.kind,
                "{}: the same layout, formulas, units and limits",
                e.title
            );
            match (&e.kind, &x.kind) {
                (Kind::Table(a), Kind::Table(b)) => {
                    assert_eq!(def.table(&rom, a).unwrap(), twin.table(&rom, b).unwrap())
                }
                (Kind::Constant(a), Kind::Constant(b)) => {
                    assert_eq!(def.values(&rom, a).unwrap(), twin.values(&rom, b).unwrap())
                }
                _ => panic!(),
            }
        }
        let timing = def.element("Base Timing").unwrap();
        assert_eq!(timing.categories, ["Ignition"]);
        let Kind::Table(t) = &timing.kind else {
            panic!()
        };
        let v = def.table(&rom, t).unwrap();
        assert_eq!(v.x, ["20.0", "50.0", "80.0"]);
        assert_eq!(v.y, ["800", "4000"]);
        assert_eq!(v.z, [[5.0, 10.0, 15.0], [20.0, 25.0, -8.0]]);
        assert_eq!(
            def.element("Warm-up Fuel").unwrap().description,
            "Extra fuel while cold"
        );
        assert_eq!(
            def.element("Rev Limit").unwrap().description,
            "Fuel cut above this speed",
            "EcuFlash's description attribute"
        );

        // through def::load, as `icarus show`, `set` and the Maps page read it; a map's order of values is not yet
        // checked, so it is shown but not edited; a value is
        let p = crate::def::load(&dir.join("TESTROM1.xml")).unwrap();
        assert_eq!(p.definition, *def);
        let mut r = image();
        let err = def.set(&mut r, &t.z, 0, 0, 6.0).unwrap_err().to_string();
        assert!(
            err.contains("check ICA-147 is open") && err.contains("swapxy"),
            "{err}"
        );
        let Kind::Constant(rev) = &def.element("Rev Limit").unwrap().kind else {
            panic!()
        };
        assert_eq!(def.set(&mut r, rev, 0, 0, 7200.0).unwrap(), 7200.0);
        assert_eq!(&r.bytes()[0x10..0x12], &28800u16.to_be_bytes());

        // the base as XMLID.xml is found first; with swapxy the values are read a column at a time
        std::fs::write(
            dir.join("TESTBASE.xml"),
            BASE.replace("type=\"3D\"", "type=\"3D\" swapxy=\"true\""),
        )
        .unwrap();
        let l = load(&dir.join("TESTROM1.xml")).unwrap();
        let Kind::Table(t) = &l.parsed.definition.element("Base Timing").unwrap().kind else {
            panic!()
        };
        assert!(t.z.column_major);
        assert_eq!(
            l.parsed.definition.table(&rom, t).unwrap().z,
            [[5.0, 15.0, 25.0], [10.0, 20.0, -8.0]]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Bases that include each other, a base that is not there, and bases read with no folder to look in are refused
    /// with the reason; so are files past the bounds.
    #[test]
    fn loops_missing_bases_and_bounds_are_refused() {
        let dir = folder("refused");
        let rom = |id: &str, inc: &str| {
            format!("<rom><romid><xmlid>{id}</xmlid></romid><include>{inc}</include></rom>")
        };
        std::fs::write(dir.join("A.xml"), rom("A", "B")).unwrap();
        std::fs::write(dir.join("B.xml"), rom("B", "C")).unwrap();
        std::fs::write(dir.join("C.xml"), rom("C", "A")).unwrap();
        let err = load(&dir.join("A.xml")).unwrap_err().to_string();
        assert!(
            err.contains("include each other in a loop (A includes B includes C includes A)"),
            "{err}"
        );
        std::fs::write(dir.join("D.xml"), rom("D", "NOWHERE")).unwrap();
        let err = load(&dir.join("D.xml")).unwrap_err().to_string();
        assert!(
            err.starts_with("D includes NOWHERE, which is not in") && err.contains("NOWHERE.xml"),
            "{err}"
        );
        let err = crate::def::parse_any(CHILD.as_bytes())
            .unwrap_err()
            .to_string();
        assert!(err.contains("open the definition by its path"), "{err}");
        std::fs::write(dir.join("E.xml"), rom("E", "../E")).unwrap();
        assert!(load(&dir.join("E.xml"))
            .unwrap_err()
            .to_string()
            .contains("cannot be the name of a file"));

        // nesting past the bound
        let deep = format!(
            "<rom><romid><xmlid>Z</xmlid></romid>{}{}</rom>",
            "<table>".repeat(80),
            "</table>".repeat(80)
        );
        assert!(parse(&deep, None)
            .unwrap_err()
            .to_string()
            .contains("nested more than 64 deep"));
        // a file past the size bound is refused before it is read (a sparse file: no room taken)
        let big = dir.join("big.xml");
        std::fs::File::create(&big)
            .unwrap()
            .set_len(MAX_BYTES + 1)
            .unwrap();
        assert!(load(&big).unwrap_err().to_string().contains("more than"));
        std::fs::File::create(&big)
            .unwrap()
            .set_len(crate::def::MAX_BYTES + 1)
            .unwrap();
        assert!(crate::def::load(&big)
            .unwrap_err()
            .to_string()
            .contains("more than"));
        assert_eq!(
            crate::def::load(&dir).unwrap_err().to_string(),
            "not a regular file"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// RomRaider's layout, written for this test: one file of `<roms>`, a base and a ROM built on it (`base=`), each
    /// table with its own `<scaling>`, the storage type and byte order on the table, `sizex` / `sizey`, axes matched by
    /// type, and a switch (not read).
    #[test]
    fn a_romraider_file_reads_with_its_base() {
        let text = r##"<!-- Written by hand for Icarus's tests -->
<roms>
  <rom>
    <romid><xmlid>RRBASE</xmlid><filesize>1kb</filesize></romid>
    <table type="3D" name="Base Timing" category="Ignition" storagetype="int8" endian="big" sizex="3" sizey="2">
      <scaling units="degrees" expression="x*.5" to_byte="x/.5" format="0.0" fineincrement=".5" coarseincrement="1" />
      <table type="X Axis" name="Engine Load" storagetype="uint8">
        <scaling units="%" expression="x/2" to_byte="x*2" format="0.0" />
      </table>
      <table type="Y Axis" name="Engine Speed" storagetype="uint16" endian="big">
        <scaling units="rpm" expression="x/4" to_byte="x*4" format="#" />
      </table>
    </table>
    <table type="Switch" name="Fan Override" category="Cooling">
      <state name="on" data="01" /><state name="off" data="00" />
    </table>
  </rom>
  <rom base="RRBASE">
    <romid><xmlid>RRROM1</xmlid><internalidaddress>0x1f0</internalidaddress><internalidstring>RRROM1</internalidstring></romid>
    <table name="Base Timing" storageaddress="0x40">
      <table type="X Axis" storageaddress="0x50" />
      <table type="Y Axis" storageaddress="0x54" />
    </table>
    <table name="Fan Override" storageaddress="0x80" />
  </rom>
</roms>"##;
        let l = parse(text, None).unwrap();
        assert_eq!(l.rom_id.xmlid, "RRROM1");
        assert_eq!(l.rom_id.internal_id_address, Some(0x1F0));
        assert_eq!(l.bases, ["RRBASE"]);
        assert_eq!(l.parsed.skipped.len(), 1);
        assert!(l.parsed.skipped[0].starts_with("Fan Override: a switch"));
        let def = &l.parsed.definition;
        assert_eq!(def.image_size, Some(1024));
        let Kind::Table(t) = &def.element("Base Timing").unwrap().kind else {
            panic!()
        };
        let v = def.table(&image(), t).unwrap();
        assert_eq!(v.x, ["20.0", "50.0", "80.0"]);
        assert_eq!(v.y, ["800", "4000"]);
        assert_eq!(v.z, [[5.0, 10.0, 15.0], [20.0, 25.0, -8.0]]);

        // a file of several ROMs: which one is meant is not guessed
        let two = text.replace(
            "</roms>",
            "<rom base=\"RRBASE\"><romid><xmlid>RRROM2</xmlid></romid></rom></roms>",
        );
        let err = parse(&two, None).unwrap_err().to_string();
        assert!(err.contains("describes 2 ROMs (RRROM1, RRROM2)"), "{err}");
    }

    #[test]
    fn formats_give_decimals_and_sizes_read() {
        for (f, n) in [
            ("%.2f", 2),
            ("%0.3f", 3),
            ("%d", 0),
            ("%f", 6),
            ("0.00", 2),
            ("#", 0),
            ("#.0##", 3),
            ("", 0),
        ] {
            assert_eq!(decimals(f), n, "{f}");
        }
        assert_eq!(file_size("512kb"), Some(512 << 10));
        assert_eq!(file_size("1MB"), Some(1 << 20));
        assert_eq!(file_size("4096"), Some(4096));
        assert_eq!(
            root_name("<?xml version=\"1.0\"?>\n<!-- x -->\n<roms>"),
            Some("roms")
        );
        assert_eq!(root_name("<XDFFORMAT version=\"1.70\">"), Some("XDFFORMAT"));
    }

    /// A ROM of one value table at `address`, on the bases `incs` (each written as an include, repeats kept).
    fn layer(id: &str, incs: &[String], table: &str, address: u32) -> String {
        let incs: String = incs
            .iter()
            .map(|i| format!("<include>{i}</include>"))
            .collect();
        format!(
            "<rom><romid><xmlid>{id}</xmlid></romid>{incs}\
             <scaling name=\"S\" toexpr=\"x\" frexpr=\"x\" format=\"%d\" storagetype=\"uint8\" />\
             <table name=\"{table}\" type=\"1D\" scaling=\"S\" address=\"{address:x}\" /></rom>"
        )
    }

    /// ICA-147's review: a base is read and merged once however often it is included. Ten layers each including the
    /// next four times (4^10 merges before), a lattice of four ROMs a layer each including all four of the next, and a
    /// diamond load at once; more bases than `MAX_BASES` are refused.
    #[test]
    fn repeated_includes_and_diamonds_are_merged_once() {
        let dir = folder("wide");
        for i in 0..=10 {
            let incs = if i < 10 {
                vec![format!("L{}", i + 1); 4]
            } else {
                vec![]
            };
            std::fs::write(
                dir.join(format!("L{i}.xml")),
                layer(&format!("L{i}"), &incs, &format!("T{i}"), i),
            )
            .unwrap();
        }
        let started = std::time::Instant::now();
        let l = load(&dir.join("L0.xml")).unwrap();
        assert_eq!(l.parsed.definition.elements.len(), 11);
        assert_eq!(l.bases.len(), 10);
        assert_eq!(l.files.len(), 10, "each base file once: {:?}", l.files);

        // a lattice in its own folder: layer i's four ROMs each include all four of layer i + 1
        let lattice = folder("lattice");
        for i in 0..8 {
            for k in 0..4 {
                let incs: Vec<String> = if i < 7 {
                    (0..4).map(|n| format!("M{}_{n}", i + 1)).collect()
                } else {
                    vec![]
                };
                let id = format!("M{i}_{k}");
                std::fs::write(
                    lattice.join(format!("{id}.xml")),
                    layer(&id, &incs, &id, i * 4 + k),
                )
                .unwrap();
            }
        }
        let l = load(&lattice.join("M0_0.xml")).unwrap();
        assert_eq!(l.parsed.definition.elements.len(), 1 + 7 * 4);

        // a diamond: TOP on A and B, both on C (found by its romid, under another name)
        let diamond = folder("diamond");
        let w = |name: &str, text: String| std::fs::write(diamond.join(name), text).unwrap();
        w("c-base.xml", layer("C", &[], "Shared", 1));
        w("A.xml", layer("A", &["C".into()], "FromA", 2));
        w("B.xml", layer("B", &["C".into(), "C".into()], "FromB", 3));
        w(
            "TOP.xml",
            layer("TOP", &["A".into(), "B".into(), "A".into()], "Own", 4),
        );
        let l = load(&diamond.join("TOP.xml")).unwrap();
        assert_eq!(l.bases, ["C", "A", "B"]);
        let titles: Vec<&str> = l
            .parsed
            .definition
            .elements
            .iter()
            .map(|e| e.title.as_str())
            .collect();
        assert_eq!(titles, ["Shared", "FromA", "FromB", "Own"]);
        let mut files: Vec<String> = l
            .files
            .iter()
            .map(|f| f.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        files.sort();
        assert_eq!(files, ["A.xml", "B.xml", "c-base.xml"]);
        assert!(started.elapsed() < std::time::Duration::from_secs(5));

        // more bases than the bound
        let many = folder("many");
        let names: Vec<String> = (0..MAX_BASES + 4).map(|i| format!("B{i}")).collect();
        for (i, n) in names.iter().enumerate() {
            std::fs::write(many.join(format!("{n}.xml")), layer(n, &[], n, i as u32)).unwrap();
        }
        std::fs::write(many.join("TOP.xml"), layer("TOP", &names, "Own", 0)).unwrap();
        let err = load(&many.join("TOP.xml")).unwrap_err().to_string();
        assert!(err.contains("built from more than 256 bases"), "{err}");
        for d in [dir, lattice, diamond, many] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// ICA-147's review: what the format does not confirm is refused, not guessed. A nonzero RomRaider `ramoffset`
    /// refuses the definition, its own or a base's; a table with flipx or flipy, one its ROM describes twice, one with
    /// two scalings of its own, an axis whose count disagrees with the table's size, scaling expressions no stored
    /// number could compare, and a count past any image each leave that table out by name.
    #[test]
    fn what_the_format_does_not_confirm_is_refused() {
        let rr = |romid_extra: &str, tables: &str| {
            format!(
                r#"<roms><rom><romid><xmlid>RR1</xmlid>{romid_extra}</romid>
                <table type="1D" name="Fine" storagetype="uint8" storageaddress="0x10">
                  <scaling units="" expression="x" to_byte="x" format="0" />
                </table>{tables}</rom></roms>"#
            )
        };
        let err = parse(&rr("<ramoffset>FF0000</ramoffset>", ""), None)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("RR1 has a ramoffset of 0xFF0000") && err.contains("does not read yet"),
            "{err}"
        );
        assert!(parse(&rr("<ramoffset>0</ramoffset>", ""), None).is_ok());

        let tables = r#"
          <table type="2D" name="Flipped" storagetype="uint8" storageaddress="0x20" sizey="2">
            <scaling units="" expression="x" to_byte="x" format="0" />
            <table type="Y Axis" name="Load" storagetype="uint8" storageaddress="0x30" flipy="true">
              <scaling units="" expression="x" to_byte="x" format="0" />
            </table>
          </table>
          <table type="2D" name="Not flipped" storagetype="uint8" storageaddress="0x20" sizey="2" flipx="false">
            <scaling units="" expression="x" to_byte="x" format="0" />
            <table type="Y Axis" name="Load" storagetype="uint8" storageaddress="0x30">
              <scaling units="" expression="x" to_byte="x" format="0" />
            </table>
          </table>
          <table type="1D" name="Twice" storagetype="uint8" storageaddress="0x40">
            <scaling units="" expression="x" to_byte="x" format="0" />
          </table>
          <table type="1D" name="Twice" storagetype="uint16" endian="big" storageaddress="0x41">
            <scaling units="" expression="x" to_byte="x" format="0" />
          </table>
          <table type="1D" name="Two scalings" storagetype="uint8" storageaddress="0x50">
            <scaling units="a" expression="x" to_byte="x" format="0" />
            <scaling units="b" expression="x*2" to_byte="x/2" format="0" />
          </table>
          <table type="2D" name="Sizes disagree" storagetype="uint8" storageaddress="0x60" sizey="3">
            <scaling units="" expression="x" to_byte="x" format="0" />
            <table type="Y Axis" name="Load" storagetype="uint8" storageaddress="0x70" elements="4">
              <scaling units="" expression="x" to_byte="x" format="0" />
            </table>
          </table>
          <table type="1D" name="Nothing compared" storagetype="uint8" storageaddress="0x80">
            <scaling units="" expression="1/(x-x)" to_byte="x" format="0" />
          </table>
          <table type="2D" name="Huge" storagetype="uint8" storageaddress="0x90" sizey="1000000000000">
            <scaling units="" expression="x" to_byte="x" format="0" />
          </table>"#;
        let l = parse(&rr("", tables), None).unwrap();
        let titles: Vec<&str> = l
            .parsed
            .definition
            .elements
            .iter()
            .map(|e| e.title.as_str())
            .collect();
        assert_eq!(titles, ["Fine", "Not flipped"]);
        let why = |t: &str| {
            l.parsed
                .skipped
                .iter()
                .find(|s| s.starts_with(&format!("{t}: ")))
                .cloned()
                .unwrap_or_else(|| panic!("{t}: {:?}", l.parsed.skipped))
        };
        assert!(why("Flipped").contains("carries flipy=\"true\""));
        assert!(why("Twice").contains("RR1 describes it twice"));
        assert!(why("Two scalings").contains("has 2 scalings of its own"));
        assert!(why("Sizes disagree").contains("says 4 breakpoints and the table's sizey 3"));
        assert!(why("Nothing compared").contains("could not be compared"));
        assert!(why("Huge").contains("more than any image"));
        assert_eq!(l.parsed.skipped.len(), 6, "{:?}", l.parsed.skipped);

        // a base with a nonzero ramoffset refuses the definition built on it, with the reason
        let dir = folder("ramoffset");
        std::fs::write(
            dir.join("BASE.xml"),
            "<rom><romid><xmlid>BASE</xmlid><ramoffset>10</ramoffset></romid></rom>",
        )
        .unwrap();
        std::fs::write(
            dir.join("ROM.xml"),
            "<rom><romid><xmlid>ROM</xmlid></romid><include>BASE</include></rom>",
        )
        .unwrap();
        let err = load(&dir.join("ROM.xml")).unwrap_err().to_string();
        assert!(
            err.contains("ROM includes BASE, which does not read")
                && err.contains("ramoffset of 0x10"),
            "{err}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
