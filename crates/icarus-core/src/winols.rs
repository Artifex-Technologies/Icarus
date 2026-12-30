//! WinOLS map descriptions in the two forms its maker documents as text: a script (`begin_insert_map`,
//! `set_map_property "NAME" "VALUE"`) and the map list it exports as CSV or JSON (Project, Export CSV/JSON map list),
//! which carries the same properties by column. Written from EVC's WinOLS manual (docs/REFERENCES.md), sections 4.12.6
//! and 14.1.4.
//!
//! What is read of each map: `Name`, `IdName`, `Typ` (`eEinzel`, `eEindim`, `eZweidim`), `FolderName`, `Kommentar`,
//! `DataOrg` (`eByte`, `eLoHi`, `eHiLo`, `eLoHiLoHi`, `eHiLoHiLo`, `eFloatLoHi`, `eFloatHiLo`), `bVorzeichen`,
//! `bOriginal`, `Spalten`, `Zeilen`, `Nachkommastellen`, `SkipBytes`, and of its values (`Feldwerte.`) and axes
//! (`StuetzX.`, `StuetzY.`) the unit, factor, offset and address. A value is stored number x factor + offset. The names
//! are the manual's own; the English ones an exported list may carry (`Fieldvalues.StartAddr`, `AxisX.DataAddr`) are
//! taken as the same.
//!
//! **Nothing is guessed.** A map with a property whose meaning the manual does not settle is left out by name with the
//! reason: a reciprocal, an inverted map (`eZweiInv`), a mirrored, additive or subtractive axis, bytes skipped after a
//! line, and a script whose addresses move with what a search finds. The manual says neither the order of a map's
//! values nor shows an exported list, so what is read is shown but not edited until I compared one with WinOLS
//! (`Unchecked::WinOls`).
//!
//! The binary map pack (`.kp`) and DAMOS files (`.dam`) have no public description, so they are not read: WinOLS itself
//! exports either as a map list.

use crate::def::{Axis, Data, DefError, Definition, Element, Kind, Parsed, Table, Unchecked};
use crate::expr::Expr;
use crate::rom::Cell;
use std::collections::BTreeMap;

/// The most columns or rows a map may have.
const MOST: usize = 4096;

/// One map's properties by name, the manual's names.
type Props = BTreeMap<String, String>;

pub fn looks_like(t: &str) -> bool {
    is_script(t) || t.starts_with(['[', '{']) || header(t).is_some()
}

fn is_script(t: &str) -> bool {
    t.lines()
        .any(|l| l.trim_start().starts_with("begin_insert_map"))
}

/// A property's name as the manual writes it, from that or from its English form.
fn known(name: &str) -> String {
    let name = name.trim();
    let (part, field) = match name.split_once('.') {
        Some((p, f)) => (
            match p {
                "Fieldvalues" | "FieldValues" => "Feldwerte.",
                "AxisX" => "StuetzX.",
                "AxisY" => "StuetzY.",
                "Feldwerte" => "Feldwerte.",
                "StuetzX" => "StuetzX.",
                "StuetzY" => "StuetzY.",
                _ => return name.to_string(),
            },
            f,
        ),
        None => ("", name),
    };
    let field = match field {
        "Type" => "Typ",
        "Columns" => "Spalten",
        "Rows" => "Zeilen",
        "Comment" => "Kommentar",
        "Precision" => "Nachkommastellen",
        "Unit" => "Einheit",
        "Factor" => "Faktor",
        "bReciprocal" => "bKehrwert",
        "bSigned" => "bVorzeichen",
        "bBackwards" => "bRueckwaerts",
        f => f,
    };
    format!("{part}{field}")
}

/// The separator of a CSV map list, when its first line is one's header.
fn header(t: &str) -> Option<char> {
    let first = t.lines().next()?;
    [';', '\t', ','].into_iter().find(|&sep| {
        let names: Vec<String> = first
            .split(sep)
            .map(|n| known(n.trim().trim_matches('"')))
            .collect();
        ["Name", "DataOrg", "Feldwerte.StartAddr"]
            .iter()
            .all(|w| names.iter().any(|n| n == w))
    })
}

