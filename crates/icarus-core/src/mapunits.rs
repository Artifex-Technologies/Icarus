//! Map values in display units (ICA-142). A definition's values are shown in the units chosen (°F, mph, psia...) and
//! stored as the definition gives them. The unit is recognized from the definition's own unit text (`recognize`: "C",
//! "°C", "degC", "deg C", "km/h", "kph", "kPa abs", "kPa(g)", "barA"...), and converted by the same table the Live data
//! page uses (`moddata::units::shown`); a unit not recognized is shown as it is. A pressure is converted only when its
//! text says whether it is absolute or gauge: a plain "kPa" or "bar" could be either, and 101 kPa absolute shown as
//! 14.6 psi reads as boost.
//!
//! Nothing here writes. A value typed is read into the definition's units once (`Shown::read`), with no trip through
//! the other unit when it is typed in the definition's own; edits are then made in the definition's units through
//! `Definition::edit_cells` and `set` as every edit is (the definition's limits, ICA-199's refusals, the nearest value
//! the cell holds). What is kept (the image, the edit history's cells, a version) is in the definition's units,
//! converted only to be shown, so nothing is converted twice. Copied text (TSV) stays in the definition's units too,
//! and names its unit (`Definition::from_tsv` refuses text that does not, for a map in a unit converted here).

use crate::block::Op;
use crate::def::{fmt_num, said_num, Axis, Data, DefError, Definition, Table};
use crate::moddata::units;
use crate::rom::Rom;

/// A definition's unit text, lowercase, its spaces left out, "º" read as "°".
fn key(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_lowercase()
        .replace('º', "°")
}

/// The unit a definition's unit text names, among those converted here, as it is said beside a converted value ("°C",
/// "km/h", "kPa abs"); None for any other unit, which is shown as it is. Only a capital "C" alone is Celsius ("c" could
/// be a count), and "Nm" only as written so (not "nm" or "NM": nanometers, nautical miles). A degree sign alone ("°",
/// "deg") is an angle. A pressure only when absolute or gauge is said ("kPa abs", "kPa(a)", "kPaA", "kPa gauge",
/// "kPa(g)", "kPaG"; "bar" the same): a plain "kPa" or "bar" is not converted.
pub fn recognize(text: &str) -> Option<&'static str> {
    let t = text.trim();
    Some(match key(t).as_str() {
        "°c" | "degc" | "deg.c" | "degreesc" | "celsius" => "°C",
        "c" if t == "C" => "°C",
        "km/h" | "kph" | "kmh" | "km/hr" => "km/h",
        "kpaabs" | "kpa(a)" | "kpa(abs)" | "kpaabsolute" => "kPa abs",
        "kpaa" if t.ends_with('A') || t.ends_with('a') => "kPa abs",
        "kpagauge" | "kpa(g)" | "kpag" => "kPa gauge",
        "barabs" | "bar(a)" | "bara" | "barabsolute" => "bar abs",
        "bargauge" | "bar(g)" | "barg" => "bar gauge",
        "km" => "km",
        "l/h" => "L/h",
        _ if matches!(t, "Nm" | "N m" | "N·m") => "Nm",
        _ => return None,
    })
}

/// The converters' key for a unit `recognize` gives, and the customary unit's name where the converters' is not
/// enough (a pressure says absolute or gauge).
fn converter(unit: &'static str) -> (&'static str, Option<&'static str>) {
    match unit {
        "kPa abs" => ("kPa", Some("psia")),
        "kPa gauge" => ("kPa", Some("psig")),
        "bar abs" => ("bar", Some("psia")),
        "bar gauge" => ("bar", Some("psig")),
        other => (other, None),
    }
}

/// A customary unit as typed after a value ("°F", "F", "degF", "mph", "psia"...). A plain "psi" is not one: it does
/// not say absolute or gauge.
fn recognize_customary(text: &str) -> Option<&'static str> {
    let t = text.trim();
    Some(match key(t).as_str() {
        "°f" | "degf" | "deg.f" | "degreesf" | "fahrenheit" => "°F",
        "f" if t == "F" => "°F",
        "mph" => "mph",
        "psia" | "psi(a)" | "psiabs" => "psia",
        "psig" | "psi(g)" | "psigauge" => "psig",
        "mi" => "mi",
        "gal/h" => "gal/h",
        "lb-ft" | "lbft" | "ft-lb" | "ftlb" | "lb·ft" => "lb-ft",
        _ => return None,
    })
}

/// A recognized unit and its customary one: customary = metric x `scale` + `offset` (°C to °F: 1.8 and 32).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Conv {
    /// As `recognize` gives it.
    metric: &'static str,
    /// The converters' key for it.
    by: &'static str,
    customary: &'static str,
    scale: f64,
    offset: f64,
}

