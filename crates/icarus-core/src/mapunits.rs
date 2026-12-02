//! Map values in display units (ICA-142). A definition's values are shown and typed in the units chosen (°F, mph,
//! psi...) and stored as the definition gives them. The unit is recognized from the definition's own unit text
//! (`recognize`: "C", "°C", "degC", "deg C", "km/h", "kph", "kPa", "bar"...), and converted by the same table the Live
//! data page uses (`moddata::units::shown`); a unit not recognized is shown as it is. Nothing here writes: an edit typed
//! in display units is turned into the definition's units once (`Shown::op`), then goes through
//! `Definition::edit_cells` and `set` as every edit does (the definition's limits, ICA-199's refusals, the nearest
//! value the cell holds). What is kept (the image, the edit history's cells, a version) is in the definition's units,
//! converted only to be shown, so nothing is converted twice. Copied text (TSV) stays in the definition's units too.

use crate::block::Op;
use crate::def::{fmt_num, Axis, Data, DefError, Definition, Table};
use crate::moddata::units;
use crate::rom::Rom;

/// The metric unit a definition's unit text names, in the spelling the converters take (`moddata::units::shown`); None
/// for any other unit, which is shown as it is. Only a capital "C" alone is Celsius ("c" could be a count), and "Nm"
/// only as written so (not "nm" or "NM": nanometers, nautical miles). A degree sign alone ("°", "deg") is an angle.
pub fn recognize(text: &str) -> Option<&'static str> {
    let t = text.trim();
    let k: String = t
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_lowercase()
        .replace('º', "°");
    Some(match k.as_str() {
        "°c" | "degc" | "deg.c" | "degreesc" | "celsius" => "°C",
        "c" if t == "C" => "°C",
        "km/h" | "kph" | "kmh" | "km/hr" => "km/h",
        "kpa" => "kPa",
        "bar" => "bar",
        "km" => "km",
        "l/h" => "L/h",
        _ if matches!(t, "Nm" | "N m" | "N·m") => "Nm",
        _ => return None,
    })
}

/// A customary unit as typed after a value ("°F", "F", "degF", "mph", "psi"...), in the spelling the converters give.
fn recognize_customary(text: &str) -> Option<&'static str> {
    let t = text.trim();
    let k: String = t
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_lowercase()
        .replace('º', "°");
    Some(match k.as_str() {
        "°f" | "degf" | "deg.f" | "degreesf" | "fahrenheit" => "°F",
        "f" if t == "F" => "°F",
        "mph" => "mph",
        "psi" => "psi",
        "mi" => "mi",
        "gal/h" => "gal/h",
        "lb-ft" | "lbft" | "ft-lb" | "ftlb" | "lb·ft" => "lb-ft",
        _ => return None,
    })
}

/// A recognized unit and its customary one: customary = metric x `scale` + `offset` (°C to °F: 1.8 and 32).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Conv {
    metric: &'static str,
    customary: &'static str,
    scale: f64,
    offset: f64,
}

impl Conv {
    fn of(unit: &str) -> Option<Conv> {
        let metric = recognize(unit)?;
        let (offset, customary) = units::shown(metric, 0.0, true);
        if customary == metric {
            return None;
        }
        // the factor from the converter itself, over a span wide enough that it comes out exact (1832 - 32 = 1800)
        let scale = (units::shown(metric, 1000.0, true).0 - offset) / 1000.0;
        Some(Conv {
            metric,
            customary,
            scale,
            offset,
        })
    }

    fn to_customary(self, v: f64) -> f64 {
        units::shown(self.metric, v, true).0
    }

    fn to_metric(self, v: f64) -> f64 {
        (v - self.offset) / self.scale
    }
}

/// How the values of a unit are shown and typed: in the customary unit (`customary` chosen, and a unit `recognize`
/// knows that has one), else as the definition gives them.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    /// The definition's unit, as it writes it.
    pub own: String,
    /// The unit values are shown and typed in.
    pub unit: String,
    conv: Option<Conv>,
    /// Shown in the customary unit.
    on: bool,
}

impl Shown {
    /// Values in `own` (a definition's unit text) as the units setting wants them: `customary` (mph, °F, psi) or not.
    pub fn new(own: &str, customary: bool) -> Shown {
        let conv = Conv::of(own);
        let on = customary && conv.is_some();
        Shown {
            own: own.to_string(),
            unit: match conv {
                Some(c) if on => c.customary.to_string(),
                _ => own.to_string(),
            },
            conv,
            on,
        }
    }