/// The rows of a CSV text: fields in double quotes may hold the separator, line ends and doubled quotes.
fn rows(t: &str, sep: char) -> Result<Vec<Vec<String>>, DefError> {
    let mut out = vec![];
    let (mut row, mut field, mut quoted) = (vec![], String::new(), false);
    let mut chars = t.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                field.push('"');
            }
            '"' if quoted => quoted = false,
            '"' if field.is_empty() => quoted = true,
            c if quoted => field.push(c),
            c if c == sep => row.push(std::mem::take(&mut field)),
            '\r' => {}
            '\n' => {
                row.push(std::mem::take(&mut field));
                out.push(std::mem::take(&mut row));
            }
            c => field.push(c),
        }
    }
    if quoted {
        return Err(DefError::Bad(
            "the map list ends inside a quoted field: the file is cut short".into(),
        ));
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        out.push(row);
    }
    out.retain(|r| r.iter().any(|f| !f.trim().is_empty()));
    Ok(out)
}

fn from_csv(t: &str, sep: char) -> Result<Vec<Result<Props, String>>, DefError> {
    let all = rows(t, sep)?;
    let names: Vec<String> = all[0].iter().map(|n| known(n)).collect();
    for (i, n) in names.iter().enumerate() {
        if !n.is_empty() && names[..i].contains(n) {
            return Err(DefError::Bad(format!(
                "the map list has two columns \"{n}\", and which holds is not known"
            )));
        }
    }
    Ok(all[1..]
        .iter()
        .enumerate()
        .map(|(i, r)| {
            // a row cut short, or shifted by a stray separator, would put values under the wrong names
            if r.len() != names.len() {
                return Err(format!(
                    "map {} of the list: {} fields under {} columns",
                    i + 1,
                    r.len(),
                    names.len()
                ));
            }
            Ok(names.iter().cloned().zip(r.iter().cloned()).collect())
        })
        .collect())
}

fn flatten(prefix: &str, v: &serde_json::Value, out: &mut Props) {
    use serde_json::Value as V;
    let text = match v {
        V::Object(o) => {
            for (k, v) in o {
                let name = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                flatten(&name, v, out);
            }
            return;
        }
        V::Null | V::Array(_) => return,
        V::Bool(b) => if *b { "1" } else { "0" }.to_string(),
        V::String(s) => s.clone(),
        V::Number(n) => n.to_string(),
    };
    out.insert(known(prefix), text);
}

fn from_json(t: &str) -> Result<Vec<Result<Props, String>>, DefError> {
    let v: serde_json::Value = serde_json::from_str(t)
        .map_err(|e| DefError::Bad(format!("the map list does not read as JSON: {e}")))?;
    let lists: Vec<&Vec<serde_json::Value>> = match &v {
        serde_json::Value::Array(a) => vec![a],
        serde_json::Value::Object(o) => o.values().filter_map(|v| v.as_array()).collect(),
        _ => vec![],
    };
    let [list] = lists.as_slice() else {
        return Err(DefError::Bad(
            "this JSON file is not a WinOLS map list (one list of maps)".into(),
        ));
    };
    let maps: Vec<Props> = list
        .iter()
        .map(|m| {
            let mut p = Props::new();
            flatten("", m, &mut p);
            p
        })
        .collect();
    if !maps.iter().any(|m| m.contains_key("Feldwerte.StartAddr")) {
        return Err(DefError::Bad(
            "this JSON file is not a WinOLS map list: no map in it has a start address (Fieldvalues.StartAddr)".into(),
        ));
    }
    Ok(maps.into_iter().map(Ok).collect())
}

/// The text between a line's first quote and its last (a value may hold quotes; what follows is a comment).
fn quoted(s: &str) -> Option<&str> {
    let (a, b) = (s.find('"')?, s.rfind('"')?);
    (b > a).then(|| &s[a + 1..b])
}