impl Conv {
    fn of(unit: &str) -> Option<Conv> {
        let metric = recognize(unit)?;
        let (by, named) = converter(metric);
        let (offset, customary) = units::shown(by, 0.0, true);
        if customary == by {
            return None;
        }
        // the factor from the converter itself, over a span wide enough that it comes out exact (1832 - 32 = 1800)
        let scale = (units::shown(by, 1000.0, true).0 - offset) / 1000.0;
        Some(Conv {
            metric,
            by,
            customary: named.unwrap_or(customary),
            scale,
            offset,
        })
    }

    fn to_customary(self, v: f64) -> f64 {
        units::shown(self.by, v, true).0
    }

    fn to_metric(self, v: f64) -> f64 {
        (v - self.offset) / self.scale
    }
}

/// A value read from what was typed (`Shown::reading`), in the definition's units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    pub value: f64,
    /// The limit it was taken at: it was typed past it, but shows as the limit shown (`Shown::at_limit_note`).
    pub at_limit: Option<f64>,
}

/// Whether values in `unit` (a definition's unit text) are ones this layer converts, whatever the setting: copied text
/// must then name its unit (`Definition::from_tsv`).
pub fn converted(unit: &str) -> bool {
    Conv::of(unit).is_some()
}

/// How the values of a unit are shown and read: in the customary unit (`customary` chosen, and a unit `recognize`
/// knows that has one), else as the definition gives them.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    /// The definition's unit, as it writes it.
    pub own: String,
    /// The unit values are shown in.
    pub unit: String,
    conv: Option<Conv>,
    /// Shown in the customary unit.
    on: bool,
}

impl Shown {
    /// Values in `own` (a definition's unit text) as the units setting wants them: `customary` (mph, °F, psia) or not.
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

    /// The definition's unit as shown beside a converted value ("°C" for "degC", "kPa abs" for "kPaA").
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

    /// A value as shown, in the definition's unit. `own_value` also holds a limit shown and typed back at that limit.
    pub fn to_own(&self, v: f64) -> f64 {
        match self.conv {
            Some(c) if self.on => c.to_metric(v),
            _ => v,
        }
    }

    /// A difference in the definition's unit, as shown (ICA-141): a rise of 5 °C is 9 °F, with no offset added. This
    /// takes the conversion to be affine (customary = metric x scale + offset, which every unit `recognize` gives is, and
    /// a test holds it to), so a difference scales by `scale` alone. A unit whose conversion is not affine (L/100km to
    /// mpg) would need its own difference and must not be added to `Conv` without one.
    pub fn to_shown_delta(&self, v: f64) -> f64 {
        match self.conv {
            Some(c) if self.on => v * c.scale,
            _ => v,
        }
    }

    /// A difference as shown (an amount added), in the definition's unit: 9 °F is 5 °C, with no offset.
    pub fn to_own_delta(&self, v: f64) -> f64 {
        match self.conv {
            Some(c) if self.on => v / c.scale,
            _ => v,
        }
    }

    /// A cell's value as shown, kept in full (`shown`, the window's value box untouched), in the definition's unit: at
    /// `d`'s limit only when the trip through the shown unit put it past by a float's hair (the maximum, 119 °C, comes
    /// back as 119.00000000000001). A stored value past a limit by more (119.02 against 119) stays past it, for `set` to
    /// refuse as it does with metric shown: pressing Set on an untouched box never moves a cell quietly.
    pub fn own_value(&self, shown: f64, d: &Data) -> f64 {
        let v = self.to_own(shown);
        let hair = |m: f64| (v - m).abs() <= 1e-9 * m.abs().max(1.0);
        match (d.min, d.max) {
            (_, Some(m)) if v > m && hair(m) => m,
            (Some(m), _) if v < m && hair(m) => m,
            _ => v,
        }
    }

    /// A value typed in the unit shown (`shown`; converted, `own`), at `d`'s limit when it is past it but shows as the
    /// limit shows (246.24 °F typed shows as 246.2 °F, the maximum 119 °C as shown): what the screen offers as the
    /// limit is the limit. Said back (`Reading::at_limit`). A value that shows past the limit shown is left past, for
    /// `set` to refuse.
    fn snap(&self, shown: f64, own: f64, d: &Data) -> Reading {
        let dec = self.decimals(d.decimals);
        let shows_as = |m: f64| fmt_num(shown, dec) == fmt_num(self.to_shown(m), dec);
        let at = match (d.min, d.max) {
            (_, Some(m)) if own > m && shows_as(m) => Some(m),
            (Some(m), _) if own < m && shows_as(m) => Some(m),
            _ => None,
        };
        Reading {
            value: at.unwrap_or(own),
            at_limit: at,
        }
    }

