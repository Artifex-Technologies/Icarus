//! OBDb signal sets (github.com/OBDb: `signalsets/v3/default.json` in a vehicle's repository), imported from a file the
//! user downloaded. OBDb's data is CC BY-SA 4.0: Icarus ships none of it, only reads the user's copy, and the attribution
//! goes with every value imported.
//!
//! This reads the JSON loosely (fields it does not know are counted, not refused) and keeps only commands on services 21
//! and 22, never on 7DF. `icarus-obd` checks every request again when the set is loaded. Each value is checked as it is
//! added (`check_value`), so a bad signal leaves out only itself; a bad command (its header, identifier, years) leaves out
//! only that command. Everything left out is listed with the reason.
//!
//! How OBDb's fields become Icarus's (checked against OBDb's own reference decoder):
//!
//! | OBDb | Icarus |
//! | --- | --- |
//! | the repository folder `Make-Model` | `set.make` (the first word, or two for makes such as Mercedes-Benz) and `set.models` (the rest, as one phrase: `Ford-F-150` is the model "F 150") |
//! | `hdr`, `rax`, `eax`, `tst` | `module.tx`, `module.rx` (tx + 8 when not given, noted), `module.ext`, `module.tester` |
//! | `cmd {"22": "1F01"}` / `{"21": "05"}` | `request.service`, `request.ident`; any other service, and 7DF, are left out |
//! | `freq`, `tmo` (units of 4 ms), `din` | `every`, `timeout_ms`, `needs_session` ("10 <din>": never sent) |
//! | `filter`, `dbgfilter`, `dbg` | `years`, `unverified` (`dbg`: every year) |
//! | `fmt.bix`, `len`, `blsb`, `sign` | `byte` = bix / 8, `bit` = bix % 8, `bits`, `order = "lsb-bytes"`, `signed` |
//! | `fmt.mul`, `div`, `add`, `min`, `max`, `nullmin`, `nullmax` | the same names (`min` is 0 when only `max` is given), `null_below`, `null_above` |
//! | `fmt.unit`, `fmt.map` | `unit` (OBDb's word in Icarus's terms), or `kind = "state"` with `states` |
//!
//! A year filter `{from, to, years}`: from < to is the range from-to; from >= to wraps (every year up to `to`, and every
//! year from `from` on); `from` or `to` alone is open on the other side; `years` adds single years. A year that is not a
//! year (above 9999) leaves the command out rather than widening its range.
//!
//! A signal found wrong on a vehicle is corrected as it is imported (`CORRECTIONS`: the repository, its header, id and
//! OBDb's unit word, what is done and how it was checked): read in the unit checked on the vehicle, or, where only OBDb's
//! unit word is known to be wrong, a plain number marked unchecked; the import lists the two apart. Once OBDb gives it
//! another unit word, it is imported as OBDb has it. A command whose answer is laid out differently from what OBDb says
//! (`LAYOUTS`) has its values replaced or added to the same way, for as long as OBDb's signals for it are the ones checked.

use super::{
    sha256_hex, validate, Ids, Imported, ModuleDef, ModuleHead, Order, RequestDef, SetInfo, Source,
    ValueDef, ValueKind, Years, FORMAT,
};
use serde_json::{Map, Value};
use std::collections::BTreeMap;

pub const LICENSE: &str = "CC-BY-SA-4.0";
pub const ATTRIBUTION: &str = "signal data: OBDb (github.com/OBDb), CC BY-SA 4.0";

/// What the command line knows that the file does not.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// The path the file was read from (it names the vehicle: `.../Toyota-Tacoma/signalsets/v3/default.json`).
    pub path: String,
    /// `--name`: the set's name.
    pub name: Option<String>,
    /// `--make`: the vehicle profile it is for.
    pub make: Option<String>,
    /// Today, for `source.imported` (YYYY-MM-DD).
    pub today: String,
}

/// The repository folder in a path (the one before `signalsets`), and the path from it on.
fn repo_of(path: &str) -> Option<(String, String)> {
    let parts: Vec<&str> = path.split(['/', '\\']).filter(|p| !p.is_empty()).collect();
    let i = parts.iter().position(|p| *p == "signalsets")?;
    let repo = parts.get(i.checked_sub(1)?)?;
    Some((repo.to_string(), parts[i - 1..].join("/")))
}

/// `2016-2023.json` -> [[2016, 2023]]; `default.json` -> every year.
fn file_years(path: &str) -> Years {
    let base = path.rsplit(['/', '\\']).next().unwrap_or("");
    let stem = base.strip_suffix(".json").unwrap_or(base);
    match stem.split_once('-') {
        Some((a, b)) => match (a.parse::<u16>(), b.parse::<u16>()) {
            (Ok(a), Ok(b)) if a <= b && a > 1900 => vec![[a, b]],
            _ => vec![],
        },
        None => vec![],
    }
}

fn hex_of(v: Option<&Value>) -> Option<Result<u32, String>> {
    let s = v?.as_str()?;
    Some(u32::from_str_radix(s.trim(), 16).map_err(|_| format!("{s:?} is not hex")))
}

/// The most a year may be (9999 stands for "on", open-ended).
const LAST_YEAR: u16 = 9999;

/// A year from a filter, if it is one: Err when it is given but is not a year.
fn year_of(v: Option<&Value>, what: &str) -> Result<Option<u16>, String> {
    let Some(v) = v else { return Ok(None) };
    v.as_u64()
        .and_then(|y| u16::try_from(y).ok())
        .filter(|y| *y <= LAST_YEAR)
        .map(Some)
        .ok_or_else(|| format!("year filter: {what} {v} is not a year"))
}

/// An OBDb year filter `{from, to, years[]}` as inclusive ranges (a from at or after to wraps: see the module notes).
/// Err when a year in it is not one: dropping it would widen the range, so the command is left out instead.
pub fn filter_years(f: &Map<String, Value>) -> Result<Years, String> {
    let from = year_of(f.get("from"), "from")?;
    let to = year_of(f.get("to"), "to")?;
    let mut out = match (from, to) {
        (Some(a), Some(b)) if a < b => vec![[a, b]],
        (Some(a), Some(b)) => vec![[0, b], [a, 9999]],
        (Some(a), None) => vec![[a, 9999]],
        (None, Some(b)) => vec![[0, b]],
        (None, None) => vec![],
    };
    if let Some(ys) = f.get("years").and_then(|y| y.as_array()) {
        for y in ys {
            let y = year_of(Some(y), "years")?.unwrap_or(0);
            out.push([y, y]);
        }
    }
    Ok(out)
}

/// What an OBDb unit word becomes: (Icarus unit, kind, states, note).
type UnitOf = (
    String,
    Option<ValueKind>,
    Option<BTreeMap<String, String>>,
    Option<String>,
);

/// OBDb's unit word in Icarus's terms.
fn unit(word: &str) -> UnitOf {
    let two = |a: &str, b: &str| {
        Some(BTreeMap::from([
            ("0".to_string(), a.to_string()),
            ("1".to_string(), b.to_string()),
        ]))
    };
    let assumed = Some("order of on/off assumed: the first word read as 0".to_string());
    let u = match word {
        "celsius" => "°C",
        "fahrenheit" => "°F",
        "kilometersPerHour" => "km/h",
        "kilometers" => "km",
        "kilopascal" => "kPa",
        "psi" => "psi",
        "bars" => "bar",
        "rpm" => "rpm",
        "percent" => "%",
        "volts" => "V",
        "amps" => "A",
        "milliamps" => "mA",
        "ampereHours" => "Ah",
        "degrees" => "°",
        "seconds" => "s",
        "milliseconds" => "ms",
        "minutes" => "min",
        "hours" => "h",
        "liters" => "L",
        "gramsPerSecond" => "g/s",
        "newtonMeters" => "Nm",
        "metersPerSecondSquared" => "m/s²",
        "gravity" => "g",
        "millimeters" => "mm",
        "scalar" | "unknown" | "normal" | "" => "",
        "hex" => return (String::new(), Some(ValueKind::Hex), None, None),
        "ascii" => return (String::new(), Some(ValueKind::Text), None, None),
        "offon" => {
            return (
                String::new(),
                Some(ValueKind::State),
                two("off", "on"),
                assumed,
            )
        }
        "noyes" => {
            return (
                String::new(),
                Some(ValueKind::State),
                two("no", "yes"),
                assumed,
            )
        }
        "onoff" => {
            return (
                String::new(),
                Some(ValueKind::State),
                two("on", "off"),
                assumed,
            )
        }
        "yesno" => {
            return (
                String::new(),
                Some(ValueKind::State),
                two("yes", "no"),
                assumed,
            )
        }
        other => {
            return (
                other.to_string(),
                None,
                None,
                Some(format!("unit {other:?} kept as given")),
            )
        }
    };
    (u.to_string(), None, None, None)
}