fn from_script(t: &str) -> Result<Vec<Result<Props, String>>, DefError> {
    let mut out = vec![];
    // the groups whose search may find its bytes somewhere else than at the address it names
    let mut moving: Vec<String> = vec![];
    let mut open: Option<(String, Props)> = None;
    for line in t.lines().map(str::trim) {
        let mut words = line.split_whitespace();
        match words.next() {
            Some("search") => {
                // search GROUP DATAORG ADDRESS DEVIATION TOLERANCE "BYTES"
                let w: Vec<&str> = words.take(4).collect();
                if let [group, _, _, deviation] = w[..] {
                    if whole(deviation) != Some(0) {
                        moving.push(group.to_string());
                    }
                }
            }
            Some(w) if w.starts_with("search_by") => {
                moving.extend(words.next().map(str::to_string));
            }
            Some("begin_insert_map") => {
                if open.is_some() {
                    return Err(DefError::Bad(
                        "the script begins a map inside another".into(),
                    ));
                }
                open = Some((words.next().unwrap_or("").to_string(), Props::new()));
            }
            Some("end_insert_map") => {
                let (group, p) = open.take().ok_or_else(|| {
                    DefError::Bad("the script ends a map it did not begin".into())
                })?;
                out.push(if moving.contains(&group) {
                    Err(format!(
                        "{}: its address moves with what the script's search finds",
                        title(&p)
                    ))
                } else {
                    Ok(p)
                });
            }
            Some("set_map_property") => {
                let Some((_, p)) = &mut open else { continue };
                let rest = line["set_map_property".len()..].trim_start();
                let named = rest
                    .strip_prefix('"')
                    .and_then(|r| r.split_once('"'))
                    .and_then(|(k, v)| Some((k, quoted(v)?)));
                let Some((k, v)) = named else {
                    return Err(DefError::Bad(format!(
                        "a line of the script does not read: {}",
                        line.chars().take(80).collect::<String>()
                    )));
                };
                p.insert(known(k), v.to_string());
            }
            _ => {}
        }
    }
    if open.is_some() {
        return Err(DefError::Bad(
            "the script ends inside a map: the file is cut short".into(),
        ));
    }
    Ok(out)
}

/// A whole number, decimal or 0x hex.
fn whole(s: &str) -> Option<u64> {
    let s = s.trim();
    match s.strip_prefix("0x").or(s.strip_prefix("0X")) {
        Some(h) => u64::from_str_radix(h, 16).ok(),
        None => s.parse().ok(),
    }
}

/// A number with a decimal point or, as WinOLS writes it on a German computer, a decimal comma.
fn real(s: &str) -> Option<f64> {
    let s = s.trim();
    let s = match s.matches(',').count() {
        1 if !s.contains('.') => s.replace(',', "."),
        _ => s.to_string(),
    };
    s.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn title(p: &Props) -> String {
    let get = |k: &str| {
        p.get(k)
            .map(|s| s.trim())
            .filter(|s| !matches!(*s, "" | "-"))
    };
    get("Name")
        .or(get("IdName"))
        .unwrap_or("a map with no name")
        .to_string()
}

/// One map's properties, each asked for by name.
struct Map<'a>(&'a Props);