    /// What a reading taken at a limit says: "taken as the limit, 119 °C"; None for any other.
    pub fn at_limit_note(&self, r: &Reading, d: &Data) -> Option<String> {
        r.at_limit.map(|m| {
            format!(
                "taken as the limit, {}",
                with_unit(said_num(m, d.decimals), self.own_label())
            )
        })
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

    /// Whether `op` (in the definition's units) can be done as the values are shown: a percentage of a unit with an
    /// offset (°C shown as °F) is refused, since 110 % of 70 °C is not 110 % of 158 °F. A unit with none (km/h shown as
    /// mph) scales the same either way. The window asks this; the command line does not, since its values are read in
    /// the definition's units and its percentage says it scales them (`describe`).
    pub fn check(&self, op: &Op) -> Result<(), String> {
        match (op, self.conv) {
            (Op::Scale(_), Some(c)) if self.on && c.offset != 0.0 => Err(format!(
                "scale works on the definition's {} values: switch to Metric to scale",
                c.metric
            )),
            _ => Ok(()),
        }
    }

    /// `op` (in the definition's units) in a few words, both units for a value set or added when values are shown in
    /// another: "set to 70.0 mph (112.7 km/h)". The definition's own words (`Op::describe`) otherwise.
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
            Op::Set(v) => format!("set to {}", pair(self.to_shown(*v), *v)),
            Op::Add(v) => format!("add {}", pair(v * c.scale, *v)),
            // a percentage works on the values as kept (ICA-142 review), which the command line scales whatever is shown
            Op::Scale(_) => format!("{} of the definition's {} values", op.describe(d), c.metric),
            other => other.describe(d),
        }
    }

    /// Why an edit (`op`, in the definition's units) was refused, said for values shown in another unit: what was asked
    /// in both units (the numbers of the refusal are the definition's), the refusal, and the definition's limits in the
    /// unit shown.
    pub fn refused(&self, op: &Op, d: &Data, why: &str) -> String {
        if !self.on {
            return why.to_string();
        }
        let asked = match op {
            Op::Set(_) | Op::Add(_) => format!("{}: ", self.describe(op, d)),
            _ => String::new(),
        };
        let limits = if d.min.is_some() || d.max.is_some() {
            let dec = self.decimals(d.decimals);
            let at = |m: Option<f64>| m.map_or("-".into(), |m| fmt_num(self.to_shown(m), dec));
            format!(
                " (the limits in {}: {} to {})",
                self.unit,
                at(d.min),
                at(d.max)
            )
        } else {
            String::new()
        };
        format!("{asked}{why}{limits}")
    }

    /// A value typed, in the definition's units (ICA-142). A unit may follow the number ("70 mph", "70mph", "119 kph"):
    /// the definition's own (the value taken as it is, with no trip through the other unit) or the customary one of the
    /// pair, converted. A bare number is in the unit shown when `bare_shown` (the window, whose cells show that unit).
    /// Otherwise (the command line) a bare number is taken as it is for a unit not converted here, and refused for one
    /// that is, whatever the setting: `show` prints such a map in one unit or the other, so the number alone could
    /// mean either ("name the unit: 200 °F or 93.3 °C"). A difference (`delta`, an amount added) is converted without
    /// the offset; a value typed past one of `d`'s limits that shows as the limit shown is taken at it (`snap`).
    /// Refused, with the reason, for a text that is not a number, a number no cell holds, or another unit.
    pub fn read(&self, text: &str, delta: bool, bare_shown: bool, d: &Data) -> Result<f64, String> {
        self.reading(text, delta, bare_shown, d).map(|r| r.value)
    }

    /// `read`, saying whether the value was taken at a limit (`Reading`).
    pub fn reading(
        &self,
        text: &str,
        delta: bool,
        bare_shown: bool,
        d: &Data,
    ) -> Result<Reading, String> {
        let (v, rest) = number(text)?;
        let plain = |value: f64| Reading {
            value,
            at_limit: None,
        };
        // a number typed in the customary unit, converted (even with metric shown: its own conversion)
        let from_customary = |c: Conv| {
            if delta {
                plain(v / c.scale)
            } else {
                let on = Shown {
                    on: true,
                    ..self.clone()
                };
                on.snap(v, c.to_metric(v), d)
            }
        };
        if rest.is_empty() {
            return match self.conv {
                Some(c) if bare_shown && self.on => Ok(from_customary(c)),
                Some(c) if !bare_shown => Err(self.name_the_unit(v, c, delta, d)),
                _ => Ok(plain(v)),
            };
        }
        if same_unit(rest, &self.own)
            || self.conv.is_some_and(|c| recognize(rest) == Some(c.metric))
        {
            return Ok(plain(v));
        }
        if let Some(c) = self
            .conv
            .filter(|c| recognize_customary(rest) == Some(c.customary))
        {
            return Ok(from_customary(c));
        }
        Err(self.not_this_unit(rest))
    }

    /// Why a bare number is refused on the command line for a map in a unit converted here (ICA-142 review): `show`
    /// prints it in one unit or the other as the setting says, so the number alone could mean either. The two ways to
    /// write the same value, as the customary unit reads it: "name the unit: 200 °F or 93.3 °C".
    fn name_the_unit(&self, v: f64, c: Conv, delta: bool, d: &Data) -> String {
        let metric = if delta { v / c.scale } else { c.to_metric(v) };
        let dec = Shown::new(&self.own, true).decimals(d.decimals);
        format!(
            "{} has no unit, and this map's values are shown in {} or {} as the units setting says: name the unit: \
             {} {} or {} {}",
            fmt_num(v, dec),
            c.customary,
            c.metric,
            fmt_num(v, dec),
            c.customary,
            fmt_num(metric, d.decimals.max(dec)),
            c.metric
        )
    }

    fn not_this_unit(&self, rest: &str) -> String {
        format!(
            "{rest:?} is not this map's unit: its values are {}",
            if self.unit.is_empty() {
                "given with no unit".to_string()
            } else if self.on {
                format!("shown in {} (kept in {})", self.unit, self.own_label())
            } else {
                match self.conv {
                    Some(c) => format!("in {} ({} typed is converted)", self.unit, c.customary),
                    None => format!("in {}", self.unit),
                }
            }
        )
    }
}