/// A correction to one OBDb signal, found wrong on a vehicle: the signal as OBDb gives it (the repository's folder, its
/// command's header, its id and its unit word), what Icarus does instead, and how that was found out. It holds only while
/// OBDb still gives that unit word: once OBDb corrects the signal, it is imported as OBDb has it.
#[derive(Clone, Copy, Debug)]
pub struct Correction {
    /// The OBDb repository the set is from (its folder in the file's path, `Toyota-Tacoma`; any case).
    pub repo: &'static str,
    pub hdr: u32,
    pub id: &'static str,
    /// OBDb's `fmt.unit`, as written.
    pub given: &'static str,
    pub fix: Fix,
    /// The source: how it was checked, and what is still not known.
    pub why: &'static str,
}

/// What a correction does to a value. The formula stays OBDb's either way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fix {
    /// The unit, checked on a vehicle: the value is read in it.
    Unit(&'static str),
    /// OBDb's unit word is wrong, and the right unit and the scale are not known: a plain number, marked unchecked.
    Unchecked,
}

/// The OBDb signals Icarus corrects as it imports them (ICA-82). Each one was checked on a vehicle and a guess never goes
/// in: where only the unit word is known to be wrong, the value is marked unchecked, not given a unit.
pub const CORRECTIONS: &[Correction] = &[
    Correction {
        repo: "Toyota-Tacoma",
        hdr: 0x7E0,
        id: "TACOMA_ODO",
        given: "kilometers",
        fix: Fix::Unit("mi"),
        why: "the odometer counts in the instrument cluster's unit: on my truck, whose cluster counts miles, the raw value \
              is the miles the cluster shows (checked at the truck, 2026-11-25), and read as kilometers it showed 0.62 of \
              them. This correction is for a cluster in miles: a cluster set to kilometers probably counts kilometers \
              (not checked)",
    },
    Correction {
        repo: "Toyota-Tacoma",
        hdr: 0x700,
        id: "TACOMA_FUEL_PUMP_DUTY_RATIO",
        given: "kilopascal",
        fix: Fix::Unchecked,
        why: "a duty ratio is a share of the time the pump is driven, not a pressure (OBDb's kilopascal was shown as psi \
              on my truck, 2026-11-25); its unit and OBDb's scale are not checked against a reading",
    },
    Correction {
        repo: "Toyota-Tacoma",
        hdr: 0x700,
        id: "TACOMA_MISFIRE_LOAD",
        given: "percent",
        fix: Fix::Unchecked,
        why: "Toyota's technician handbook gives the misfire load in grams of air per engine turn, not percent; its scale \
              is not known",
    },
    Correction {
        repo: "Toyota-Tacoma",
        hdr: 0x700,
        id: "TACOMA_MISFIRE_MARGIN",
        given: "rpm",
        fix: Fix::Unchecked,
        why: "Toyota's technician handbook gives the misfire margin in percent, not rpm; its scale is not known",
    },
];

/// The correction for signal `s` of a command sent on `hdr`, in a set from OBDb repository `repo`, from `table`.
fn correction<'a>(
    table: &'a [Correction],
    repo: Option<&str>,
    hdr: u32,
    s: &Value,
) -> Option<&'a Correction> {
    let repo = repo?;
    let id = s.get("id")?.as_str()?;
    let given = s.get("fmt")?.get("unit")?.as_str()?;
    table.iter().find(|c| {
        c.repo.eq_ignore_ascii_case(repo) && c.hdr == hdr && c.id == id && c.given == given
    })
}

/// A command whose answer OBDb lays out wrongly, as found on a vehicle: more than a unit is wrong (the bytes, the scale, or
/// what the value is). It holds only while OBDb's signals for the command are the ones that were checked (`given`): once
/// they change, the command is imported as OBDb has it and the import says so.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    /// As `Correction::repo`.
    pub repo: &'static str,
    pub hdr: u32,
    /// The identifier read with service 22.
    pub ident: u16,
    /// The SHA-256 of OBDb's `signals` for the command (`fingerprint`): none of OBDb's data is kept here.
    pub given: &'static str,
    /// OBDb's own values stay, beside `values`; false: `values` stand in their place.
    pub keep: bool,
    /// Every value of the command is kept but not offered by default: it has nothing to show on the vehicle checked.
    pub hide: bool,
    pub values: fn() -> Vec<ValueDef>,
    /// As `Correction::why`.
    pub why: &'static str,
}

/// OBDb's signals for a command as one SHA-256: the same whatever the file's spacing or the order of its keys.
fn fingerprint(signals: Option<&Value>) -> String {
    fn write(v: &Value, out: &mut String) {
        match v {
            Value::Object(o) => {
                let keys: std::collections::BTreeSet<&String> = o.keys().collect();
                out.push('{');
                for (i, k) in keys.into_iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    out.push_str(&Value::from(k.as_str()).to_string());
                    out.push(':');
                    write(&o[k], out);
                }
                out.push('}');
            }
            Value::Array(a) => {
                out.push('[');
                for (i, x) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write(x, out);
                }
                out.push(']');
            }
            other => out.push_str(&other.to_string()),
        }
    }
    let mut text = String::new();
    write(signals.unwrap_or(&Value::Null), &mut text);
    sha256_hex(text.as_bytes())
}

/// The commands Icarus lays out itself (ICA-268), each from about 500 answers of my truck (2017, the 3.5 V6) over 13
/// drives. A value whose meaning changed has a name of its own, so a recording made before is never pooled with one made
/// after under one name.
pub const LAYOUTS: &[Layout] = &[
    Layout {
        repo: "Toyota-Tacoma",
        hdr: 0x700,
        ident: 0x1017,
        given: "9502476f2baeb69c34730c8f8709f00f1faa6289ea1652ff39d0794986cf2220",
        keep: false,
        hide: false,
        values: || {
            let mut v = ValueDef::new("TACOMA_INJ_VOL", "Injection volume per injection", 0, 16);
            v.path = "Engine".into();
            v.div = 320.0;
            v.unit = "µL".into();
            v.decimals = Some(1);
            v.about = "Fuel one cylinder gets at each injection, port and direct together; 0 while fuel is cut.".into();
            vec![v]
        },
        why: "microliters, a tenth of OBDb's number: in 138 steady warm readings this scale gives 0.96 to 1.02 of the \
              fuel the measured air needs, where OBDb's reads liters",
    },
    Layout {
        repo: "Toyota-Tacoma",
        hdr: 0x700,
        ident: 0x1019,
        given: "471577f114fca8c76507a4b3a2ec806fadb114d17433030810d4cb6500855ca8",
        keep: false,
        hide: false,
        values: || {
            let mut time = ValueDef::new("TACOMA_DIRECT_INJ_TIME", "Direct injector time", 0, 16);
            time.path = "Engine".into();
            time.div = 1000.0;
            time.unit = "ms".into();
            time.decimals = Some(2);
            time.about = "Worked out even while the direct injectors rest: the timing beside it says whether they run.".into();
            let mut at = ValueDef::new("TACOMA_DIRECT_INJ_TIMING", "Direct injection timing", 2, 16);
            at.path = "Engine".into();
            at.bias = -32768.0;
            at.div = 10.0;
            at.unit = "°".into();
            at.decimals = Some(1);
            at.about = "Degrees of crank angle, most likely before top dead center; 0 while the direct injectors rest \
                        (port injection only, or fuel cut)."
                .into();
            vec![time, at]
        },
        why: "two 16-bit numbers, not a one-byte state: the direct injector time, which with the rail pressure gives the \
              injection volume, and the timing, exactly 0 whenever only the port injectors run",
    },
    Layout {
        repo: "Toyota-Tacoma",
        hdr: 0x700,
        ident: 0x1059,
        given: "06cf55148d8423d9d6fd93c5a74004b65c98effe167c5319639810da10ad761b",
        keep: false,
        hide: false,
        values: || {
            let mut v = ValueDef::new(
                "TACOMA_ACCEL_PEDAL",
                "Accelerator pedal as the engine computer reads it",
                4,
                16,
            );
            v.path = "Control".into();
            v.mul = 100.0;
            v.div = 16384.0;
            v.unit = "%".into();
            v.decimals = Some(1);
            v.about = "0 with the foot off, 100 at the floor. The standard pedal positions are the sensors' own readings, \
                       which start above 0 and stop short of 100."
                .into();
            vec![v]
        },
        why: "the engine computer's own percent is in bytes 4 and 5: 0 in all 170 answers with the foot off and never \
              above 100, where OBDb's formula on the sensor byte read 6 points low in the middle and 88 to 95 at 100",
    },
    Layout {
        repo: "Toyota-Tacoma",
        hdr: 0x700,
        ident: 0x1084,
        given: "5520340444cbaa5fe19b0833b6be8b91fb49fb5cfc94f413b0c965ea855fcf0a",
        keep: false,
        hide: true,
        values: || {
            let mut v = ValueDef::new("TACOMA_STATUS_1084", "Status bytes (not rough idle)", 0, 32);
            v.path = "Engine".into();
            v.kind = ValueKind::Hex;
            vec![v]
        },
        why: "not the rough idle of four cylinders: the same four bytes in all 507 answers, idling, driving and with the \
              engine off, on a six-cylinder engine",
    },
    Layout {
        repo: "Toyota-Tacoma",
        hdr: 0x700,
        ident: 0x10A5,
        given: "b3b93584271070aa2d5c3e8e1e2c6115764d15f515767bd656f6d0ea3933dbc6",
        keep: true,
        hide: false,
        values: || {
            let mut seen = ValueDef::new("TACOMA_IGNITIONS", "Ignitions in the detection window", 1, 16);
            seen.path = "Engine".into();
            seen.about = "Starts again at 600 (200 engine turns). When it runs is not known.".into();
            let mut margin = ValueDef::new("TACOMA_MISFIRE_MARGIN_RAW", "Misfire margin, raw", 4, 8);
            margin.path = "Engine".into();
            margin.null_above = Some(255.0);
            margin.about = "Higher is further from a misfire. A raw number: its scale is not known.".into();
            vec![seen, margin]
        },
        why: "five bytes, not one: the misfire count OBDb names, a count of ignitions (0 to 601) and a margin byte \
              (255: not worked out)",
    },
    Layout {
        repo: "Toyota-Tacoma",
        hdr: 0x700,
        ident: 0x10AA,
        given: "51a17b957d62924b33ab9308a277405f86896c3967736f9c653b1d3e562a7a9b",
        keep: true,
        hide: true,
        values: Vec::new,
        why: "one byte, always 00 in 505 answers, on the 3.5 V6, so OBDb's three values never fill there",
    },
    Layout {
        repo: "Toyota-Tacoma",
        hdr: 0x700,
        ident: 0x1F6D,
        given: "28fe03420dcb3620122291eae3fa4d59365ae02d87c7ce292fa6ff18c5453498",
        keep: true,
        hide: false,
        values: || {
            let mut v = ValueDef::new("TACOMA_LOW_FUEL_PRESSURE_TARGET", "Low fuel pressure, target", 6, 16);
            v.path = "Fuel".into();
            v.mul = 10.0;
            v.unit = "kPa".into();
            vec![v]
        },
        why: "the low-pressure target OBDb leaves out, bytes 6 and 7: 300, 400 or 530 kPa, with the pressure following it",
    },
];