impl Map<'_> {
    fn text(&self, k: &str) -> Option<&str> {
        self.0
            .get(k)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty() && *s != "-")
    }

    fn need(&self, k: &str) -> Result<&str, String> {
        self.text(k).ok_or_else(|| format!("no {k}"))
    }

    fn int(&self, k: &str) -> Result<u64, String> {
        let s = self.need(k)?;
        whole(s).ok_or_else(|| format!("{k} \"{s}\" is not a whole number"))
    }

    fn int_or(&self, k: &str, or: u64) -> Result<u64, String> {
        self.text(k).map_or(Ok(or), |_| self.int(k))
    }

    fn real_or(&self, k: &str, or: f64) -> Result<f64, String> {
        self.text(k).map_or(Ok(or), |s| {
            real(s).ok_or_else(|| format!("{k} \"{s}\" is not a number"))
        })
    }

    fn on(&self, k: &str) -> Result<bool, String> {
        match self.text(k).map(str::to_ascii_lowercase).as_deref() {
            None | Some("0" | "false") => Ok(false),
            Some("1" | "true") => Ok(true),
            Some(s) => Err(format!("{k} \"{s}\" is neither 0 nor 1")),
        }
    }

    /// `rows` x `cols` stored numbers. `part`: "Feldwerte.", "StuetzX." or "StuetzY."; `own`: where its layout is
    /// written (a map's is beside its name, an axis's under its part).
    fn data(
        &self,
        part: &str,
        own: &str,
        at: &str,
        rows: usize,
        cols: usize,
    ) -> Result<Data, String> {
        let k = |f: &str| format!("{part}{f}");
        let o = |f: &str| format!("{own}{f}");
        let (bits, little_endian, float) = match self.need(&o("DataOrg"))? {
            "eByte" => (8, false, false),
            "eLoHi" => (16, true, false),
            "eHiLo" => (16, false, false),
            "eLoHiLoHi" => (32, true, false),
            "eHiLoHiLo" => (32, false, false),
            "eFloatLoHi" => (32, true, true),
            "eFloatHiLo" => (32, false, true),
            other => {
                return Err(format!(
                    "{} \"{other}\" is not one Icarus reads",
                    o("DataOrg")
                ))
            }
        };
        if self.on(&o("bKehrwert"))? {
            return Err(
                "its values are a reciprocal, whose formula the manual does not give".into(),
            );
        }
        if self.real_or(&k("PreOffset"), 0.0)? != 0.0 {
            return Err(format!(
                "{} is set, which only a reciprocal uses",
                k("PreOffset")
            ));
        }
        let (factor, offset) = (
            self.real_or(&k("Faktor"), 1.0)?,
            self.real_or(&k("Offset"), 0.0)?,
        );
        if factor == 0.0 {
            return Err(format!("{} is 0", k("Faktor")));
        }
        let math = if self.on(&o("bOriginal"))? || (factor, offset) == (1.0, 0.0) {
            Expr::identity()
        } else {
            Expr::parse(&format!("X * {factor} + ({offset})")).map_err(|e| e.to_string())?
        };
        let skip = self.int_or(&o("SkipBytes"), 0)?;
        if skip > 1024 {
            return Err(format!("{} {skip} is more than a map has", o("SkipBytes")));
        }
        Ok(Data {
            address: self.int(&k(at))?,
            cell: Cell {
                bits,
                signed: float || self.on(&o("bVorzeichen"))?,
                little_endian,
                float,
            },
            rows,
            cols,
            column_major: false,
            minor_stride_bits: if skip == 0 {
                0
            } else {
                bits as i64 + skip as i64 * 8
            },
            major_stride_bits: 0,
            math,
            vars: vec![],
            units: self.text(&k("Einheit")).unwrap_or("").to_string(),
            decimals: self.int_or(&o("Nachkommastellen"), 0)?.min(9) as u8,
            min: None,
            max: None,
        })
    }

    fn axis(&self, part: &str, n: usize) -> Result<Axis, String> {
        let k = |f: &str| format!("{part}{f}");
        if n == 1 {
            return Ok(Axis::Index(1));
        }
        match self.text(&k("DataSrc")) {
            None | Some("eDataSrcNone") => return Ok(Axis::Index(n)),
            Some("eRom") => {}
            Some("eUserdef") if self.text(&k("DataOrg")) == Some("eUserdefString") => {
                let labels = (0..n)
                    .map(|i| self.0.get(&k(&i.to_string())).cloned())
                    .collect::<Option<Vec<_>>>();
                return labels
                    .map(Axis::Labels)
                    .ok_or_else(|| format!("{part} does not name all {n} of its positions"));
            }
            Some(other) => {
                return Err(format!(
                    "{} \"{other}\" is not one Icarus reads",
                    k("DataSrc")
                ))
            }
        }
        if self.on(&k("bRueckwaerts"))? {
            return Err(format!("{part} is mirrored"));
        }
        let d = self.data(part, part, "DataAddr", 1, n)?;
        Ok(Axis::Stored(d))
    }

    fn kind(&self) -> Result<Kind, String> {
        let kind = self.need("Typ")?;
        if !matches!(kind, "eEinzel" | "eEindim" | "eZweidim") {
            return Err(format!("its type \"{kind}\" is not one Icarus reads"));
        }
        let size = |k: &str| match self.int(k)? {
            n @ 1..=4096 => Ok(n as usize),
            n => Err(format!("{k} is {n}, not 1 to {MOST}")),
        };
        let (cols, rows) = match kind {
            "eEinzel" => (1, 1),
            _ => (size("Spalten")?, size("Zeilen")?),
        };
        if self.int_or("LineSkipBytes", 0)? != 0 {
            return Err(
                "it skips bytes after each line, which the manual does not describe".into(),
            );
        }
        let z = self.data("Feldwerte.", "", "StartAddr", rows, cols)?;
        if (rows, cols) == (1, 1) {
            return Ok(Kind::Constant(z));
        }
        Ok(Kind::Table(Table {
            x: self.axis("StuetzX.", cols)?,
            y: self.axis("StuetzY.", rows)?,
            z,
        }))
    }

    fn element(&self) -> Result<Element, String> {
        let name = title(self.0);
        let kind = self.kind().map_err(|e| format!("{name}: {e}"))?;
        let id = self.text("IdName").filter(|i| *i != name);
        Ok(Element {
            id: None,
            description: [self.text("Kommentar"), id]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("\n"),
            title: name,
            categories: self
                .text("FolderName")
                .map(str::to_string)
                .into_iter()
                .collect(),
            kind,
            rests_on: vec![Unchecked::WinOls],
        })
    }
}