/// The number at the start of a typed text (its longest start that is one) and the rest, its unit.
fn number(text: &str) -> Result<(f64, &str), String> {
    let t = text.trim();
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
    Ok((v, rest))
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

/// A difference or percentage as text, signed ("+5.0", "-2", "0"): no plus sign when it rounds to nothing at `decimals`,
/// "n/a" where there is no number (a change from zero). One version for the window and the command line.
pub fn signed(x: f64, decimals: u8) -> String {
    if !x.is_finite() {
        return "n/a".to_string();
    }
    let t = fmt_num(x, decimals);
    if t.starts_with('-') || t.chars().all(|c| c == '0' || c == '.') {
        t
    } else {
        format!("+{t}")
    }
}

/// Whether `x` shows as a change at `decimals` (it does not when it rounds to nothing, or is no number).
pub fn shows_change(x: f64, decimals: u8) -> bool {
    x.is_finite()
        && fmt_num(x, decimals)
            .chars()
            .any(|c| ('1'..='9').contains(&c))
}

/// How two images' values for a map are compared (ICA-141).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Compare {
    /// The values themselves.
    #[default]
    Values,
    /// New minus old, in the unit shown (a temperature difference converts as a difference, not as a temperature).
    Difference,
    /// New against old, in percent of the old value as the definition keeps it.
    Percent,
}

/// `new` against `old` in percent of `old`: 0 when they are equal, None when `old` is 0 and `new` is not (a change from
/// nothing has no percentage). Percent of a value kept in the definition's own unit, so it does not depend on the units
/// shown (a percentage of a temperature in degrees Celsius is not one of the same temperature in Fahrenheit).
pub fn percent_change(old: f64, new: f64) -> Option<f64> {
    if new == old {
        Some(0.0)
    } else if old == 0.0 {
        None
    } else {
        Some((new - old) / old.abs() * 100.0)
    }
}

