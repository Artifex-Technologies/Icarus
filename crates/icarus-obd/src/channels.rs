//! Values of my own, worked out by a formula from ones the vehicle gives (ICA-293): boost from two pressures, say. They
//! are kept in `channels.toml` in Icarus's config folder, for every vehicle, a plain file I can edit by hand:
//!
//! ```toml
//! [[channel]]
//! name = "Boost"
//! unit = "psi"
//! formula = "({0B} - {33}) * 0.1450377"
//! ```
//!
//! In braces: a standard value by its number in hex, in the vehicle's own metric units, or a column of a recording by its
//! name ("{Boost pressure sensor}"), a derived value and a channel listed earlier included. The rest is numbers and the
//! signs `+ - * / ^ ( )`. A recording reads its values in turn, so each is used for `HOLD_S` after it was read
//! (barometric pressure for `derived::BARO_HOLD_S`). A channel with an input that is missing has no value and says which
//! one; it never works with a made-up number. Only arithmetic on values already read: nothing is sent.

use crate::derived::BARO_HOLD_S;
use crate::drivelog::Series;
use icarus_core::expr::Expr;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The file in Icarus's config folder.
pub const FILE: &str = "channels.toml";
/// How long (seconds) a reading is used in the rows after it.
pub const HOLD_S: f64 = 2.0;

const HEAD: &str = "# Icarus: values of my own, worked out by formula (icarus channels). In braces: a standard value by its\n\
# number in hex ({0B}), or a recording's column by its name ({Boost pressure sensor}).\n";

/// A channel as it is kept.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Channel {
    pub name: String,
    #[serde(default)]
    pub unit: String,
    pub formula: String,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Kept {
    #[serde(default)]
    channel: Vec<Channel>,
}

/// A value a formula takes.
#[derive(Clone, Debug, PartialEq)]
pub enum Input {
    /// A standard value.
    Pid(u8),
    /// A recording's column.
    Named(String),
}

impl Input {
    /// "Intake manifold pressure (0B)", or the column's name.
    pub fn words(&self) -> String {
        match self {
            Input::Pid(p) => format!(
                "{} ({p:02X})",
                crate::j1979::pid(*p).map_or("a value Icarus does not know", |d| d.name)
            ),
            Input::Named(n) => n.clone(),
        }
    }
}

/// A channel with its formula read.
#[derive(Clone, Debug)]
pub struct Ready {
    pub channel: Channel,
    pub inputs: Vec<Input>,
    expr: Expr,
}

fn has_x(e: &Expr) -> bool {
    match e {
        Expr::X => true,
        Expr::Num(_) | Expr::Var(_) => false,
        Expr::Neg(a) => has_x(a),
        Expr::Bin(_, a, b) => has_x(a) || has_x(b),
    }
}

/// The name the formula reader knows input `i` by.
fn var(i: usize) -> String {
    format!("V{i}")
}

impl Channel {
    /// Its name as a recording's column has it: "Boost [psi]".
    pub fn column(&self) -> String {
        if self.unit.is_empty() {
            self.name.clone()
        } else {
            format!("{} [{}]", self.name, self.unit)
        }
    }