/// One signal as a value; Err(reason) when it cannot be imported.
fn signal(s: &Value) -> Result<ValueDef, String> {
    let id = s.get("id").and_then(|v| v.as_str()).ok_or("no id")?;
    let fmt = s.get("fmt").and_then(|v| v.as_object()).ok_or("no fmt")?;
    let num = |k: &str| fmt.get(k).and_then(|v| v.as_f64());
    let bix = match fmt.get("bix") {
        None => 0,
        Some(b) => b
            .as_u64()
            .and_then(|b| usize::try_from(b).ok())
            .filter(|b| *b / 8 < super::MAX_BYTES)
            .ok_or_else(|| {
                format!(
                    "bix {b} is past the {} bytes an answer can hold",
                    super::MAX_BYTES
                )
            })?,
    };
    let len = fmt.get("len").and_then(|v| v.as_u64()).ok_or("no len")?;
    let mut v = ValueDef::new(
        id,
        s.get("name").and_then(|v| v.as_str()).unwrap_or(id),
        bix / 8,
        u16::try_from(len).map_err(|_| "len too large")?,
    );
    v.bit = (bix % 8) as u8;
    v.path = s.get("path").and_then(|v| v.as_str()).unwrap_or("").into();
    v.about = s
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .into();
    v.hidden = s.get("hidden").and_then(|v| v.as_bool()).unwrap_or(false);
    if fmt.get("blsb").and_then(|v| v.as_bool()).unwrap_or(false) {
        v.order = Order::LsbBytes;
    }
    v.signed = fmt.get("sign").and_then(|v| v.as_bool()).unwrap_or(false);
    v.mul = num("mul").unwrap_or(1.0);
    v.div = num("div").unwrap_or(1.0);
    v.add = num("add").unwrap_or(0.0);
    v.max = num("max");
    v.min = num("min").or(v.max.map(|_| 0.0));
    v.null_below = num("nullmin");
    v.null_above = num("nullmax");
    let mut notes = Vec::new();
    if let Some(map) = fmt.get("map").and_then(|m| m.as_object()) {
        v.kind = ValueKind::State;
        for (k, e) in map {
            let label = match e {
                Value::Object(o) => o
                    .get("description")
                    .and_then(|d| d.as_str())
                    .filter(|d| !d.is_empty())
                    .or(o.get("value").and_then(|d| d.as_str()))
                    .unwrap_or(k)
                    .to_string(),
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            v.states.insert(k.clone(), label);
        }
        // a key the bits can never hold (a wider map than the signal) is left out, not the whole signal
        let (lo, hi) = super::state_range(&v);
        let never: Vec<String> = v
            .states
            .keys()
            .filter(|k| {
                k.trim()
                    .parse::<i128>()
                    .is_ok_and(|n| !(lo..=hi).contains(&n))
            })
            .cloned()
            .collect();
        if !never.is_empty() {
            for k in &never {
                v.states.remove(k);
            }
            notes.push(format!(
                "map key(s) {} left out: {} bit(s) never hold them",
                never.join(", "),
                v.bits
            ));
        }
    } else if let Some(w) = fmt.get("unit").and_then(|u| u.as_str()) {
        let (u, kind, states, note) = unit(w);
        v.unit = u;
        if let Some(k) = kind {
            v.kind = k;
        }
        if let Some(st) = states {
            v.states = st;
        }
        notes.extend(note);
    }
    if matches!(v.kind, ValueKind::Text | ValueKind::Hex)
        && (v.bit != 0 || !v.bits.is_multiple_of(8))
    {
        notes.push(format!(
            "{} is not whole bytes: read as a number",
            v.kind.word()
        ));
        v.kind = ValueKind::Number;
    }
    v.note = notes.join("; ");
    Ok(v)
}

/// Which `ecu[]` entry describes a module: the most specific one that matches (hdr, then eax and rax when given).
fn ecu_kind(ecus: &[Value], tx: u32, rx: u32, ext: Option<u8>) -> String {
    let mut best: Option<(usize, String)> = None;
    for e in ecus {
        if hex_of(e.get("hdr")).and_then(|r| r.ok()) != Some(tx) {
            continue;
        }
        let mut score = 1;
        match hex_of(e.get("eax")).and_then(|r| r.ok()) {
            Some(x) if u8::try_from(x).ok() != ext => continue,
            Some(_) => score += 1,
            None => {}
        }
        match hex_of(e.get("rax")).and_then(|r| r.ok()) {
            Some(x) if x != rx => continue,
            Some(_) => score += 1,
            None => {}
        }
        if best.as_ref().is_none_or(|(s, _)| score > *s) {
            let kind = e
                .get("type")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .to_string();
            best = Some((score, kind));
        }
    }
    best.map(|b| b.1).unwrap_or_default()
}

/// Makes whose name is two words in a repository folder's name (`Mercedes-Benz-Sprinter`, `Land-Rover-Defender`).
const TWO_WORD_MAKES: [&str; 5] = [
    "mercedes-benz",
    "land-rover",
    "alfa-romeo",
    "aston-martin",
    "rolls-royce",
];

/// A repository folder's name as (make, model): `Toyota-Tacoma` -> ("toyota", "Tacoma"), `Ford-F-150` -> ("ford",
/// "F 150"), `Mercedes-Benz-Sprinter` -> ("mercedes-benz", "Sprinter"). The model is one phrase (empty when the folder
/// names only a make).
pub fn make_and_model(repo: &str) -> (String, String) {
    let words: Vec<&str> = repo.split('-').filter(|w| !w.is_empty()).collect();
    let take = match words.as_slice() {
        [a, b, ..] if TWO_WORD_MAKES.contains(&format!("{a}-{b}").to_lowercase().as_str()) => 2,
        [] => 0,
        _ => 1,
    };
    (
        words[..take].join("-").to_lowercase(),
        words[take..].join(" "),
    )
}

/// A signal set's JSON as a set of modules, with Icarus's corrections (`CORRECTIONS`).
pub fn parse(text: &str, opts: &Options) -> Result<Imported, String> {
    parse_with(text, opts, CORRECTIONS, LAYOUTS)
}

/// `parse` with the corrections in `table` and the layouts in `layouts`.
fn parse_with(
    text: &str,
    opts: &Options,
    table: &[Correction],
    layouts: &[Layout],
) -> Result<Imported, String> {
    let root: Value = serde_json::from_str(text).map_err(|e| format!("not OBDb JSON: {e}"))?;
    let commands = root
        .get("commands")
        .and_then(|c| c.as_array())
        .ok_or("no \"commands\" list: is this an OBDb signal set (signalsets/v3/*.json)?")?;
    let ecus: Vec<Value> = root
        .get("ecu")
        .and_then(|e| e.as_array())
        .cloned()
        .unwrap_or_default();
    let repo = repo_of(&opts.path);
    let name = match (&opts.name, &repo) {
        (Some(n), _) => n.clone(),
        (None, Some((r, _))) => r.to_lowercase(),
        (None, None) => return Err(
            "the set needs a name: --name SET (or import from the repository's own folder, e.g. \
                 Toyota-Tacoma/signalsets/v3/default.json)"
                .into(),
        ),
    };
    let repo_name = repo.as_ref().map(|r| r.0.as_str());
    let (repo_make, repo_model) = repo
        .as_ref()
        .map(|(r, _)| make_and_model(r))
        .unwrap_or_default();
    let make = opts.make.clone().unwrap_or(repo_make);
    let mut out = Imported::default();
    for k in ["signalGroups", "synthetics", "diagnosticLevel"] {
        if let Some(v) = root.get(k) {
            let n = v.as_array().map(|a| a.len()).unwrap_or(1);
            out.left_out
                .push((format!("{n} {k}"), "not part of Icarus's format yet".into()));
        }
    }
    // (ids, tx, rx, ext, tester) -> module
    let mut modules: Vec<ModuleDef> = Vec::new();
    for (i, c) in commands.iter().enumerate() {
        let hdr_s = c.get("hdr").and_then(|h| h.as_str()).unwrap_or("");
        let cmd = c.get("cmd").and_then(|v| v.as_object());
        let what = format!(
            "{hdr_s} {}",
            cmd.and_then(|m| m.iter().next())
                .map(|(s, v)| format!("{s} {}", v.as_str().unwrap_or("")))
                .unwrap_or_else(|| format!("command {}", i + 1))
        );
        let mut leave = |why: &str| out.left_out.push((what.clone(), why.to_string()));
        let Some(Ok(tx)) = hex_of(c.get("hdr")) else {
            leave("no header (hdr)");
            continue;
        };
        if tx == 0x7DF {
            leave(
                "sent on 7DF, the broadcast every module hears: Icarus asks one module at a time",
            );
            continue;
        }
        let Some((service, ident)) = cmd.and_then(|m| {
            if m.len() != 1 {
                return None;
            }
            let (s, v) = m.iter().next()?;
            Some((s.clone(), v.as_str().unwrap_or("").to_string()))
        }) else {
            leave("no single command (cmd)");
            continue;
        };
        let (service, ident) = match (service.as_str(), ident.len()) {
            ("01", _) => {
                leave("standard OBD-II value: already in Icarus's live data");
                continue;
            }
            ("22", 4) | ("21", 2) => match u16::from_str_radix(&ident, 16) {
                Ok(id) => (if service == "22" { 0x22u8 } else { 0x21 }, id),
                Err(_) => {
                    leave("its identifier is not hex");
                    continue;
                }
            },
            ("22" | "21", _) => {
                leave("its identifier has the wrong length");
                continue;
            }
            (other, _) => {
                leave(&format!(
                    "service {other} is not one Icarus reads with (21, 22)"
                ));
                continue;
            }
        };
        let proto = c.get("proto").and_then(|p| p.as_str()).unwrap_or("");
        let ids = match proto {
            "9141-2" | "14230" => Ids::Kline,
            "15765-4-29bit" => Ids::Can29,
            _ if hdr_s.len() >= 4 => Ids::Can29,
            _ => Ids::Can11,
        };
        let top = super::id_top(ids);
        if tx > top {
            leave(&format!("header {tx:X} is not a {} ID", ids.word()));
            continue;
        }
        let rx_given = match hex_of(c.get("rax")) {
            Some(Ok(r)) if r <= top => Some(r),
            Some(Ok(r)) => {
                leave(&format!("answer ID (rax) {r:X} is not a {} ID", ids.word()));
                continue;
            }
            Some(Err(e)) => {
                leave(&format!("answer ID (rax): {e}"));
                continue;
            }
            None => None,
        };
        // an address byte that is not one byte is not truncated into another address
        let byte_of = |k: &str| match hex_of(c.get(k)) {
            None => Ok(None),
            Some(Ok(x)) => u8::try_from(x)
                .map(Some)
                .map_err(|_| format!("{k} {x:X} is not one byte")),
            Some(Err(e)) => Err(format!("{k}: {e}")),
        };
        let (ext, tester) = match (byte_of("eax"), byte_of("tst")) {
            (Ok(e), Ok(t)) => (e, t),
            (Err(e), _) | (_, Err(e)) => {
                leave(&e);
                continue;
            }
        };
        let years = match c
            .get("filter")
            .and_then(|f| f.as_object())
            .map(filter_years)
        {
            None => vec![],
            Some(Ok(y)) => y,
            Some(Err(e)) => {
                leave(&e);
                continue;
            }
        };
        let unverified = if c.get("dbg").and_then(|d| d.as_bool()).unwrap_or(false) {
            vec![[0, LAST_YEAR]]
        } else {
            match c
                .get("dbgfilter")
                .and_then(|f| f.as_object())
                .map(filter_years)
            {
                None => vec![],
                Some(Ok(y)) => y,
                Some(Err(e)) => {
                    leave(&format!("debug {e}"));
                    continue;
                }
            }
        };
        // tx is at most 1FFFFFFF here, so tx + 8 does not overflow
        let rx = rx_given.unwrap_or(tx + 8);
        let mut values: Vec<ValueDef> = Vec::new();
        let layout = layouts.iter().find(|l| {
            repo_name.is_some_and(|r| l.repo.eq_ignore_ascii_case(r))
                && (l.hdr, 0x22, l.ident) == (tx, service, ident)
                && ext.is_none()
        });
        let layout = layout.filter(|l| {
            let same = fingerprint(c.get("signals")) == l.given;
            if !same {
                out.notes.push(format!(
                    "{what}: OBDb changed this command since Icarus checked its answer on a vehicle; imported as OBDb \
                     has it now"
                ));
            }
            same
        });
        for s in c
            .get("signals")
            .and_then(|s| s.as_array())
            .into_iter()
            .flatten()
            .filter(|_| layout.is_none_or(|l| l.keep))
        {
            let sid = s
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("?")
                .to_string();
            // each value is checked as it is added: a bad one leaves out only itself
            match signal(s).and_then(|v| super::check_value(&v).map(|()| v)) {
                Ok(v) if values.iter().any(|q| q.id == v.id) => out.left_out.push((
                    format!("{what}, signal {sid}"),
                    "its id is used twice in the command".into(),
                )),
                Ok(mut v) => {
                    if !v.note.is_empty() {
                        out.notes.push(format!("{what}, {sid}: {}", v.note));
                    }
                    // a correction changes only the unit, which check_value does not judge
                    if let Some(c) = correction(table, repo_name, tx, s) {
                        let said = match c.fix {
                            Fix::Unit(u) => {
                                v.unit = u.to_string();
                                format!("read in {u}, not OBDb's {:?}: {}", c.given, c.why)
                            }
                            Fix::Unchecked => {
                                v.unit = String::new();
                                format!(
                                    "a plain number, unchecked: OBDb's unit, {}, is wrong for it, and its scale is \
                                     not checked ({})",
                                    c.given, c.why
                                )
                            }
                        };
                        v.note = if v.note.is_empty() {
                            said.clone()
                        } else {
                            format!("{}; {said}", v.note)
                        };
                        let line = format!("{what}, {sid}: {said}");
                        match c.fix {
                            Fix::Unit(_) => out.corrected.push(line),
                            Fix::Unchecked => out.unchecked.push(line),
                        }
                    }
                    values.push(v);
                }
                Err(e) => out.left_out.push((format!("{what}, signal {sid}"), e)),
            }
        }
        if let Some(l) = layout {
            for mut v in (l.values)() {
                v.note = format!("laid out by Icarus, not as OBDb has it: {}", l.why);
                values.push(v);
            }
            for v in &mut values {
                v.hidden |= l.hide;
            }
            out.corrected.push(format!("{what}: {}", l.why));
        }
        if values.is_empty() {
            out.left_out.push((what.clone(), "no values".into()));
            continue;
        }
        let mut r = RequestDef {
            service,
            ident,
            every: c.get("freq").and_then(|f| f.as_f64()).filter(|f| *f > 0.0),
            min_len: None,
            timeout_ms: c
                .get("tmo")
                .and_then(|t| t.as_str())
                .and_then(|t| u32::from_str_radix(t, 16).ok())
                .and_then(|t| t.checked_mul(4)),
            years,
            unverified,
            needs_session: c
                .get("din")
                .and_then(|d| d.as_str())
                .map(|d| format!("10 {d}")),
            sample: None,
            samples: vec![],
            values,
        };
        if c.get("fcm1").and_then(|f| f.as_bool()).unwrap_or(false) {
            out.notes.push(format!(
                "{what}: asks for flow control from the request ID (fcm1), as Icarus always does"
            ));
        }
        // OBDb leaves the tester's address off some commands of a module it gives it for on others: one module all the
        // same, never two files for it (which would be alternatives, neither read until one is picked: ICA-268)
        let same = |m: &ModuleDef| {
            let h = &m.module;
            (h.ids, h.tx, h.rx(), h.ext) == (ids, tx, rx, ext)
        };
        let idx = match modules
            .iter()
            .position(|m| same(m) && m.module.tester == tester)
            .or_else(|| {
                modules
                    .iter()
                    .position(|m| same(m) && (m.module.tester.is_none() || tester.is_none()))
            }) {
            Some(i) => i,
            None => {
                let kind = ecu_kind(&ecus, tx, rx, ext);
                if rx_given.is_none() && ids == Ids::Can11 {
                    out.notes.push(format!(
                        "{}: no answer ID given (rax); {:03X} assumed (request ID + 8)",
                        hdr_s,
                        tx + 8
                    ));
                }
                let label = if kind.is_empty() {
                    "module".to_string()
                } else {
                    kind.clone()
                };
                modules.push(ModuleDef {
                    format: FORMAT,
                    file: String::new(),
                    module: ModuleHead {
                        name: format!(
                            "{label} ({hdr_s}{})",
                            ext.map(|e| format!("+{e:02X}")).unwrap_or_default()
                        ),
                        tx,
                        rx: rx_given,
                        ext,
                        tester,
                        ids,
                        bus: None,
                        dialect: None,
                        kind,
                        identity: vec![],
                        protocol: None,
                        header_byte: None,
                    },
                    requests: vec![],
                });
                modules.len() - 1
            }
        };
        let m = &mut modules[idx];
        if m.module.tester.is_none() {
            m.module.tester = tester;
        }
        if m.module.kind == "airbag" {
            out.left_out
                .push((what, "airbag module: identity only".into()));
            continue;
        }
        // keep value ids unique in the module: a later layout of the same request for other years renames its own
        // (ID_22_1F01, then ID_22_1F01_2... when there are more)
        let tag = r.label().replace(' ', "_");
        for v in &mut r.values {
            let taken = |id: &str| {
                m.requests
                    .iter()
                    .flat_map(|q| &q.values)
                    .any(|q| q.id == id)
            };
            if taken(&v.id) {
                let base = format!("{}_{tag}", v.id);
                let mut id = base.clone();
                let mut n = 2;
                while taken(&id) {
                    id = format!("{base}_{n}");
                    n += 1;
                }
                v.id = id;
            }
        }
        if m.requests.iter().any(|q| {
            (q.service, q.ident) == (r.service, r.ident) && super::years_overlap(&q.years, &r.years)
        }) {
            out.left_out
                .push((what, "the same request again for the same years".into()));
            continue;
        }
        let mut trial = m.clone();
        trial.requests.push(r);
        match validate(&mut trial) {
            Ok(()) => *m = trial,
            Err(e) => out.left_out.push((what, e)),
        }
    }
    // one phrase, matched as whole words (`F 150` fits an F-150, never a Focus or an F-250)
    let models: Vec<String> = if repo_model.is_empty() {
        vec![]
    } else {
        vec![repo_model]
    };
    let set = SetInfo {
        format: FORMAT,
        name,
        make,
        models,
        years: file_years(&opts.path),
        source: Source {
            from: "OBDb".into(),
            file: repo.map(|r| r.1).unwrap_or_else(|| {
                opts.path
                    .rsplit(['/', '\\'])
                    .next()
                    .unwrap_or("")
                    .to_string()
            }),
            sha256: sha256_hex(text.as_bytes()),
            imported: opts.today.clone(),
            license: LICENSE.into(),
            attribution: ATTRIBUTION.into(),
        },
    };
    super::check_set(&set)?;
    out.set = Some(set);
    out.modules = modules;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::moddata::{decode, Shown};

    /// A signal set of a few lines written for these tests, with made-up identifiers in the 7A0 range (never OBDb's).
    const SET: &str = r#"{
  "ecu": [
    {"hdr": "7A0", "type": "transmission"},
    {"hdr": "7A4", "type": "airbag"},
    {"hdr": "7A6", "eax": "3C", "type": "tpms"},
    {"hdr": "7A6", "type": "body"}
  ],
  "commands": [
    {"hdr": "7A0", "rax": "7A8", "cmd": {"22": "4A01"}, "freq": 1, "filter": {"from": 2016, "to": 2023},
     "dbgfilter": {"from": 2020, "to": 2016},
     "signals": [
       {"id": "TOY_TEMP", "name": "Fluid temperature", "path": "Transmission", "description": "made up",
        "fmt": {"len": 8, "add": -40, "max": 215, "unit": "celsius", "nullmin": -40}},
       {"id": "TOY_SPD", "name": "Output speed", "fmt": {"bix": 8, "len": 16, "blsb": true, "unit": "rpm"}},
       {"id": "TOY_LOCK", "name": "Lock-up", "fmt": {"bix": 31, "len": 1, "unit": "offon"}},
       {"id": "TOY_MODE", "name": "Mode", "fmt": {"bix": 32, "len": 8,
          "map": {"1": {"description": "Normal", "value": "NORMAL"}, "2": {"description": "", "value": "SPORT"}}}},
       {"id": "TOY_FINE", "name": "Fine", "fmt": {"bix": 13, "len": 3}}
     ]},
    {"hdr": "7A0", "rax": "7A8", "cmd": {"21": "05"}, "freq": 0.5, "din": "03", "filter": {"years": [2017, 2019]},
     "signals": [{"id": "TOY_K", "name": "K", "fmt": {"len": 8, "mul": 1, "div": 4, "sign": true}}]},
    {"hdr": "7A2", "cmd": {"22": "4A02"}, "freq": 2, "dbg": true, "filter": {"from": 2018},
     "signals": [{"id": "TOY_V", "name": "Volts", "fmt": {"len": 8, "div": 10, "unit": "volts"}}]},
    {"hdr": "7A2", "cmd": {"22": "4A03"}, "freq": 2, "filter": {"to": 2017},
     "signals": [{"id": "TOY_W", "name": "W", "fmt": {"len": 8, "unit": "furlongs"}}]},
    {"hdr": "7DF", "cmd": {"22": "4A04"}, "freq": 1, "signals": [{"id": "A", "name": "A", "fmt": {"len": 8}}]},
    {"hdr": "7A0", "rax": "7A8", "cmd": {"01": "0C"}, "freq": 1, "signals": [{"id": "B", "name": "B", "fmt": {"len": 8}}]},
    {"hdr": "7A0", "rax": "7A8", "cmd": {"2F": "0101"}, "freq": 1, "signals": [{"id": "C", "name": "C", "fmt": {"len": 8}}]},
    {"hdr": "7A4", "rax": "7AC", "cmd": {"22": "4A05"}, "freq": 1, "signals": [{"id": "D", "name": "Belt", "fmt": {"len": 1}}]},
    {"hdr": "7A6", "rax": "7AE", "eax": "3C", "tst": "3C", "tmo": "96", "fcm1": true, "cmd": {"21": "30"}, "freq": 5,
     "signals": [{"id": "E", "name": "Tire", "fmt": {"len": 8, "unit": "kilopascal"}}]},
    {"hdr": "18DA", "cmd": {"22": "4A06"}, "freq": 1, "signals": [{"id": "F", "name": "F", "fmt": {"len": 8}}]},
    {"hdr": "7A3", "proto": "14230", "cmd": {"21": "01"}, "freq": 1, "signals": [{"id": "G", "name": "G", "fmt": {"len": 8, "unit": "ascii"}}]}
  ]
}"#;

    fn import() -> Imported {
        parse(
            SET,
            &Options {
                path: "/home/someone/Downloads/Toy-Truck/signalsets/v3/default.json".into(),
                today: "2026-11-14".into(),
                ..Default::default()
            },
        )
        .unwrap()
    }

    fn left_out(i: &Imported, what: &str) -> String {
        i.left_out
            .iter()
            .find(|(w, _)| w.contains(what))
            .map(|(_, why)| why.clone())
            .unwrap_or_else(|| panic!("{what} not left out: {:?}", i.left_out))
    }

    #[test]
    fn the_set_is_named_from_the_folder_and_attributed() {
        let i = import();
        let s = i.set.unwrap();
        assert_eq!((s.name.as_str(), s.make.as_str()), ("toy-truck", "toy"));
        assert_eq!(s.models, vec!["Truck"]);
        assert_eq!(s.source.file, "Toy-Truck/signalsets/v3/default.json");
        assert_eq!(
            (s.source.from.as_str(), s.source.license.as_str()),
            ("OBDb", LICENSE)
        );
        assert!(s.source.attribution.contains("OBDb"));
        assert_eq!(s.source.sha256.len(), 64);
        assert!(s.years.is_empty());
        assert!(parse(
            SET,
            &Options {
                path: "x.json".into(),
                ..Default::default()
            }
        )
        .unwrap_err()
        .contains("--name"));
        let named = parse(
            SET,
            &Options {
                path: "2016-2023.json".into(),
                name: Some("mine".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(named.set.unwrap().years, vec![[2016, 2023]]);
    }

    #[test]
    fn a_22_and_a_21_command_become_requests_and_values() {
        let i = import();
        let m = i.modules.iter().find(|m| m.module.tx == 0x7A0).unwrap();
        assert_eq!(
            (m.module.rx(), m.module.kind.as_str()),
            (0x7A8, "transmission")
        );
        assert_eq!(m.requests.len(), 2);
        let r = &m.requests[0];
        assert_eq!((r.service, r.ident, r.every), (0x22, 0x4A01, Some(1.0)));
        assert_eq!(r.years, vec![[2016, 2023]]);
        assert_eq!(
            r.unverified,
            vec![[0, 2016], [2020, 9999]],
            "a wrapping filter"
        );
        assert_eq!(r.min_len, Some(5));
        let t = &r.values[0];
        assert_eq!(
            (t.unit.as_str(), t.add, t.min, t.max),
            ("°C", -40.0, Some(0.0), Some(215.0)),
            "min 0 with max only"
        );
        assert_eq!(
            (t.path.as_str(), t.about.as_str()),
            ("Transmission", "made up")
        );
        assert_eq!(r.values[1].order, Order::LsbBytes);
        let lock = &r.values[2];
        assert_eq!((lock.kind, lock.byte, lock.bit), (ValueKind::State, 3, 7));
        assert_eq!(lock.states["1"], "on");
        assert!(lock.note.contains("assumed"));
        let mode = &r.values[3];
        assert_eq!(
            (mode.states["1"].as_str(), mode.states["2"].as_str()),
            ("Normal", "SPORT")
        );
        let fine = &r.values[4];
        assert_eq!(
            (fine.byte, fine.bit, fine.bits),
            (1, 5, 3),
            "bix 13 is byte 1, bit 5"
        );
        let k = &m.requests[1];
        assert_eq!(
            (k.service, k.ident, k.needs_session.as_deref()),
            (0x21, 0x05, Some("10 03"))
        );
        assert_eq!(k.years, vec![[2017, 2017], [2019, 2019]]);
        assert!(k.values[0].signed && k.values[0].div == 4.0);
    }

    #[test]
    fn a_hand_made_answer_decodes() {
        let i = import();
        let r = &i
            .modules
            .iter()
            .find(|m| m.module.tx == 0x7A0)
            .unwrap()
            .requests[0];
        // after "62 4A 01": 90 °C, output speed E8 03 (blsb: 0x03E8 = 1000), byte 2, lock-up bit set, mode 2
        let data = [130, 0xE8, 0x03, 0x01, 0x02];
        let got: Vec<Shown> = r
            .values
            .iter()
            .map(|v| decode(v, &data).unwrap().shown)
            .collect();
        assert_eq!(
            got,
            vec![
                Shown::Number(90.0),
                Shown::Number(1000.0),
                Shown::State("on".into()),
                Shown::State("SPORT".into()),
                Shown::Number(0.0),
            ]
        );
        // as OBDb reads it: min defaults to 0 with only a max, so -40 is clamped to 0 (marked) before the null bound
        let cold = decode(&r.values[0], &[0, 0, 0, 0, 0]).unwrap();
        assert_eq!((cold.shown, cold.at_limit), (Shown::Number(0.0), true));
    }

    #[test]
    fn what_is_left_out_says_why() {
        let i = import();
        assert!(left_out(&i, "7DF").contains("broadcast"));
        assert!(left_out(&i, "7A0 01 0C").contains("standard OBD-II"));
        assert!(left_out(&i, "7A0 2F").contains("not one Icarus reads with"));
        assert_eq!(left_out(&i, "7A4 22 4A05"), "airbag module: identity only");
        let bag = i.modules.iter().find(|m| m.module.tx == 0x7A4).unwrap();
        assert!(
            bag.requests.is_empty() && bag.module.kind == "airbag",
            "kept for its identity, no data requests"
        );
    }

    #[test]
    fn modules_icarus_cannot_reach_yet_are_kept_and_marked() {
        let i = import();
        let tpms = i.modules.iter().find(|m| m.module.tx == 0x7A6).unwrap();
        assert_eq!(
            (
                tpms.module.ext,
                tpms.module.tester,
                tpms.module.kind.as_str()
            ),
            (Some(0x3C), Some(0x3C), "tpms")
        );
        assert_eq!(tpms.requests[0].timeout_ms, Some(600));
        assert!(i.notes.iter().any(|n| n.contains("fcm1")));
        let can29 = i.modules.iter().find(|m| m.module.tx == 0x18DA).unwrap();
        assert_eq!(can29.module.ids, Ids::Can29);
        let k = i.modules.iter().find(|m| m.module.tx == 0x7A3).unwrap();
        assert_eq!(k.module.ids, Ids::Kline);
        assert_eq!(k.requests[0].values[0].kind, ValueKind::Text);
        // no rax: tx + 8, noted
        let v = i.modules.iter().find(|m| m.module.tx == 0x7A2).unwrap();
        assert_eq!((v.module.rx, v.module.rx()), (None, 0x7AA));
        assert!(i.notes.iter().any(|n| n.contains("7AA assumed")));
        assert_eq!(v.requests[0].years, vec![[2018, 9999]], "from only");
        assert_eq!(v.requests[0].unverified, vec![[0, 9999]], "dbg: every year");
        assert_eq!(v.requests[1].years, vec![[0, 2017]], "to only");
        assert_eq!(v.requests[1].values[0].unit, "furlongs");
        assert!(i.notes.iter().any(|n| n.contains("furlongs")));
        assert_eq!(v.requests[0].values[0].unit, "V");
    }

    #[test]
    fn filters() {
        let r = |j: &str| {
            filter_years(
                serde_json::from_str::<Value>(j)
                    .unwrap()
                    .as_object()
                    .unwrap(),
            )
        };
        let f = |j: &str| r(j).unwrap();
        assert_eq!(f(r#"{"from": 2016, "to": 2023}"#), vec![[2016, 2023]]);
        assert_eq!(
            f(r#"{"from": 2024, "to": 2015}"#),
            vec![[0, 2015], [2024, 9999]]
        );
        assert_eq!(f(r#"{"from": 2016}"#), vec![[2016, 9999]]);
        assert_eq!(f(r#"{"to": 2016}"#), vec![[0, 2016]]);
        assert_eq!(f(r#"{"years": [2017]}"#), vec![[2017, 2017]]);
        assert_eq!(f(r#"{}"#), Vec::<[u16; 2]>::new());
        // years that are not years: refused, never truncated (70000 as u16 is 4464) or dropped (which would widen it)
        for bad in [
            r#"{"from": 70000, "to": 2020}"#,
            r#"{"to": 65536}"#,
            r#"{"from": 10000}"#,
            r#"{"from": -1}"#,
            r#"{"years": [2017, 70000]}"#,
            r#"{"years": ["2017"]}"#,
        ] {
            assert!(r(bad).unwrap_err().contains("is not a year"), "{bad}");
        }
    }

    /// A one-command signal set around `signals` (JSON), on 7A0.
    fn one(cmd: &str) -> Imported {
        parse(
            &format!(r#"{{"commands": [{cmd}]}}"#),
            &Options {
                path: "Toy-Truck/signalsets/v3/default.json".into(),
                ..Default::default()
            },
        )
        .unwrap()
    }

    #[test]
    fn malformed_commands_are_left_out_not_a_panic() {
        let sig = r#""signals": [{"id": "A", "name": "A", "fmt": {"len": 8}}]"#;
        for (cmd, why) in [
            // tx + 8 would overflow
            (
                format!(r#"{{"hdr": "FFFFFFFF", "cmd": {{"22": "4A01"}}, {sig}}}"#),
                "not a can29 ID",
            ),
            (
                format!(r#"{{"hdr": "7A0", "rax": "FFF", "cmd": {{"22": "4A01"}}, {sig}}}"#),
                "not a can11 ID",
            ),
            (
                format!(r#"{{"hdr": "7A0", "eax": "1FF", "cmd": {{"22": "4A01"}}, {sig}}}"#),
                "not one byte",
            ),
            (
                format!(r#"{{"hdr": "7A0", "tst": "100", "cmd": {{"22": "4A01"}}, {sig}}}"#),
                "not one byte",
            ),
            (
                format!(
                    r#"{{"hdr": "7A0", "cmd": {{"22": "4A01"}}, "filter": {{"from": 70000}}, {sig}}}"#
                ),
                "not a year",
            ),
            (
                format!(
                    r#"{{"hdr": "7A0", "cmd": {{"22": "4A01"}}, "dbgfilter": {{"to": 99999}}, {sig}}}"#
                ),
                "not a year",
            ),
        ] {
            let i = one(&cmd);
            assert!(i.modules.iter().all(|m| m.requests.is_empty()), "{cmd}");
            assert!(
                left_out(&i, "4A01").contains(why),
                "{cmd}: {:?}",
                i.left_out
            );
        }
        // a timeout too large to multiply by 4 is not a panic either
        let i = one(&format!(
            r#"{{"hdr": "7A0", "tmo": "FFFFFFFF", "cmd": {{"22": "4A01"}}, {sig}}}"#
        ));
        assert_eq!(i.modules[0].requests[0].timeout_ms, None);
    }

    #[test]
    fn one_bad_signal_leaves_out_only_itself() {
        let i = one(r#"{"hdr": "7A0", "cmd": {"22": "4A01"}, "signals": [
              {"id": "GOOD", "name": "good", "fmt": {"len": 8}},
              {"id": "WIDE", "name": "128 bits", "fmt": {"bix": 8, "len": 128}},
              {"id": "GOOD", "name": "the same id again", "fmt": {"bix": 8, "len": 8}},
              {"id": "FAR", "name": "far", "fmt": {"bix": 18446744073709551615, "len": 8}},
              {"id": "FAR2", "name": "far", "fmt": {"bix": 2305843009213693944, "len": 8}},
              {"id": "MAP", "name": "map", "fmt": {"bix": 16, "len": 1, "map": {"0": "off", "1": "on", "7": "never"}}},
              {"id": "OK2", "name": "fine", "fmt": {"bix": 24, "len": 8}}
            ]}"#);
        let r = &i.modules[0].requests[0];
        let ids: Vec<&str> = r.values.iter().map(|v| v.id.as_str()).collect();
        assert_eq!(ids, vec!["GOOD", "MAP", "OK2"]);
        assert!(left_out(&i, "signal WIDE").contains("1-64"));
        assert!(left_out(&i, "signal GOOD").contains("used twice"));
        assert!(left_out(&i, "signal FAR").contains("past the 4095"));
        assert!(left_out(&i, "signal FAR2").contains("past the 4095"));
        let map = &r.values[1];
        assert_eq!(map.states.len(), 2);
        assert!(map.note.contains("left out"), "{}", map.note);
    }

    #[test]
    fn three_layouts_of_one_request_keep_their_values_apart() {
        let cmd = |y: &str| {
            format!(
                r#"{{"hdr": "7A0", "cmd": {{"22": "4A01"}}, "filter": {y}, "signals": [{{"id": "A", "name": "A", "fmt": {{"len": 8}}}}]}}"#
            )
        };
        let i = one(&[
            cmd(r#"{"from": 2010, "to": 2012}"#),
            cmd(r#"{"from": 2013, "to": 2015}"#),
            cmd(r#"{"from": 2016, "to": 2018}"#),
        ]
        .join(","));
        let ids: Vec<&str> = i.modules[0]
            .requests
            .iter()
            .flat_map(|r| &r.values)
            .map(|v| v.id.as_str())
            .collect();
        assert_eq!(ids, vec!["A", "A_22_4A01", "A_22_4A01_2"]);
    }

    #[test]
    fn make_and_model_come_from_the_folder_as_whole_phrases() {
        assert_eq!(
            make_and_model("Toyota-Tacoma"),
            ("toyota".into(), "Tacoma".into())
        );
        assert_eq!(
            make_and_model("Ford-F-150"),
            ("ford".into(), "F 150".into())
        );
        assert_eq!(
            make_and_model("Mercedes-Benz-Sprinter"),
            ("mercedes-benz".into(), "Sprinter".into())
        );
        assert_eq!(
            make_and_model("Land-Rover-Range-Rover"),
            ("land-rover".into(), "Range Rover".into())
        );
        assert_eq!(make_and_model("Toyota"), ("toyota".into(), String::new()));
        let i = parse(
            SET,
            &Options {
                path: "Ford-F-150/signalsets/v3/default.json".into(),
                ..Default::default()
            },
        )
        .unwrap();
        let s = i.set.unwrap();
        assert_eq!(
            (s.make.as_str(), s.models),
            ("ford", vec!["F 150".to_string()])
        );
    }

    #[test]
    fn the_import_writes_files_icarus_reads_back() {
        let i = import();
        let files = crate::moddata::set_files(i.set.as_ref().unwrap(), &i.modules);
        assert_eq!(
            crate::moddata::parse_set(&files[0].1).unwrap(),
            i.set.clone().unwrap()
        );
        for (name, text) in &files[1..] {
            let m = crate::moddata::parse_module(text, name).unwrap();
            assert!(i.modules.contains(&m), "{name}");
        }
        assert!(files.iter().any(|f| f.0 == "7A6.3C.toml"));
    }

    /// ICA-82: a signal a correction names (the repository, its header, id and OBDb's unit word) is read in the checked
    /// unit, or marked unchecked as a plain number where only OBDb's unit word is known wrong, each with the source in its
    /// note and in the import's own list; the same id in another repository's set, on another header, or with another unit
    /// word (OBDb corrected it) is imported as OBDb has it. Made-up signals and a made-up table.
    #[test]
    fn a_signal_checked_wrong_on_a_vehicle_is_corrected_as_it_is_imported() {
        const TABLE: &[Correction] = &[
            Correction {
                repo: "Toy-Truck",
                hdr: 0x7A0,
                id: "TOY_DIST",
                given: "kilometers",
                fix: Fix::Unit("mi"),
                why: "made up: counts miles",
            },
            Correction {
                repo: "Toy-Truck",
                hdr: 0x7A0,
                id: "TOY_DUTY",
                given: "kilopascal",
                fix: Fix::Unchecked,
                why: "made up: a duty",
            },
        ];
        let text = r#"{"commands": [
          {"hdr": "7A0", "rax": "7A8", "cmd": {"22": "4A10"}, "freq": 1, "signals": [
            {"id": "TOY_DIST", "name": "Distance", "fmt": {"len": 24, "unit": "kilometers"}},
            {"id": "TOY_DUTY", "name": "Pump duty", "fmt": {"bix": 24, "len": 16, "div": 16, "unit": "kilopascal"}},
            {"id": "TOY_KM", "name": "Other distance", "fmt": {"bix": 40, "len": 8, "unit": "kilometers"}}]},
          {"hdr": "7A2", "cmd": {"22": "4A11"}, "freq": 1, "signals": [
            {"id": "TOY_DIST", "name": "Distance", "fmt": {"len": 24, "unit": "kilometers"}}]},
          {"hdr": "7A4", "cmd": {"22": "4A12"}, "freq": 1, "signals": [
            {"id": "TOY_DUTY", "name": "Pump duty", "fmt": {"len": 8, "unit": "percent"}}]}
        ]}"#;
        let from = |path: &str| {
            let opts = Options {
                path: path.into(),
                name: Some("x".into()),
                ..Default::default()
            };
            parse_with(text, &opts, TABLE, &[]).unwrap()
        };
        let i = from("/somewhere/toy-truck/signalsets/v3/default.json");
        let value = |tx: u32, id: &str| {
            i.modules
                .iter()
                .find(|m| m.module.tx == tx)
                .and_then(|m| m.requests[0].values.iter().find(|v| v.id == id))
                .cloned()
                .unwrap()
        };
        let dist = value(0x7A0, "TOY_DIST");
        assert_eq!(dist.unit, "mi");
        assert!(
            dist.note
                .contains("read in mi, not OBDb's \"kilometers\": made up: counts miles"),
            "{}",
            dist.note
        );
        // the formula is the file's: 100,000 raw is 100,000 mi, not 62,137
        assert_eq!(
            decode(&dist, &[0x01, 0x86, 0xA0, 0, 0, 0]).unwrap().shown,
            Shown::Number(100_000.0)
        );
        assert_eq!(
            crate::moddata::units::shown(&dist.unit, 100_000.0, true),
            (100_000.0, "mi")
        );
        // a duty with a pressure's unit: a plain number with no unit, OBDb's scale kept, marked unchecked
        let duty = value(0x7A0, "TOY_DUTY");
        assert_eq!((duty.unit.as_str(), duty.div), ("", 16.0));
        assert!(
            duty.note.contains(
                "unchecked: OBDb's unit, kilopascal, is wrong for it, and its scale is not checked"
            ),
            "{}",
            duty.note
        );
        assert_eq!(
            crate::moddata::units::shown(&duty.unit, 50.0, true),
            (50.0, "")
        );
        // not named, on another header, or already in OBDb's right unit: as given
        assert_eq!(value(0x7A0, "TOY_KM").unit, "km");
        assert_eq!(value(0x7A2, "TOY_DIST").unit, "km");
        assert_eq!(value(0x7A4, "TOY_DUTY").unit, "%");
        assert!(value(0x7A4, "TOY_DUTY").note.is_empty());
        // listed apart: the checked correction, and the one marked unchecked
        assert_eq!(i.corrected.len(), 1, "{:?}", i.corrected);
        assert!(
            i.corrected[0].starts_with("7A0 22 4A10, TOY_DIST: read in mi"),
            "{:?}",
            i.corrected
        );
        assert_eq!(i.unchecked.len(), 1, "{:?}", i.unchecked);
        assert!(
            i.unchecked[0].starts_with("7A0 22 4A10, TOY_DUTY: a plain number, unchecked"),
            "{:?}",
            i.unchecked
        );
        assert!(
            i.notes.iter().all(|n| !n.contains("OBDb's")),
            "{:?}",
            i.notes
        );
        // another repository's set, or a file from no repository's folder: as OBDb has it
        for path in ["Toy-Van/signalsets/v3/default.json", "default.json"] {
            let other = from(path);
            assert!(
                other.corrected.is_empty() && other.unchecked.is_empty(),
                "{path}"
            );
            assert_eq!(other.modules[0].requests[0].values[0].unit, "km", "{path}");
        }
        // without the table, as OBDb has it
        let plain = parse_with(
            text,
            &Options {
                path: "Toy-Truck/signalsets/v3/default.json".into(),
                ..Default::default()
            },
            &[],
            &[],
        )
        .unwrap();
        assert!(plain.corrected.is_empty() && plain.unchecked.is_empty());
        assert_eq!(plain.modules[0].requests[0].values[0].unit, "km");
    }

    /// Each of Icarus's own corrections takes hold on a signal as its entry describes it (a one-signal set written from
    /// the entry, in its repository's folder), and gives a unit Icarus shows as it is, or none.
    #[test]
    fn each_correction_takes_hold() {
        for c in CORRECTIONS {
            let text = format!(
                r#"{{"commands": [{{"hdr": "{:03X}", "cmd": {{"22": "0001"}}, "freq": 1,
                  "signals": [{{"id": "{}", "name": "x", "fmt": {{"len": 16, "unit": "{}"}}}}]}}]}}"#,
                c.hdr, c.id, c.given
            );
            let i = parse(
                &text,
                &Options {
                    path: format!("{}/signalsets/v3/default.json", c.repo),
                    ..Default::default()
                },
            )
            .unwrap();
            let v = &i.modules[0].requests[0].values[0];
            let want = match c.fix {
                Fix::Unit(u) => u,
                Fix::Unchecked => "",
            };
            assert_eq!(v.unit, want, "{}", c.id);
            assert_eq!(crate::moddata::units::shown(&v.unit, 1.0, true).1, want);
            assert!(!c.why.is_empty(), "{}", c.id);
            assert_eq!(
                (i.corrected.len(), i.unchecked.len()),
                if c.fix == Fix::Unchecked {
                    (0, 1)
                } else {
                    (1, 0)
                },
                "{}",
                c.id
            );
        }
    }

    /// A command laid out by Icarus: OBDb's values replaced or added to, while OBDb's signals are the ones checked,
    /// whatever the file's spacing and key order; imported as OBDb has it, and said, once they change (ICA-268).
    #[test]
    fn a_command_laid_out_wrongly_is_laid_out_again() {
        let set = |signals: &str| {
            format!(
                r#"{{"commands": [{{"hdr": "7A0", "cmd": {{"22": "4A20"}}, "freq": 1, "signals": {signals}}}]}}"#
            )
        };
        let checked =
            r#"[{"id": "TOY_A", "name": "A", "fmt": {"len": 8, "div": 2, "unit": "percent"}}]"#;
        let respaced = r#"[ {"name":"A","fmt":{"unit":"percent","len":8,"div":2},"id":"TOY_A"} ]"#;
        let given: &'static str =
            Box::leak(fingerprint(Some(&serde_json::from_str(checked).unwrap())).into_boxed_str());
        let layout = |keep, hide| Layout {
            repo: "Toy-Truck",
            hdr: 0x7A0,
            ident: 0x4A20,
            given,
            keep,
            hide,
            values: || vec![ValueDef::new("TOY_B", "B", 1, 16)],
            why: "made up: two bytes",
        };
        let from = |signals: &str, path: &str, l: Layout| {
            let opts = Options {
                path: path.into(),
                name: Some("x".into()),
                ..Default::default()
            };
            parse_with(&set(signals), &opts, &[], &[l]).unwrap()
        };
        let ids = |i: &Imported| {
            i.modules[0].requests[0]
                .values
                .iter()
                .map(|v| (v.id.clone(), v.hidden))
                .collect::<Vec<_>>()
        };
        let path = "toy-truck/signalsets/v3/default.json";
        for signals in [checked, respaced] {
            let i = from(signals, path, layout(false, false));
            assert_eq!(ids(&i), [("TOY_B".to_string(), false)]);
            assert_eq!(i.corrected, ["7A0 22 4A20: made up: two bytes"]);
            assert_eq!(i.modules[0].requests[0].min_len, Some(3));
        }
        let both = from(checked, path, layout(true, true));
        assert_eq!(
            ids(&both),
            [("TOY_A".to_string(), true), ("TOY_B".to_string(), true)]
        );
        // changed by OBDb since: as OBDb has it, and said
        let changed = from(&checked.replace("2", "4"), path, layout(false, false));
        assert_eq!(ids(&changed), [("TOY_A".to_string(), false)]);
        assert!(changed.corrected.is_empty());
        assert!(
            changed
                .notes
                .iter()
                .any(|n| n.contains("OBDb changed this command")),
            "{:?}",
            changed.notes
        );
        // another repository's set: left alone, with nothing said
        let other = from(
            checked,
            "Toy-Van/signalsets/v3/default.json",
            layout(false, false),
        );
        assert_eq!(ids(&other), [("TOY_A".to_string(), false)]);
        assert!(!other.notes.iter().any(|n| n.contains("OBDb changed")));
    }

    /// Icarus's own layouts, on made-up answers: each value sound and named once, and reading what its bytes say.
    #[test]
    fn each_layout_reads_what_its_bytes_say() {
        let of = |ident: u16| LAYOUTS.iter().find(|l| l.ident == ident).unwrap();
        let read = |ident: u16, id: &str, data: &[u8]| {
            let v = (of(ident).values)()
                .into_iter()
                .find(|v| v.id == id)
                .unwrap();
            decode(&v, data).map(|d| d.shown)
        };
        for l in LAYOUTS {
            let values = (l.values)();
            for v in &values {
                super::super::check_value(v).unwrap();
                assert_eq!(values.iter().filter(|q| q.id == v.id).count(), 1);
            }
            assert!(l.given.len() == 64 && !l.why.is_empty());
            assert!(l.keep || !values.is_empty());
        }
        let number = |x: f64| Shown::Number(x);
        assert_eq!(
            read(0x1017, "TACOMA_INJ_VOL", &[0x0C, 0x80]).unwrap(),
            number(10.0)
        );
        let direct = [0x07, 0xD0, 0x8B, 0x54];
        assert_eq!(
            read(0x1019, "TACOMA_DIRECT_INJ_TIME", &direct).unwrap(),
            number(2.0)
        );
        assert_eq!(
            read(0x1019, "TACOMA_DIRECT_INJ_TIMING", &direct).unwrap(),
            number(290.0)
        );
        assert_eq!(
            read(
                0x1019,
                "TACOMA_DIRECT_INJ_TIMING",
                &[0x07, 0xD0, 0x80, 0x00]
            )
            .unwrap(),
            number(0.0)
        );
        let pedal = |hi| read(0x1059, "TACOMA_ACCEL_PEDAL", &[60, 110, 40, 80, hi, 0, 0]).unwrap();
        assert_eq!(
            (pedal(0x00), pedal(0x20), pedal(0x40)),
            (number(0.0), number(50.0), number(100.0))
        );
        let window = [2, 0x01, 0x2C, 0, 200];
        assert_eq!(
            read(0x10A5, "TACOMA_IGNITIONS", &window).unwrap(),
            number(300.0)
        );
        assert_eq!(
            read(0x10A5, "TACOMA_MISFIRE_MARGIN_RAW", &window).unwrap(),
            number(200.0)
        );
        // 255: not worked out, so no reading
        assert!(!matches!(
            read(0x10A5, "TACOMA_MISFIRE_MARGIN_RAW", &[0, 0, 0, 0, 255]),
            Ok(Shown::Number(_))
        ));
        assert_eq!(
            read(
                0x1F6D,
                "TACOMA_LOW_FUEL_PRESSURE_TARGET",
                &[0x1B, 0, 0, 0, 0, 0, 0, 40, 0, 0, 0]
            )
            .unwrap(),
            number(400.0)
        );
    }
    /// A module's commands with and without the tester's address are one module's, in either order; two different
    /// addresses stay two (ICA-268: my truck's tire module came in as two files, and neither was read).
    #[test]
    fn a_missing_tester_address_does_not_split_a_module() {
        let set = |testers: [&str; 2]| {
            let cmd = |id: &str, t: &str| {
                let t = if t.is_empty() {
                    String::new()
                } else {
                    format!(r#""tst": "{t}", "#)
                };
                format!(
                    r#"{{"hdr": "7A0", "eax": "2B", {t}"cmd": {{"21": "{id}"}}, "freq": 1,
                      "signals": [{{"id": "TOY_{id}", "name": "T {id}", "fmt": {{"len": 8}}}}]}}"#
                )
            };
            let text = format!(
                r#"{{"commands": [{}, {}]}}"#,
                cmd("01", testers[0]),
                cmd("02", testers[1])
            );
            let opts = Options {
                name: Some("x".into()),
                ..Default::default()
            };
            parse(&text, &opts).unwrap().modules
        };
        for testers in [["2B", ""], ["", "2B"], ["2B", "2B"]] {
            let m = set(testers);
            assert_eq!(m.len(), 1, "{testers:?}");
            assert_eq!((m[0].requests.len(), m[0].module.tester), (2, Some(0x2B)));
        }
        assert_eq!(set(["2B", "F1"]).len(), 2);
    }
}