/// Table `t` compared (ICA-141): the layout and axes of `new` as `table` shows them, with `z` the cells' `mode`
/// (`Values`: new's values as shown; `Difference`: new minus old in the unit shown, a difference converted as one;
/// `Percent`: `percent_change`, NaN where there is none). `old` and `new` are two images read with the same definition.
pub fn compare(
    def: &Definition,
    old: &Rom,
    new: &Rom,
    t: &Table,
    customary: bool,
    mode: Compare,
) -> Result<ShownTable, DefError> {
    let mut shown = table(def, new, t, customary)?;
    if mode == Compare::Values {
        return Ok(shown);
    }
    let a = def.values(old, &t.z)?;
    let b = def.values(new, &t.z)?;
    shown.z = a
        .iter()
        .zip(&b)
        .map(|(ra, rb)| {
            ra.iter()
                .zip(rb)
                .map(|(o, n)| match mode {
                    Compare::Percent => percent_change(*o, *n).unwrap_or(f64::NAN),
                    _ => shown.values.to_shown_delta(n - o),
                })
                .collect()
        })
        .collect();
    Ok(shown)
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
    /// - "Boost" at 0x30, kPa absolute ("kPaA") one a step: 0, 50, 101, 255 kPa;
    /// - "Spark" at 0x40, in "deg" (an angle, not recognized): 10, 15 deg;
    /// - "Top speed" at 0x48, km/h ("kph") one a step, 0 to 119: 100 km/h;
    /// - "Fan on" at 0x50, a degree a step in "degC" (the stored number less 40, one decimal), 0 to 119 °C: 70 °C.
    fn fixture() -> (Definition, Rom) {
        let limited = |mut d: Data| {
            (d.min, d.max) = (Some(0.0), Some(119.0));
            d
        };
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
                table("Boost", Axis::Index(4), data(0x30, 4, "X", "kPaA", 0)),
                table("Spark", Axis::Index(2), data(0x40, 2, "X/2", "deg", 1)),
                table(
                    "Top speed",
                    Axis::Index(1),
                    limited(data(0x48, 1, "X", "kph", 0)),
                ),
                table(
                    "Fan on",
                    Axis::Index(1),
                    limited(data(0x50, 1, "X-40", "degC", 1)),
                ),
            ],
            ..Default::default()
        };
        let mut img = vec![0u8; 0x58];
        img[0x00..0x03].copy_from_slice(&[100, 112, 140]);
        img[0x10..0x13].copy_from_slice(&[100, 130, 160]);
        img[0x20..0x24].copy_from_slice(&[220, 221, 222, 223]);
        img[0x30..0x34].copy_from_slice(&[0, 50, 101, 255]);
        img[0x40..0x42].copy_from_slice(&[20, 30]);
        img[0x48] = 100;
        img[0x50] = 110;
        (def, Rom::new(img))
    }

    fn z(def: &Definition, title: &str) -> (Element, Data) {
        let e = def.element(title).unwrap().clone();
        let Kind::Table(t) = &e.kind else { panic!() };
        let d = t.z.clone();
        (e, d)
    }

    /// The common spellings are recognized; an angle, a percentage, units that could be something else, and a pressure
    /// that does not say absolute or gauge are not.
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
            ("kPa abs", "kPa abs"),
            ("kPa(a)", "kPa abs"),
            ("kPaA", "kPa abs"),
            ("kPa gauge", "kPa gauge"),
            ("kPa(g)", "kPa gauge"),
            ("kPaG", "kPa gauge"),
            ("bar(a)", "bar abs"),
            ("barg", "bar gauge"),
            ("Nm", "Nm"),
        ] {
            assert_eq!(recognize(text), Some(unit), "{text:?}");
        }
        for text in [
            "deg", "°", "c", "%", "rpm", "AFR", "nm", "NM", "mbar", "", "kPa", "kpa", "bar",
        ] {
            assert_eq!(recognize(text), None, "{text:?}");
        }
        assert!(converted("kPaA") && converted("degC") && !converted("kPa") && !converted("deg"));
    }

    /// ICA-141: a map 5 % higher over a block compares as 5.0 % there and 0 elsewhere; a difference in degrees converts
    /// as a difference (10 °C more is 18 °F more, not 50), and a speed's difference in km/h as mph.
    #[test]
    fn differences_and_percentages_compare_two_images() {
        let (def, old) = fixture();
        let (_, d) = z(&def, "Boost");
        let Kind::Table(t) = &def.element("Boost").unwrap().kind else {
            panic!()
        };
        // the third and fourth cells (101, 255) 5 % higher: 106 is 5.0495 %, so use exact 5 % on 100 -> 105
        let mut img = old.bytes().to_vec();
        img[0x31] = 100;
        let old = Rom::new(img.clone());
        img[0x31] = 105;
        let new = Rom::new(img);
        let pct = compare(&def, &old, &new, t, true, Compare::Percent).unwrap();
        assert_eq!(pct.z[0], [0.0, 5.0, 0.0, 0.0]);
        let diff = compare(&def, &old, &new, t, false, Compare::Difference).unwrap();
        assert_eq!(diff.z[0], [0.0, 5.0, 0.0, 0.0]);
        // psi: 5 kPa is 0.725 psi
        let diff = compare(&def, &old, &new, t, true, Compare::Difference).unwrap();
        assert!((diff.z[0][1] - 0.725).abs() < 1e-3, "{:?}", diff.z);
        assert_eq!(diff.z[0][0], 0.0);
        let vals = compare(&def, &old, &new, t, false, Compare::Values).unwrap();
        assert_eq!(vals.z[0][1], 105.0);
        let _ = d;

        // degrees: one a step in degC (X/2-40): 4 steps is 2 degC, 3.6 degF, never 35.6
        let Kind::Table(c) = &def.element("Coolant target").unwrap().kind else {
            panic!()
        };
        let mut img = new.bytes().to_vec();
        img[0x20] = 224;
        let hotter = Rom::new(img);
        let base = Rom::new(new.bytes().to_vec());
        let diff = compare(&def, &base, &hotter, c, true, Compare::Difference).unwrap();
        assert!(
            (diff.z[0][0] - 4.0 * 0.5 * 1.8).abs() < 1e-9,
            "{:?}",
            diff.z
        );
        // percent is of the value as the definition keeps it (70 degC -> 72 degC)
        let pct = compare(&def, &base, &hotter, c, true, Compare::Percent).unwrap();
        assert!((pct.z[0][0] - 2.0 / 70.0 * 100.0).abs() < 1e-9);
    }

    #[test]
    fn a_percentage_from_nothing_is_none_and_equal_is_zero() {
        assert_eq!(percent_change(0.0, 0.0), Some(0.0));
        assert_eq!(percent_change(0.0, 3.0), None);
        assert_eq!(percent_change(50.0, 50.0), Some(0.0));
        assert_eq!(percent_change(200.0, 190.0), Some(-5.0));
        assert_eq!(percent_change(-100.0, -90.0), Some(10.0));
    }

    /// ICA-142 review: a pressure is shown in psi only when the definition says absolute or gauge, and the unit shown
    /// says which (101 kPa absolute is 14.6 psia, not a "14.6 psi" that reads as boost); a plain "kPa" is left as it is.
    /// A plain "psi" typed is refused for it.
    #[test]
    fn a_pressure_says_absolute_or_gauge() {
        let (def, _) = fixture();
        let (_, d) = z(&def, "Boost");
        let abs = Shown::new(&d.units, true);
        assert_eq!(abs.unit, "psia");
        assert_eq!(abs.both(101.0, 0), "14.6 psia (101 kPa abs)");
        assert_eq!(Shown::new("kPa(g)", true).unit, "psig");
        assert_eq!(Shown::new("bar(a)", true).unit, "psia");
        let plain = Shown::new("kPa", true);
        assert!(!plain.converts());
        assert_eq!(plain.both(101.0, 0), "101 kPa");
        assert!((abs.read("14.7 psia", false, false, &d).unwrap() - 101.35).abs() < 0.01);
        let err = abs.read("14.7 psi", false, false, &d).unwrap_err();
        assert!(err.contains("not this map's unit"), "{err}");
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
        let op = Op::Set(sh.read("70", false, true, &d).unwrap());
        assert_eq!(sh.describe(&op, &d), "set to 70.0 mph (112.7 km/h)");
        let changes = def
            .edit_cells(&mut rom, &e, Block::new((0, 1), (0, 1)), &op)
            .unwrap();
        assert_eq!(changes.len(), 1);
        assert_eq!((changes[0].old, changes[0].new), (112.0, 113.0));
        assert_eq!(rom.bytes()[0x01], 113);
        assert_eq!(sh.both(changes[0].old, d.decimals), "69.6 mph (112 km/h)");
        assert_eq!(sh.both(changes[0].new, d.decimals), "70.2 mph (113 km/h)");
        // the same with the unit typed, either one
        assert!((sh.read("70 mph", false, true, &d).unwrap() - 112.654).abs() < 0.001);
        assert_eq!(sh.read("112.65km/h", false, true, &d).unwrap(), 112.65);
        // metric chosen: the value is km/h, as the definition gives it
        let metric = Shown::new(&d.units, false);
        assert!(!metric.converts());
        assert_eq!(metric.describe(&Op::Set(113.0), &d), "set to 113 km/h");
        assert_eq!(metric.both(113.0, 0), "113 km/h");
        assert_eq!(metric.read("113", false, true, &d).unwrap(), 113.0);
    }

    /// ICA-142 review: on the command line (`bare_shown` false) a bare number is refused for a map in a unit converted
    /// here, whatever the setting, naming the two ways to write it; a unit typed is what converts ("70mph"), and a
    /// bare number for a unit not converted is taken as it is.
    #[test]
    fn a_bare_number_on_the_command_line_needs_its_unit() {
        let (def, _) = fixture();
        let (_, d) = z(&def, "Speed");
        for customary in [true, false] {
            let sh = Shown::new(&d.units, customary);
            let err = sh.read("113", false, false, &d).unwrap_err();
            assert!(
                err.ends_with("name the unit: 113.0 mph or 181.9 km/h"),
                "{err}"
            );
            let err = sh.read("5", true, false, &d).unwrap_err();
            assert!(err.ends_with("name the unit: 5.0 mph or 8.0 km/h"), "{err}");
            assert!((sh.read("70mph", false, false, &d).unwrap() - 112.654).abs() < 0.001);
            assert_eq!(sh.read("113 km/h", false, false, &d).unwrap(), 113.0);
            assert!((sh.read("5 mph", true, false, &d).unwrap() - 8.047).abs() < 0.001);
        }
        let (_, c) = z(&def, "Coolant target");
        let sh = Shown::new(&c.units, true);
        let err = sh.read("200", false, false, &c).unwrap_err();
        assert!(err.ends_with("name the unit: 200.0 °F or 93.3 °C"), "{err}");
        assert!((sh.read("158F", false, false, &c).unwrap() - 70.0).abs() < 1e-9);
        let (_, spark) = z(&def, "Spark");
        assert_eq!(
            Shown::new(&spark.units, true)
                .read("12.5", false, false, &spark)
                .unwrap(),
            12.5
        );
    }

    /// ICA-142: a °F value typed into a map kept in half degrees C stores the nearest half degree: 158.5 °F is
    /// 70.28 °C, stored as 70.5 °C (nearer than 70.0), shown as 158.9 °F. An amount added in °F is a difference (9 °F is
    /// 5 °C, no offset). Review: a percentage of a unit with an offset is refused while it is shown converted, and is
    /// done for one with none (km/h shown as mph) and with metric shown.
    #[test]
    fn a_fahrenheit_edit_rounds_to_the_nearest_celsius_step() {
        let (def, mut rom) = fixture();
        let (e, d) = z(&def, "Coolant target");
        let sh = Shown::new(&d.units, true);
        assert_eq!((sh.unit.as_str(), sh.decimals(d.decimals)), ("°F", 1));
        let op = Op::Set(sh.read("158.5", false, true, &d).unwrap());
        let changes = def
            .edit_cells(&mut rom, &e, Block::new((0, 0), (0, 0)), &op)
            .unwrap();
        assert_eq!(changes[0].new, 70.5);
        assert_eq!(rom.bytes()[0x20], 221);
        assert_eq!(sh.text(changes[0].new, d.decimals), "158.9 °F");
        assert_eq!(sh.both(changes[0].new, d.decimals), "158.9 °F (70.5 °C)");
        assert_eq!(sh.both(70.0, 0), "158 °F (70 °C)");
        // 9 °F added to every cell is 5 °C each: 70.5, 70.5, 71.0, 71.5 to 75.5, 75.5, 76.0, 76.5
        let add = Op::Add(sh.read("9", true, true, &d).unwrap());
        assert_eq!(add, Op::Add(5.0));
        assert_eq!(sh.describe(&add, &d), "add 9.0 °F (5.0 °C)");
        def.edit_cells(&mut rom, &e, Block::whole(&d), &add)
            .unwrap();
        assert_eq!(def.values(&rom, &d).unwrap(), [[75.5, 75.5, 76.0, 76.5]]);
        // a difference typed in the definition's unit is taken as it is: 5 °C
        assert_eq!(sh.read("5 C", true, true, &d).unwrap(), 5.0);
        // scale: refused for °C shown as °F, done for km/h shown as mph and with metric shown; steps as they are
        let err = sh.check(&Op::Scale(110.0)).unwrap_err();
        assert_eq!(
            err,
            "scale works on the definition's °C values: switch to Metric to scale"
        );
        assert!(sh.check(&Op::Step(-2)).is_ok());
        assert!(Shown::new(&d.units, false).check(&Op::Scale(110.0)).is_ok());
        assert!(Shown::new("kph", true).check(&Op::Scale(110.0)).is_ok());
    }

    /// ICA-142 review: a value typed in the definition's own unit is taken as it is ("119 kph" against a maximum of 119 is
    /// 119, not 119 and a hair from a trip through mph), and the maximum as shown, typed back, is not refused: a value
    /// converted to just past a limit, by less than half the last digit shown, is taken at the limit. Further past, it
    /// is refused, the message in both units and its numbers not raw floats.
    #[test]
    fn a_limit_typed_back_is_not_refused_for_a_hair() {
        let (def, rom) = fixture();
        for title in ["Top speed", "Fan on"] {
            let (_, d) = z(&def, title);
            let sh = Shown::new(&d.units, true);
            let max_shown = fmt_num(sh.to_shown(119.0), sh.decimals(d.decimals));
            for text in [format!("119 {}", d.units), max_shown.clone()] {
                // 119 as typed; the maximum shown (73.9 mph, 246.2 °F) at most 119, and stored as 119
                let v = sh.read(&text, false, true, &d).unwrap();
                assert!(v <= 119.0, "{title}: {text} read as {v}");
                if text.ends_with(&d.units) {
                    assert_eq!(v, 119.0, "{title}: {text}");
                }
                let mut r = rom.clone();
                assert_eq!(
                    def.set(&mut r, &d, 0, 0, v).unwrap(),
                    119.0,
                    "{title}: {text}"
                );
            }
            // the value box's own path, the cell's shown value kept in full: the limit back within a float's hair,
            // and a stored value past it by more stays past (119.02 against 119), to be refused as with metric
            assert_eq!(sh.own_value(sh.to_shown(119.0) + 1e-9, &d), 119.0);
            assert!(sh.own_value(sh.to_shown(119.0) + 0.2, &d) > 119.0);
            assert!(sh.own_value(sh.to_shown(119.02), &d) > 119.0);
        }
        // a value typed past the limit that shows as the limit shown is taken as the limit, and says so; one that shows
        // past it is not
        let (_, d) = z(&def, "Fan on");
        let sh = Shown::new(&d.units, true);
        let r = sh.reading("246.24", false, true, &d).unwrap();
        assert_eq!((r.value, r.at_limit), (119.0, Some(119.0)));
        assert_eq!(
            sh.at_limit_note(&r, &d).as_deref(),
            Some("taken as the limit, 119 °C")
        );
        let r = sh.reading("246.26", false, true, &d).unwrap();
        assert!(r.value > 119.0 && r.at_limit.is_none(), "{r:?}");
        // past the limit by more than the last digit shown: refused, in both units
        let (_, d) = z(&def, "Fan on");
        let sh = Shown::new(&d.units, true);
        let v = sh.read("250", false, true, &d).unwrap();
        let mut r = rom.clone();
        let why = def.set(&mut r, &d, 0, 0, v).unwrap_err().to_string();
        assert_eq!(
            why,
            "121.1111 is outside the definition's limits (0 to 119)"
        );
        assert_eq!(
            sh.refused(&Op::Set(v), &d, &why),
            "set to 250.0 °F (121.1 °C): 121.1111 is outside the definition's limits (0 to 119) (the limits in °F: \
             32.0 to 246.2)"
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
                let own = sh.read(&text, false, true, &d).unwrap();
                let stored = def.set(&mut r, &d, 0, 0, own).unwrap();
                assert_eq!(
                    stored, v,
                    "{title}: {v} {} shown as {text} {}",
                    d.units, sh.unit
                );
                assert_eq!(fmt_num(sh.to_shown(stored), dec), text, "{title}");
            }
        }
    }

    /// ICA-142: a unit Icarus does not recognize is shown, read and described as the definition gives it, whatever the
    /// units chosen; another unit typed after a value is refused.
    #[test]
    fn an_unrecognized_unit_is_left_as_it_is() {
        let (def, rom) = fixture();
        let (_, d) = z(&def, "Spark");
        for unit in ["deg", "°", "%", "AFR", "", "kPa"] {
            let sh = Shown::new(unit, true);
            assert!(!sh.converts(), "{unit:?}");
            assert_eq!(sh.unit, unit);
            assert_eq!((sh.to_shown(12.5), sh.to_own(12.5)), (12.5, 12.5));
            assert_eq!(sh.decimals(1), 1);
            assert_eq!(sh.read("12.5", false, true, &d).unwrap(), 12.5);
            assert_eq!(sh.read("1.5", true, true, &d).unwrap(), 1.5);
            assert!(sh.check(&Op::Scale(110.0)).is_ok());
        }
        let sh = Shown::new(&d.units, true);
        assert_eq!(sh.describe(&Op::Set(12.5), &d), Op::Set(12.5).describe(&d));
        assert_eq!(sh.both(12.5, 1), "12.5 deg");
        assert_eq!(sh.read("12.5 deg", false, true, &d).unwrap(), 12.5);
        let err = sh.read("12.5 °F", false, true, &d).unwrap_err();
        assert!(
            err.contains("not this map's unit") && err.contains("in deg"),
            "{err}"
        );
        assert!(sh.read("twelve", false, true, &d).is_err());
        assert!(sh.read("NaN", false, true, &d).is_err());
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
    /// copied while °F are shown and pasted back changes no cell. Review: text with an empty unit field is refused for
    /// a map in a unit converted here, whatever the setting (a grid typed as shown, in °F, would be stored as °C);
    /// for a map in a unit not converted, an empty field is the map's unit as before.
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
        // no unit named: refused for this map, with the unit to name
        let err = def
            .from_tsv(&rom, t, &text.replacen("degC", "", 1))
            .unwrap_err()
            .to_string();
        assert!(err.ends_with("name the unit: degC"), "{err}");
        let (_, spark) = z(&def, "Spark");
        let Kind::Table(s) = &def.element("Spark").unwrap().kind else {
            panic!()
        };
        assert_eq!(spark.units, "deg");
        let text = def.tsv(&rom, s, Block::whole(&s.z)).unwrap();
        assert!(def.from_tsv(&rom, s, &text.replacen("deg", "", 1)).is_ok());
    }

    #[test]
    fn differences_are_signed_and_every_conversion_is_affine() {
        assert_eq!(signed(5.0, 1), "+5.0");
        assert_eq!(signed(-2.04, 1), "-2.0");
        assert_eq!(signed(0.001, 1), "0.0");
        assert_eq!(signed(f64::NAN, 1), "n/a");
        assert!(shows_change(0.06, 1) && !shows_change(0.04, 1) && !shows_change(f64::NAN, 1));
        for unit in [
            "degC",
            "km/h",
            "kPa abs",
            "kPa gauge",
            "bar abs",
            "bar gauge",
            "km",
            "L/h",
            "Nm",
        ] {
            let c = Conv::of(unit).unwrap_or_else(|| panic!("{unit}"));
            for v in [-40.0, 0.0, 12.5, 500.0] {
                let linear = v * c.scale + c.offset;
                assert!(
                    (c.to_customary(v) - linear).abs() < 1e-6 * (1.0 + linear.abs()),
                    "{unit} at {v}"
                );
            }
        }
    }
}