    /// Reads the formula; an error says what is wrong with the channel.
    pub fn ready(&self) -> Result<Ready, String> {
        let bad = |why: String| format!("channel \"{}\": {why}", self.name);
        let plain = |s: &str| {
            !s.contains(['"', ',', '[', ']', '{', '}']) && !s.chars().any(char::is_control)
        };
        if self.name.trim().is_empty() || self.name.chars().count() > 60 || !plain(&self.name) {
            return Err(bad(
                "a name is 1 to 60 characters, with no quote, comma or bracket".into(),
            ));
        }
        if self.unit.chars().count() > 12 || !plain(&self.unit) {
            return Err(bad(
                "a unit is at most 12 characters, with no quote, comma or bracket".into(),
            ));
        }
        let mut inputs: Vec<Input> = Vec::new();
        let mut text = String::new();
        let mut rest = self.formula.as_str();
        while let Some(at) = rest.find('{') {
            let (before, inside) = (&rest[..at], &rest[at + 1..]);
            let end = inside
                .find('}')
                .ok_or_else(|| bad("a { without its }".into()))?;
            let word = inside[..end].trim();
            if word.is_empty() || word.contains('{') {
                return Err(bad("nothing between { and }".into()));
            }
            // two hex digits are a standard value; a column so named cannot be taken for one
            let input = match u8::from_str_radix(word, 16) {
                Ok(p) if word.len() == 2 => {
                    if crate::j1979::pid(p).is_none() {
                        return Err(bad(format!(
                            "Icarus does not know standard value {p:02X} (icarus obd pids lists what it knows)"
                        )));
                    }
                    Input::Pid(p)
                }
                _ => Input::Named(word.to_string()),
            };
            let i = inputs.iter().position(|x| *x == input).unwrap_or_else(|| {
                inputs.push(input);
                inputs.len() - 1
            });
            text.push_str(before);
            // in parentheses, so {0B}{33} or 2{0B} is a mistake and not another number
            text.push_str(&format!("({})", var(i)));
            rest = &inside[end + 1..];
        }
        text.push_str(rest);
        if inputs.is_empty() {
            return Err(bad(
                "its formula takes no value: name one in braces, as {0B}".into(),
            ));
        }
        let names: Vec<String> = (0..inputs.len()).map(var).collect();
        let known: Vec<&str> = names.iter().map(String::as_str).collect();
        // a V0 typed by hand is not an input
        if self.formula_words().iter().any(|w| !w.is_empty()) {
            return Err(bad(format!(
                "\"{}\" is not a number: a value goes in braces",
                self.formula_words()
                    .into_iter()
                    .find(|w| !w.is_empty())
                    .unwrap_or_default()
            )));
        }
        let expr = Expr::parse_with(&text, &known).map_err(|_| {
            bad(format!(
                "the formula {:?} does not read: numbers, values in braces and + - * / ^ ( )",
                self.formula
            ))
        })?;
        if has_x(&expr) {
            return Err(bad("a value goes in braces, as {0B}, not X".into()));
        }
        Ok(Ready {
            channel: self.clone(),
            inputs,
            expr,
        })
    }

    /// The words outside the braces that are not numbers (an exponent's e is part of its number).
    fn formula_words(&self) -> Vec<String> {
        let mut outside = String::new();
        let mut inside = false;
        for c in self.formula.chars() {
            match c {
                '{' => inside = true,
                '}' => {
                    inside = false;
                    outside.push(' ');
                }
                c if !inside => outside.push(c),
                _ => {}
            }
        }
        outside
            .split(|c: char| !(c.is_alphanumeric() || c == '.' || c == '_'))
            .filter(|w| w.starts_with(|c: char| c.is_alphabetic() || c == '_'))
            .map(str::to_string)
            .collect()
    }
}

impl Ready {
    /// Its value from its inputs' (`get`), or the inputs that are missing. No inputs missing and no number either (a
    /// division by zero) is Ok(None).
    pub fn value(&self, get: &dyn Fn(&Input) -> Option<f64>) -> Result<Option<f64>, Vec<&Input>> {
        let mut bound = Vec::new();
        let mut missing = Vec::new();
        for (i, input) in self.inputs.iter().enumerate() {
            match get(input).filter(|v| v.is_finite()) {
                Some(v) => bound.push((var(i), v)),
                None => missing.push(input),
            }
        }
        if !missing.is_empty() {
            return Err(missing);
        }
        Ok(Some(self.expr.bind(&bound).eval(0.0)).filter(|v| v.is_finite()))
    }
}

/// The channels file, in Icarus's config folder.
pub fn file() -> Option<PathBuf> {
    Some(crate::vehicles::user_dir()?.parent()?.join(FILE))
}

/// The channels kept in `path`: none when there is no file; one that does not read is an error that says why.
pub fn load(path: &Path) -> Result<Vec<Ready>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let kept: Kept =
        toml::from_str(&text).map_err(|e| format!("{}: {}", path.display(), e.message()))?;
    check(&kept.channel).map_err(|e| format!("{}: {e}", path.display()))
}