    /// Whether values are shown in another unit than the definition's.
    pub fn converts(&self) -> bool {
        self.on
    }

    /// The definition's unit as shown beside a converted value: the converters' spelling ("°C" for "degC").
    fn own_label(&self) -> &str {
        self.conv.map_or(self.own.as_str(), |c| c.metric)
    }

    /// A value in the definition's unit, as shown.
    pub fn to_shown(&self, v: f64) -> f64 {
        match self.conv {
            Some(c) if self.on => c.to_customary(v),
            _ => v,
        }
    }

    /// A value as shown, in the definition's unit.
    pub fn to_own(&self, v: f64) -> f64 {
        match self.conv {
            Some(c) if self.on => c.to_metric(v),
            _ => v,
        }
    }

    /// The decimals a value is shown with, the definition giving `own`: as many as make the shown value at least as
    /// fine as the definition's (km/h at 0 decimals is mph at 1, kPa at 1 is psi at 2; °C to °F keeps them), so the
    /// value shown, typed back, comes to the same stored number.
    pub fn decimals(&self, own: u8) -> u8 {
        match self.conv {
            Some(c) if self.on => {
                let more = (-c.scale.abs().log10()).ceil() as i32;
                (own as i32 + more).clamp(0, 15) as u8
            }
            _ => own,
        }
    }

    /// `v` (in the definition's unit) as shown, with its unit: "158 °F", the number alone for no unit.
    pub fn text(&self, v: f64, decimals: u8) -> String {
        with_unit(
            fmt_num(self.to_shown(v), self.decimals(decimals)),
            &self.unit,
        )
    }

    /// `v` in both units, the one shown first: "158 °F (70 °C)"; one unit when values are not converted ("70 °C").
    pub fn both(&self, v: f64, decimals: u8) -> String {
        if !self.on {
            return self.text(v, decimals);
        }
        format!(
            "{} ({})",
            self.text(v, decimals),
            with_unit(fmt_num(v, decimals), self.own_label())
        )
    }

    /// An operation typed in display units, in the definition's units: a value set is converted once (`to_own`), an
    /// amount added as a difference (°F to °C: times 5/9, no offset); steps, a percentage (unitless), interpolation,
    /// smoothing and pasted values (TSV is in the definition's units) are as they are. Each cell then goes through
    /// `set`, which finds the nearest value it can hold, so nothing is rounded before that.
    pub fn op(&self, op: &Op) -> Op {
        match (op, self.conv) {
            (Op::Set(v), _) => Op::Set(self.to_own(*v)),
            (Op::Add(v), Some(c)) if self.on => Op::Add(v / c.scale),
            (other, _) => other.clone(),
        }
    }

    /// `op` (typed in display units) in a few words, both units for a value set or added: "set to 70.0 mph (112.7
    /// km/h)". The definition's own words (`Op::describe`) when values are not converted.
    pub fn describe(&self, op: &Op, d: &Data) -> String {
        let Some(c) = self.conv.filter(|_| self.on) else {
            return op.describe(d);
        };
        let dec = self.decimals(d.decimals);
        let own_dec = d.decimals.max(dec);
        let pair = |shown: f64, own: f64| {
            format!(
                "{} ({})",
                with_unit(fmt_num(shown, dec), &self.unit),
                with_unit(fmt_num(own, own_dec), c.metric)
            )
        };
        match op {
            Op::Set(v) => format!("set to {}", pair(*v, self.to_own(*v))),
            Op::Add(v) => format!("add {}", pair(*v, v / c.scale)),
            other => other.describe(d),
        }
    }

    /// Why an edit typed in display units was refused: the value typed and what it is in the definition's units (the
    /// numbers the refusal gives are those), then the refusal.
    pub fn refused(&self, op: &Op, d: &Data, why: &str) -> String {
        match op {
            Op::Set(_) | Op::Add(_) if self.on => format!("{}: {why}", self.describe(op, d)),
            _ => why.to_string(),
        }
    }