/// Reads a WinOLS script or an exported map list.
pub fn parse(t: &str) -> Result<Parsed, DefError> {
    let maps = if is_script(t) {
        from_script(t)?
    } else if let Some(sep) = header(t) {
        from_csv(t, sep)?
    } else {
        from_json(t)?
    };
    let mut definition = Definition {
        title: "WinOLS map list".into(),
        ..Default::default()
    };
    let mut skipped = vec![];
    for m in maps {
        match m.and_then(|p| Map(&p).element()) {
            Ok(e) => definition.elements.push(e),
            Err(why) => skipped.push(why),
        }
    }
    if definition.elements.is_empty() {
        return Err(DefError::Bad(match skipped.first() {
            Some(s) => format!(
                "none of the {} maps of this WinOLS file can be read (first: {s})",
                skipped.len()
            ),
            None => "this WinOLS file has no maps".into(),
        }));
    }
    Ok(Parsed {
        definition,
        skipped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::def::parse_any;

    /// A made-up script of a 3 x 2 map with a stored column axis and named rows.
    const SCRIPT: &str = r#"// This is a WinOLS Script
requires_winols "1.505"
begin_executable
search KF00 eByte 0x00000 0 0% "?"
begin_insert_map KF00
set_map_property "Name" "Made-up "main" map"
set_map_property "IdName" "KFTEST"
set_map_property "Typ" "eZweidim"
set_map_property "FolderName" "My maps"
set_map_property "DataOrg" "eHiLo"
set_map_property "bKehrwert" "0"  // reciprocal
set_map_property "bVorzeichen" "1"  // sign
set_map_property "Spalten" "3"  // columns
set_map_property "Zeilen" "2"  // rows
set_map_property "Nachkommastellen" "1"
set_map_property "Kommentar" "My comment"  // comment
set_map_property "Feldwerte.Einheit" "deg"
set_map_property "Feldwerte.Faktor" "0,500000"
set_map_property "Feldwerte.Offset" "-10,000000"
set_map_property "Feldwerte.StartAddr" "16"
set_map_property "StuetzX.Einheit" "rpm"
set_map_property "StuetzX.Faktor" "40,000000"
set_map_property "StuetzX.DataSrc" "eRom"
set_map_property "StuetzX.DataAddr" "0x4"
set_map_property "StuetzX.DataOrg" "eByte"
set_map_property "StuetzX.SkipBytes" "1"
set_map_property "StuetzY.DataSrc" "eUserdef"
set_map_property "StuetzY.DataOrg" "eUserdefString"
set_map_property "StuetzY.0" "cold"
set_map_property "StuetzY.1" "warm"
end_insert_map
end_executable
"#;

    /// Its image: breakpoints 25, 50, 75 (every other byte from 4), values 0..5 as signed 16-bit from 16.
    fn image() -> Vec<u8> {
        let mut b = vec![0u8; 32];
        (b[4], b[6], b[8]) = (25, 50, 75);
        for (i, v) in [0i16, 20, 40, -20, 100, 200].into_iter().enumerate() {
            b[16 + i * 2..18 + i * 2].copy_from_slice(&v.to_be_bytes());
        }
        b
    }

    fn only(p: &Parsed) -> &Element {
        assert_eq!((p.definition.elements.len(), &p.skipped), (1, &vec![]));
        &p.definition.elements[0]
    }

    /// The script's map reads with its scaling, axis and names; the same map as a CSV list with English names and as
    /// JSON is the same element.
    #[test]
    fn a_map_reads_the_same_in_every_form() {
        let p = parse_any(SCRIPT.as_bytes()).unwrap();
        let e = only(&p);
        assert_eq!(e.title, "Made-up \"main\" map");
        assert_eq!(e.description, "My comment\nKFTEST");
        assert_eq!(e.categories, ["My maps"]);
        assert_eq!(e.rests_on, [Unchecked::WinOls]);
        let Kind::Table(t) = &e.kind else { panic!() };
        assert_eq!(t.y, Axis::Labels(vec!["cold".into(), "warm".into()]));
        let img = image();
        assert_eq!(numbers(&t.z, &img), [-10.0, 0.0, 10.0, -20.0, 40.0, 90.0]);
        let Axis::Stored(x) = &t.x else { panic!() };
        assert_eq!(numbers(x, &img), [1000.0, 2000.0, 3000.0]);
        assert_eq!((x.units.as_str(), t.z.units.as_str()), ("rpm", "deg"));

        let names = "Name;IdName;Type;FolderName;DataOrg;bReciprocal;bSigned;Columns;Rows;Precision;Comment;\
            Fieldvalues.Unit;Fieldvalues.Factor;Fieldvalues.Offset;Fieldvalues.StartAddr;AxisX.Unit;AxisX.Factor;\
            AxisX.DataSrc;AxisX.DataAddr;AxisX.DataOrg;AxisX.SkipBytes;AxisY.DataSrc;AxisY.DataOrg;AxisY.0;AxisY.1";
        let row = "\"Made-up \"\"main\"\" map\";KFTEST;eZweidim;My maps;eHiLo;0;1;3;2;1;My comment;deg;0.5;-10;16;rpm;40;\
            eRom;4;eByte;1;eUserdef;eUserdefString;cold;warm";
        let csv = parse_any(format!("\u{feff}{names}\r\n{row}\r\n").as_bytes()).unwrap();
        assert_eq!(only(&csv), e);
        let json: serde_json::Value = {
            let mut o = serde_json::Map::new();
            let values = rows(row, ';').unwrap().remove(0);
            for (n, v) in names.split(';').zip(values) {
                match n.trim().split_once('.') {
                    Some((p, f)) => {
                        o.entry(p).or_insert_with(|| serde_json::json!({}))[f] = v.into();
                    }
                    None => {
                        o.insert(n.trim().into(), v.into());
                    }
                }
            }
            serde_json::json!({ "maps": [o] })
        };
        let json = parse_any(json.to_string().as_bytes()).unwrap();
        assert_eq!(only(&json), e);
    }

    fn numbers(d: &Data, img: &[u8]) -> Vec<f64> {
        let step = if d.minor_stride_bits == 0 {
            d.cell.bytes()
        } else {
            d.minor_stride_bits as usize / 8
        };
        (0..d.rows * d.cols)
            .map(|i| {
                let at = d.address as usize + i * step;
                let raw = match (d.cell.bits, d.cell.signed) {
                    (8, false) => img[at] as f64,
                    (16, true) => i16::from_be_bytes([img[at], img[at + 1]]) as f64,
                    _ => panic!(),
                };
                d.math.eval(raw)
            })
            .collect()
    }

    /// What the manual does not settle leaves that map out, named, and the others are read.
    #[test]
    fn what_is_not_known_is_left_out_by_name() {
        for (from, to, why) in [
            ("\"eZweidim\"", "\"eZweiInv\"", "eZweiInv"),
            ("\"bKehrwert\" \"0\"", "\"bKehrwert\" \"1\"", "reciprocal"),
            ("\"eRom\"", "\"eRomAdd\"", "eRomAdd"),
            ("\"eHiLo\"", "\"eUserdef\"", "eUserdef"),
            ("\"Spalten\" \"3\"", "\"Spalten\" \"0\"", "Spalten"),
            ("\"Spalten\" \"3\"", "\"Spalten\" \"99999\"", "Spalten"),
            ("0,500000", "half", "half"),
            ("\"16\"", "\"-1\"", "StartAddr"),
            ("0x00000 0 0%", "0x00000 0x100 0%", "moves"),
            ("\"StuetzY.1\"", "\"StuetzY.7\"", "does not name"),
        ] {
            assert!(SCRIPT.contains(from), "{from}");
            let bad = SCRIPT.replace(from, to);
            let alone = parse_any(bad.as_bytes()).unwrap_err().to_string();
            assert!(alone.contains(why), "{to}: {alone}");
            let both = format!("{}{bad}", SCRIPT.replace("KF00", "KF01"));
            let p = parse_any(both.as_bytes()).unwrap();
            assert_eq!((p.definition.elements.len(), p.skipped.len()), (1, 1));
            assert!(p.skipped[0].contains("main") && p.skipped[0].contains(why));
        }
    }

    /// A damaged file is refused with the reason, and what is no map list is not taken for one.
    #[test]
    fn a_damaged_file_is_refused() {
        let cut = &SCRIPT[..SCRIPT.find("end_insert_map").unwrap()];
        let list = "Name;DataOrg;Typ;Spalten;Zeilen;Feldwerte.StartAddr\n";
        for (text, why) in [
            (cut.to_string(), "cut short"),
            (
                SCRIPT.replace("\"Typ\" \"eZweidim\"", "\"Typ"),
                "does not read",
            ),
            (format!("{list}\"A;eByte;eEinzel;1;1;0\n"), "cut short"),
            (
                format!("{list}A;eByte;eEinzel;1\n"),
                "4 fields under 6 columns",
            ),
            (list.to_string(), "no maps"),
            (list.replace("Typ", "Name"), "two columns"),
            ("{\"maps\": [".to_string(), "JSON"),
            ("{\"a\": 1}".to_string(), "not a WinOLS map list"),
            ("[{\"a\": 1}]".to_string(), "not a WinOLS map list"),
            ("time_s,rpm\n0,800\n".to_string(), "WinOLS"),
            ("\u{1}\u{2}binary".to_string(), ".kp"),
        ] {
            let e = parse_any(text.as_bytes()).unwrap_err().to_string();
            assert!(e.contains(why), "{why}: {e}");
        }
        let fine = format!("{list}A;eByte;eEinzel;1;1;7\n");
        let p = parse_any(fine.as_bytes()).unwrap();
        assert!(matches!(&only(&p).kind, Kind::Constant(d) if d.address == 7));
    }
}