/// The channels kept for this user (`file`); none without a home folder.
pub fn mine() -> Result<Vec<Ready>, String> {
    file().map_or(Ok(Vec::new()), |p| load(&p))
}

fn check(list: &[Channel]) -> Result<Vec<Ready>, String> {
    for (i, c) in list.iter().enumerate() {
        if list[..i]
            .iter()
            .any(|o| o.name.eq_ignore_ascii_case(&c.name))
        {
            return Err(format!("there are two channels named \"{}\"", c.name));
        }
    }
    list.iter().map(Channel::ready).collect()
}

/// Changes the channels in `path`: read, changed, checked and written back whole. A file that does not read is refused,
/// not replaced.
pub fn update(
    path: &Path,
    change: impl FnOnce(&mut Vec<Channel>) -> Result<(), String>,
) -> Result<Vec<Ready>, String> {
    let mut list: Vec<Channel> = load(path)?.into_iter().map(|r| r.channel).collect();
    change(&mut list)?;
    let ready = check(&list)?;
    let body = toml::to_string(&Kept { channel: list }).map_err(|e| e.to_string())?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    crate::vehicles::write_replacing(path, &format!("{HEAD}\n{body}"))?;
    Ok(ready)
}

/// Takes the channel `name` out of a list.
pub fn remove(list: &mut Vec<Channel>, name: &str) -> Result<(), String> {
    let n = list.len();
    list.retain(|c| !c.name.eq_ignore_ascii_case(name.trim()));
    if list.len() == n {
        Err(format!("no channel named \"{name}\""))
    } else {
        Ok(())
    }
}

/// The recording's column an input is read from, one with readings. A name is the column's whole name, with its unit or
/// without; when none is, the only one that holds it.
fn column(s: &Series, input: &Input) -> Option<usize> {
    let has = |c: &usize| s.cols[*c].iter().any(Option::is_some);
    let bare = |n: &str| n.rsplit_once(" [").map_or(n, |x| x.0).to_lowercase();
    match input {
        Input::Pid(p) => {
            let d = crate::j1979::pid(*p)?;
            let want = format!("{} [{}]", d.name, d.unit);
            s.names
                .iter()
                .position(|n| n.eq_ignore_ascii_case(&want))
                .filter(has)
        }
        Input::Named(name) => {
            let want = name.to_lowercase();
            let all = || (0..s.names.len()).filter(has);
            if let Some(c) =
                all().find(|&c| s.names[c].to_lowercase() == want || bare(&s.names[c]) == want)
            {
                return Some(c);
            }
            let mut some = all().filter(|&c| s.names[c].to_lowercase().contains(&want));
            some.next().filter(|_| some.next().is_none())
        }
    }
}

/// A recording with the channels added as columns, and a line for each that could not be worked out, saying what it
/// lacks. One that rests on a value not known to be right on the vehicle is marked so too (ICA-277).
pub fn extended(mut s: Series, channels: &[Ready]) -> (Series, Vec<String>) {
    let mut said = Vec::new();
    for ch in channels {
        let cols: Vec<Option<usize>> = ch.inputs.iter().map(|i| column(&s, i)).collect();
        let missing: Vec<String> = ch
            .inputs
            .iter()
            .zip(&cols)
            .filter(|(_, c)| c.is_none())
            .map(|(i, _)| i.words())
            .collect();
        if !missing.is_empty() {
            said.push(not_worked_out(&ch.channel.name, &missing));
            continue;
        }
        let mut last: Vec<Option<(f64, f64)>> = vec![None; cols.len()];
        let values: Vec<Option<f64>> = (0..s.t.len())
            .map(|i| {
                for (l, c) in last.iter_mut().zip(cols.iter().flatten()) {
                    if let Some(v) = s.cols[*c][i] {
                        *l = Some((s.t[i], v));
                    }
                }
                ch.value(&|input| {
                    let k = ch.inputs.iter().position(|x| x == input)?;
                    let hold = if *input == Input::Pid(0x33) {
                        BARO_HOLD_S
                    } else {
                        HOLD_S
                    };
                    last[k].filter(|(t, _)| s.t[i] - t <= hold).map(|x| x.1)
                })
                .ok()
                .flatten()
            })
            .collect();
        let name = ch.channel.column();
        if cols.iter().flatten().any(|c| !s.mark(*c).is_empty()) {
            s.unverified.push(name.clone());
        }
        s.names.push(name);
        s.cols.push(values);
    }
    (s, said)
}