    /// A value typed in display units, with or without a unit after it ("70", "70 mph", "70mph"): the unit shown, or
    /// the other one of the pair (km/h while mph are shown, °F while °C are), converted. A difference (`delta`, an
    /// amount added) is converted without the offset. Refused, with the reason, for a text that is not a number, a
    /// number no cell holds, or another unit.
    pub fn typed(&self, text: &str, delta: bool) -> Result<f64, String> {
        let t = text.trim();
        // the longest start of the text that is a number, the rest its unit
        let (v, rest) = (1..=t.len())
            .rev()
            .filter(|&i| t.is_char_boundary(i))
            .find_map(|i| {
                t[..i]
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .map(|v| (v, t[i..].trim()))
            })
            .ok_or_else(|| format!("{t:?} is not a number"))?;
        if !v.is_finite() {
            return Err(format!("{t:?} is not a number a cell can hold"));
        }
        if rest.is_empty() || same_unit(rest, &self.unit) {
            return Ok(v);
        }
        if let Some(c) = self.conv {
            let factor = |x: f64| {
                if delta {
                    x * c.scale
                } else {
                    c.to_customary(x)
                }
            };
            let back = |x: f64| {
                if delta {
                    x / c.scale
                } else {
                    c.to_metric(x)
                }
            };
            if self.on && (recognize(rest) == Some(c.metric) || same_unit(rest, &self.own)) {
                return Ok(factor(v));
            }
            if !self.on && recognize_customary(rest) == Some(c.customary) {
                return Ok(back(v));
            }
        }
        Err(format!(
            "{rest:?} is not this map's unit: its values are {}",
            if self.unit.is_empty() {
                "given with no unit".to_string()
            } else if self.on {
                format!("shown in {} (kept in {})", self.unit, self.own_label())
            } else {
                format!("in {}", self.unit)
            }
        ))
    }
}

/// Whether a unit typed is `unit` (the same text, or the same unit by another spelling).
fn same_unit(typed: &str, unit: &str) -> bool {
    let (a, b) = (typed.trim(), unit.trim());
    a == b
        || recognize(a).is_some_and(|x| recognize(b) == Some(x))
        || recognize_customary(a).is_some_and(|x| recognize_customary(b) == Some(x))
}

/// A number and its unit: "158 °F", or the number alone.
fn with_unit(n: String, unit: &str) -> String {
    if unit.trim().is_empty() {
        n
    } else {
        format!("{n} {}", unit.trim())
    }
}

/// A table as shown (ICA-142): its values (`values`) and each axis with breakpoints (stored, or taken from another
/// element) in display units, as `Definition::table` gives them otherwise; positions and labels written in the
/// definition as they are.
#[derive(Clone, Debug)]
pub struct ShownTable {
    /// The columns' and the rows' breakpoints as shown, and the unit each axis is shown in.
    pub x: Vec<String>,
    pub y: Vec<String>,
    pub x_unit: String,
    pub y_unit: String,
    /// The values as shown, rows x columns.
    pub z: Vec<Vec<f64>>,
    /// How the values are shown.
    pub values: Shown,
}

impl ShownTable {
    /// The cell (r, c) by its axes' breakpoints as shown: "2000 / 40".
    pub fn at(&self, r: usize, c: usize) -> Option<String> {
        Some(format!("{} / {}", self.y.get(r)?, self.x.get(c)?))
    }
}

/// Table `t` as shown, `customary` chosen or not.
pub fn table(
    def: &Definition,
    rom: &Rom,
    t: &Table,
    customary: bool,
) -> Result<ShownTable, DefError> {
    let values = Shown::new(&t.z.units, customary);
    let (x, x_unit) = axis(def, rom, &t.x, t.z.cols, customary)?;
    let (y, y_unit) = axis(def, rom, &t.y, t.z.rows, customary)?;
    let z = def
        .values(rom, &t.z)?
        .into_iter()
        .map(|row| row.into_iter().map(|v| values.to_shown(v)).collect())
        .collect();
    Ok(ShownTable {
        x,
        y,
        x_unit,
        y_unit,
        z,
        values,
    })
}

/// An axis's labels as shown and its unit: breakpoints converted when their unit is recognized, at the decimals
/// `Shown::decimals` gives; labels written in the definition and positions as `Definition::table` has them.
fn axis(
    def: &Definition,
    rom: &Rom,
    a: &Axis,
    count: usize,
    customary: bool,
) -> Result<(Vec<String>, String), DefError> {
    let sh = Shown::new(def.axis_units(a), customary);
    let labels = match def.axis_numbers(rom, a)? {
        Some((v, dec)) => v
            .into_iter()
            .map(|n| fmt_num(sh.to_shown(n), sh.decimals(dec)))
            .collect(),
        None => def.axis_labels(rom, a, count)?,
    };
    Ok((labels, sh.unit))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::block::Block;
    use crate::def::{Element, Kind};
    use crate::expr::Expr;
    use crate::rom::Cell;

    fn data(address: u64, cols: usize, math: &str, units: &str, decimals: u8) -> Data {
        Data {
            address,
            cell: Cell::U8,
            rows: 1,
            cols,
            column_major: false,
            minor_stride_bits: 0,
            major_stride_bits: 0,
            math: Expr::parse(math).unwrap(),
            vars: vec![],
            units: units.into(),
            decimals,
            min: None,
            max: None,
        }
    }

    fn table(title: &str, x: Axis, z: Data) -> Element {
        Element {
            id: None,
            title: title.into(),
            description: String::new(),
            categories: vec![],
            kind: Kind::Table(Table {
                x,
                y: Axis::Index(1),
                z,
            }),
            rests_on: vec![],
        }
    }

    /// Made-up tables, nothing from a vehicle:
    /// - "Speed" at 0x00, km/h one a step (no decimals), its columns at coolant temperatures stored at 0x10 in "C"
    ///   (the stored number less 40): 100, 112 and 140 km/h at 60, 90 and 120 °C;
    /// - "Coolant target" at 0x20, half a degree a step in "degC" (X/2 - 40, one decimal): 70.0 to 71.5 °C;
    /// - "Boost" at 0x30, kPa one a step: 0, 50, 101, 255 kPa;
    /// - "Spark" at 0x40, in "deg" (an angle, not recognized): 10, 15 deg.
    fn fixture() -> (Definition, Rom) {
        let def = Definition {
            elements: vec![
                table(
                    "Speed",
                    Axis::Stored(data(0x10, 3, "X-40", "C", 0)),
                    data(0x00, 3, "X", "km/h", 0),
                ),
                table(
                    "Coolant target",
                    Axis::Index(4),
                    data(0x20, 4, "X/2-40", "degC", 1),
                ),
                table("Boost", Axis::Index(4), data(0x30, 4, "X", "kPa", 0)),
                table("Spark", Axis::Index(2), data(0x40, 2, "X/2", "deg", 1)),
            ],
            ..Default::default()
        };
        let mut img = vec![0u8; 0x50];
        img[0x00..0x03].copy_from_slice(&[100, 112, 140]);
        img[0x10..0x13].copy_from_slice(&[100, 130, 160]);
        img[0x20..0x24].copy_from_slice(&[220, 221, 222, 223]);
        img[0x30..0x34].copy_from_slice(&[0, 50, 101, 255]);
        img[0x40..0x42].copy_from_slice(&[20, 30]);
        (def, Rom::new(img))
    }

    fn z(def: &Definition, title: &str) -> (Element, Data) {
        let e = def.element(title).unwrap().clone();
        let Kind::Table(t) = &e.kind else { panic!() };
        let d = t.z.clone();
        (e, d)
    }

    /// The common spellings are recognized; an angle, a percentage and units that could be something else are not.
    #[test]
    fn units_are_recognized_from_the_definitions_text() {
        for (text, unit) in [
            ("C", "°C"),
            ("°C", "°C"),
            ("ºC", "°C"),
            ("degC", "°C"),
            ("deg C", "°C"),
            (" DegC ", "°C"),
            ("km/h", "km/h"),
            ("kph", "km/h"),
            ("KPH", "km/h"),
            ("kPa", "kPa"),
            ("kpa", "kPa"),
            ("bar", "bar"),
            ("Nm", "Nm"),
        ] {
            assert_eq!(recognize(text), Some(unit), "{text:?}");
        }
        for text in ["deg", "°", "c", "%", "rpm", "AFR", "nm", "NM", "mbar", ""] {
            assert_eq!(recognize(text), None, "{text:?}");
        }
    }

    /// ICA-142: 70 mph typed into a map kept in km/h (one a step) stores the nearest value the cell holds, 113 km/h
    /// (70 mph is 112.65 km/h), through `edit_cells`; the edit's summary and the cell's values before and after say
    /// both units.
    #[test]
    fn seventy_mph_stores_the_nearest_kmh_and_says_both() {
        let (def, mut rom) = fixture();
        let (e, d) = z(&def, "Speed");
        let sh = Shown::new(&d.units, true);
        assert_eq!(sh.unit, "mph");
        let typed = sh.typed("70", false).unwrap();
        let op = Op::Set(typed);
        assert_eq!(sh.describe(&op, &d), "set to 70.0 mph (112.7 km/h)");
        let changes = def
            .edit_cells(&mut rom, &e, Block::new((0, 1), (0, 1)), &sh.op(&op))
            .unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!((changes[0].old, changes[0].new), (112.0, 113.0));
        assert_eq!(rom.bytes()[0x01], 113);
        assert_eq!(sh.both(changes[0].old, d.decimals), "69.6 mph (112 km/h)");
        assert_eq!(sh.both(changes[0].new, d.decimals), "70.2 mph (113 km/h)");
        // the same with the unit typed, either one
        assert_eq!(sh.typed("70 mph", false).unwrap(), 70.0);
        assert!((sh.typed("112.65km/h", false).unwrap() - 70.0).abs() < 0.01);
        // metric chosen: the value is km/h, as the definition gives it
        let metric = Shown::new(&d.units, false);
        assert!(!metric.converts());
        assert_eq!(metric.describe(&Op::Set(113.0), &d), "set to 113 km/h");
        assert_eq!(metric.both(113.0, 0), "113 km/h");
    }

    /// ICA-142: a °F value typed into a map kept in half degrees C stores the nearest half degree: 158.5 °F is
    /// 70.28 °C, stored as 70.5 °C (nearer than 70.0), shown as 158.9 °F. An amount added in °F is a difference (9 °F is
    /// 5 °C, no offset), and a percentage is unitless.
    #[test]
    fn a_fahrenheit_edit_rounds_to_the_nearest_celsius_step() {
        let (def, mut rom) = fixture();
        let (e, d) = z(&def, "Coolant target");
        let sh = Shown::new(&d.units, true);
        assert_eq!((sh.unit.as_str(), sh.decimals(d.decimals)), ("°F", 1));
        let op = Op::Set(sh.typed("158.5", false).unwrap());
        let changes = def
            .edit_cells(&mut rom, &e, Block::new((0, 0), (0, 0)), &sh.op(&op))
            .unwrap();
        assert_eq!(changes[0].new, 70.5);
        assert_eq!(rom.bytes()[0x20], 221);
        assert_eq!(sh.text(changes[0].new, d.decimals), "158.9 °F");
        assert_eq!(sh.both(changes[0].new, d.decimals), "158.9 °F (70.5 °C)");
        assert_eq!(sh.both(70.0, 0), "158 °F (70 °C)");
        // 9 °F added to every cell is 5 °C each: 70.5, 70.5, 71.0, 71.5 to 75.5, 75.5, 76.0, 76.5
        let add = Op::Add(9.0);
        assert_eq!(sh.op(&add), Op::Add(5.0));
        assert_eq!(sh.describe(&add, &d), "add 9.0 °F (5.0 °C)");
        def.edit_cells(&mut rom, &e, Block::whole(&d), &sh.op(&add))
            .unwrap();
        assert_eq!(def.values(&rom, &d).unwrap(), [[75.5, 75.5, 76.0, 76.5]]);
        // scale and steps stay as they are
        assert_eq!(sh.op(&Op::Scale(110.0)), Op::Scale(110.0));
        assert_eq!(sh.op(&Op::Step(-2)), Op::Step(-2));
        // a difference typed in the definition's unit, with °F shown: 5 °C is 9 °F
        assert!((sh.typed("5 C", true).unwrap() - 9.0).abs() < 1e-9);
        // °C shown (metric), a value typed in °F is converted to °C
        let metric = Shown::new(&d.units, false);
        assert!((metric.typed("158F", false).unwrap() - 70.0).abs() < 1e-9);
        // a refusal says what the value typed is in the definition's units
        let why = sh.refused(&op, &d, "71 is outside the definition's limits (0 to 60)");
        assert!(
            why.starts_with("set to 158.5 °F (70.3 °C): 71 is outside"),
            "{why}"
        );
    }

    /// ICA-142: each value of the small test tables, shown in display units, typed back as shown and stored, is the same
    /// stored number and shows the same text again; every stored number of each cell's type is checked, not only the
    /// ones in the image.
    #[test]
    fn display_to_stored_to_display_is_stable() {
        let (def, rom) = fixture();
        for title in ["Speed", "Coolant target", "Boost", "Spark"] {
            let (_, d) = z(&def, title);
            let sh = Shown::new(&d.units, true);
            let dec = sh.decimals(d.decimals);
            let mut cells = def.values(&rom, &d).unwrap().concat();
            cells.extend((0..=255).map(|n| d.math.eval(n as f64)));
            for v in cells {
                let mut r = rom.clone();
                let text = fmt_num(sh.to_shown(v), dec);
                let typed = sh.typed(&text, false).unwrap();
                let stored = def.set(&mut r, &d, 0, 0, sh.to_own(typed)).unwrap();
                assert_eq!(
                    stored, v,
                    "{title}: {v} {} shown as {text} {}",
                    d.units, sh.unit
                );
                assert_eq!(fmt_num(sh.to_shown(stored), dec), text, "{title}");
            }
        }
    }

    /// ICA-142: a unit Icarus does not recognize is shown, typed and described as the definition gives it, whatever the
    /// units chosen; another unit typed after a value is refused.
    #[test]
    fn an_unrecognized_unit_is_left_as_it_is() {
        let (def, rom) = fixture();
        let (_, d) = z(&def, "Spark");
        for unit in ["deg", "°", "%", "AFR", ""] {
            let sh = Shown::new(unit, true);
            assert!(!sh.converts(), "{unit:?}");
            assert_eq!(sh.unit, unit);
            assert_eq!((sh.to_shown(12.5), sh.to_own(12.5)), (12.5, 12.5));
            assert_eq!(sh.decimals(1), 1);
            assert_eq!(sh.op(&Op::Set(12.5)), Op::Set(12.5));
            assert_eq!(sh.op(&Op::Add(1.5)), Op::Add(1.5));
        }
        let sh = Shown::new(&d.units, true);
        assert_eq!(sh.describe(&Op::Set(12.5), &d), Op::Set(12.5).describe(&d));
        assert_eq!(sh.both(12.5, 1), "12.5 deg");
        assert_eq!(sh.typed("12.5 deg", false).unwrap(), 12.5);
        let err = sh.typed("12.5 °F", false).unwrap_err();
        assert!(
            err.contains("not this map's unit") && err.contains("in deg"),
            "{err}"
        );
        assert!(sh.typed("twelve", false).is_err());
        assert!(sh.typed("NaN", false).is_err());
        let Kind::Table(t) = &def.element("Spark").unwrap().kind else {
            panic!()
        };
        let shown = super::table(&def, &rom, t, true).unwrap();
        assert_eq!(shown.z, def.values(&rom, &t.z).unwrap());
        assert_eq!(shown.x, def.table(&rom, t).unwrap().x);
    }

    /// ICA-142: a stored axis in a recognized unit is shown in display units too (60, 90, 120 °C as 140, 194, 248 °F),
    /// and the values beside it; metric chosen, both as the definition gives them.
    #[test]
    fn stored_axis_labels_follow_the_units() {
        let (def, rom) = fixture();
        let Kind::Table(t) = &def.element("Speed").unwrap().kind else {
            panic!()
        };
        let us = super::table(&def, &rom, t, true).unwrap();
        assert_eq!(us.x, ["140", "194", "248"]);
        assert_eq!((us.x_unit.as_str(), us.y_unit.as_str()), ("°F", ""));
        assert_eq!(us.values.unit, "mph");
        assert!((us.z[0][0] - 62.1371).abs() < 1e-9);
        assert_eq!(us.at(0, 2).as_deref(), Some("0 / 248"));
        let metric = super::table(&def, &rom, t, false).unwrap();
        assert_eq!(metric.x, def.table(&rom, t).unwrap().x);
        assert_eq!(metric.x_unit, "C");
        assert_eq!(metric.z, def.values(&rom, &t.z).unwrap());
    }

    /// ICA-142: copied text is in the definition's units whatever is shown (its first field names that unit), so text
    /// copied while °F are shown and pasted back changes no cell.
    #[test]
    fn copied_text_is_in_the_definitions_units_and_pastes_back_unchanged() {
        let (def, mut rom) = fixture();
        let (e, _) = z(&def, "Coolant target");
        let Kind::Table(t) = &e.kind else { panic!() };
        assert!(Shown::new(&t.z.units, true).converts());
        let text = def.tsv(&rom, t, Block::whole(&t.z)).unwrap();
        assert!(text.starts_with("degC\t0\t1\t2\t3\n"), "{text}");
        assert!(text.contains("\t70\t70.5\t71\t71.5"), "{text}");
        let (b, v) = def.from_tsv(&rom, t, &text).unwrap();
        let before = rom.bytes().to_vec();
        let changes = def.edit_cells(&mut rom, &e, b, &Op::Values(v)).unwrap();
        assert!(changes.is_empty());
        assert_eq!(rom.bytes(), &before[..]);
        // text in °F is refused, naming both units
        let err = def
            .from_tsv(&rom, t, &text.replacen("degC", "°F", 1))
            .unwrap_err()
            .to_string();
        assert!(err.contains("\"°F\"") && err.contains("\"degC\""), "{err}");
    }
}