/// "Boost: not worked out: Barometric pressure (33) is missing."
pub fn not_worked_out(name: &str, missing: &[String]) -> String {
    format!(
        "{name}: not worked out: {} {} missing",
        missing.join(", "),
        if missing.len() == 1 { "is" } else { "are" }
    )
}

/// The channels of a recording as `extended` gives them, in lines: each one's range and mean, or what it lacks.
pub fn words(s: &Series, channels: &[Ready]) -> String {
    let (s, said) = extended(s.clone(), channels);
    let mut o = String::new();
    for ch in channels {
        let name = ch.channel.column();
        let Some(c) = s.names.iter().rposition(|n| *n == name) else {
            continue;
        };
        let v: Vec<f64> = s.cols[c].iter().flatten().copied().collect();
        let label = format!("{}{}", ch.channel.name, s.mark(c));
        if v.is_empty() {
            o += &format!("{label}: no moment had all its values close enough together.\n");
            continue;
        }
        let lo = v.iter().copied().fold(f64::INFINITY, f64::min);
        let hi = v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let mean = v.iter().sum::<f64>() / v.len() as f64;
        o += &format!(
            "{label}: {lo:.2} to {hi:.2} {}, mean {mean:.2} (mine: {})\n",
            ch.channel.unit, ch.channel.formula
        );
    }
    for l in said {
        o += &format!("{l}.\n");
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ch(name: &str, unit: &str, formula: &str) -> Channel {
        Channel {
            name: name.into(),
            unit: unit.into(),
            formula: formula.into(),
        }
    }

    fn boost() -> Ready {
        ch("Boost", "kPa", "{0B} - {33}").ready().unwrap()
    }

    /// Manifold pressure in rows 0 and 2, barometric pressure in row 0 only, then a gap longer than `HOLD_S`. By hand:
    /// 180 - 100, the same held a second later, 150 - 100, and nothing once the manifold reading is too old.
    #[test]
    fn boost_is_worked_out_and_held_between_readings() {
        let map = crate::j1979::pid(0x0B).unwrap();
        let baro = crate::j1979::pid(0x33).unwrap();
        let log = format!(
            "time_s,\"{} [{}]\",\"{} [{}]\"\n0.0,180,100\n1.0,,\n2.0,150,\n60.0,,\n61.0,90,\n",
            map.name, map.unit, baro.name, baro.unit
        );
        let s = crate::drivelog::series(&log).unwrap();
        let twice = ch("Twice boost", "", "2 * {Boost}").ready().unwrap();
        let (s, said) = extended(s, &[boost(), twice]);
        assert!(said.is_empty(), "{said:?}");
        assert_eq!(s.names[2..], ["Boost [kPa]", "Twice boost"]);
        assert_eq!(
            s.cols[2],
            [Some(80.0), Some(80.0), Some(50.0), None, Some(-10.0)]
        );
        assert_eq!(s.cols[3][2], Some(100.0), "a channel made of another");
        let w = words(&crate::drivelog::series(&log).unwrap(), &[boost()]);
        assert!(
            w.starts_with("Boost: -10.00 to 80.00 kPa, mean 50.00"),
            "{w}"
        );
    }

    /// A missing input is named, and no column appears; one with a column but no reading is missing too.
    #[test]
    fn a_missing_input_is_named() {
        let map = crate::j1979::pid(0x0B).unwrap();
        let baro = crate::j1979::pid(0x33).unwrap();
        let log = format!(
            "time_s,\"{} [{}]\",\"{} [{}]\"\n0.0,180,\n",
            map.name, map.unit, baro.name, baro.unit
        );
        let (s, said) = extended(crate::drivelog::series(&log).unwrap(), &[boost()]);
        assert_eq!(s.names.len(), 2);
        assert_eq!(
            said,
            [format!(
                "Boost: not worked out: {} (33) is missing",
                baro.name
            )]
        );
        let live = boost();
        let lacks = live
            .value(&|i| (*i == Input::Pid(0x0B)).then_some(180.0))
            .unwrap_err();
        assert_eq!(lacks, [&Input::Pid(0x33)]);
    }

    /// A column by its name: whole, or the only one holding the words; two that hold them are neither. What rests on an
    /// unverified value is unverified.
    #[test]
    fn a_column_is_found_by_its_name_or_not_at_all() {
        let mut s = crate::drivelog::series(
            "time_s,\"Oil pressure [kPa]\",\"Oil pressure, wanted [kPa]\",\"Fuel rail [kPa]\"\n0.0,300,310,400\n",
        )
        .unwrap();
        s.unverified = vec!["Fuel rail [kPa]".into()];
        let one = |f: &str| {
            let (s, said) = extended(s.clone(), &[ch("A", "", f).ready().unwrap()]);
            (
                s.cols.get(3).and_then(|c| c[0]),
                said.len(),
                s.unverified.len(),
            )
        };
        assert_eq!(one("{oil pressure}"), (Some(300.0), 0, 1));
        assert_eq!(one("{wanted} - {Oil pressure}"), (Some(10.0), 0, 1));
        assert_eq!(one("{oil}"), (None, 1, 1), "two hold it");
        assert_eq!(one("{fuel rail}"), (Some(400.0), 0, 2));
    }

    #[test]
    fn a_formula_that_does_not_read_says_why() {
        for (f, why) in [
            ("14.7", "takes no value"),
            ("{0B} - X", "\"X\" is not a number"),
            ("{0B} - V0", "\"V0\" is not a number"),
            ("{0B} -", "does not read"),
            ("2{0B}", "does not read"),
            ("{0B", "without its }"),
            ("{}", "nothing between"),
            ("{02} * 2", "does not know standard value 02"),
        ] {
            let e = ch("A", "", f).ready().unwrap_err();
            assert!(e.contains(why), "{f}: {e}");
        }
        assert!(ch("A, b", "", "{0B}").ready().is_err());
        let half = ch("A", "", "{0B} * 5e-1").ready().unwrap();
        assert_eq!(half.value(&|_| Some(3.0)), Ok(Some(1.5)));
        let over = ch("A", "", "1 / {0B}").ready().unwrap();
        assert_eq!(
            over.value(&|_| Some(0.0)),
            Ok(None),
            "no number, not infinity"
        );
    }

    /// Kept and read back; two of one name, a bad formula and a file that does not read are refused, the file as it was.
    #[test]
    fn channels_are_kept_in_a_file() {
        let dir = crate::TestDir::new("channels");
        let path = dir.join(FILE);
        assert!(load(&path).unwrap().is_empty());
        let add = |c: Channel| {
            update(&path, |l| {
                l.push(c);
                Ok(())
            })
        };
        add(ch("Boost", "psi", "({0B} - {33}) * 0.1450377")).unwrap();
        assert_eq!(load(&path).unwrap()[0].channel.unit, "psi");
        let was = std::fs::read(&path).unwrap();
        assert!(add(ch("boost", "", "{0B}")).unwrap_err().contains("two"));
        assert!(add(ch("Bad", "", "{0B} +")).is_err());
        assert!(update(&path, |l| remove(l, "nothing")).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), was);
        assert!(update(&path, |l| remove(l, "BOOST")).unwrap().is_empty());
        std::fs::write(&path, "[[channel]]\nname = 5\n").unwrap();
        assert!(add(ch("Boost", "", "{0B}")).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"[[channel]]\nname = 5\n");
    }
}
