//! Module settings: what a dealer tool calls customizations, a feature switched on or off, a value a module keeps (a chime,
//! a lock behavior, a light). Icarus learns them by watching such a tool on my own vehicle's bus (`bus`), keeps them as
//! `[[setting]]` entries in the vehicle's profile, and changes them itself. A setting is written to the module's memory, so it
//! is fenced in, in code:
//!
//! - Only these requests go out: reading and writing one data identifier (UDS `22`/`2E`, KWP2000 `21`/`3B`), the diagnostic
//!   session the module needs (`10 03` and back to `10 01`), tester present, and OBD-II reads for the conditions. Security
//!   access, routines, programming and anything else are refused (`check`).
//! - Airbag (SRS) and occupant-detection modules, immobilizer and key settings and odometer values are never changed, whatever
//!   a definition says; nor is anything in an immobilizer, smart-key or certification module, by address (`fence`), whatever
//!   the setting is called. Such a module's settings are not even read.
//! - Conditions are checked first (by default: engine off, vehicle not moving) and the battery must be measured at 12 V or
//!   more: an adapter that cannot measure it is refused.
//! - The value there before is read and written to the vehicle's change log *before* anything is written; after the write the
//!   value is read back, and if it is not what was written, the old one is written back. `undo` restores the setting's
//!   own last change (`last_change`: the log line with its name, module, identifier and mask).
//! - Every change goes to `~/.local/state/icarus/actions.log` (see `audit`).
//!
//! **Settings that share an identifier** (ICA-102). A module may pack several settings into one data identifier, each in its
//! own bits. Such a setting has a `mask` (as long as its values): a change writes the value read just before with only the
//! masked bits replaced (`(before AND NOT mask) OR (new AND mask)`), the read-back and the put-back look at and touch only
//! those bits, and undo puts back only them. So changing or undoing one setting never puts another back to what it was. A
//! setting without a mask is the whole value, as before. The bus learner gives a learned setting the bits the other tool
//! changed (before XOR after).
//!
//! **Numeric settings** (ICA-186). A setting may be a number instead of a list of named values:
//! `number = { bytes = 2, min = 30, max = 180, scale = 1, unit = "km/h" }`, an unsigned big-endian whole number standing
//! for `raw * scale` in `unit`. It has `values` or `number`, never both and never neither. With a mask, the number sits in
//! the mask's bits (one unbroken run) and the other bits stay as read. A value is typed with a unit ("45mph", "72F",
//! converted from the US unit it is shown in through `moddata::units`); a bare number only where the unit does not
//! convert. The stored number nearest it is written, and refused, before anything is sent, when that falls outside
//! min..max; an undo puts back the logged bytes exactly. It goes through the same `change` as any setting: the same
//! checks, change log, audit line, read-back and put-back, and the same refusals (odometer and immobilizer words, and
//! for a number a distance, a total or a trip; Read-Only, guest). Numeric settings are taken in the built-in profiles and
//! a user's `MAKE.more`, never a user's `MAKE.toml` (`vehicles::More`).

use crate::actuator::{battery_holds, conditions_hold, Condition, Protocol};
use crate::elm::Answer;
use crate::link::Link;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

/// A module setting: its identifier and the values it can take, by name (`values = { off = [0x00], on = [0x01] }`), or a
/// number (`number = { bytes = 2, min = 30, max = 180, scale = 1, unit = "km/h" }`, ICA-186). It has one or the other.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SettingDef {
    pub name: String,
    /// The module's request ID; answers from `rx` (module + 8 unless given).
    pub module: u16,
    #[serde(default)]
    pub rx: Option<u16>,
    /// The address byte of a module behind a gateway (Toyota's body modules at 750). Such an entry is learned and shown;
    /// nothing is sent to it yet (`fence::not_sent_behind`, ICA-274).
    #[serde(default)]
    pub ext: Option<u8>,
    pub protocol: Protocol,
    /// The data identifier (2 bytes for UDS, 1 for KWP2000).
    pub id: u16,
    /// The values it can take, by name. Empty for a numeric setting.
    #[serde(default)]
    pub values: BTreeMap<String, Vec<u8>>,
    /// A numeric setting's number (ICA-186), in place of `values`.
    #[serde(default)]
    pub number: Option<NumberDef>,
    /// The bits of the identifier's value that are this setting's, as long as its values: only they are compared, written
    /// and put back (the rest belong to other settings packed into the same identifier). None: the whole value.
    #[serde(default)]
    pub mask: Option<Vec<u8>>,
    /// Whether the module needs the extended diagnostic session (10 03) to change it (UDS).
    #[serde(default)]
    pub extended: bool,
    #[serde(default = "parked")]
    pub conditions: Vec<Condition>,
    #[serde(default)]
    pub note: String,
    /// Seen working on a vehicle (a learned setting starts unchecked).
    #[serde(default)]
    pub checked: bool,
    /// Where the entry came from (`vehicles::Profile`'s rule for `source`): a learned one names its session's file.
    #[serde(default)]
    pub source: String,
}

/// A numeric setting (ICA-186): an unsigned whole number, big-endian, `bytes` long, that stands for `raw * scale` in
/// `unit`. With the setting's `mask`, the number sits inside the mask's bits (one unbroken run of them), and the other
/// bits are left as they are. `min` and `max` are in `unit`: a value outside them is refused before anything is sent.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NumberDef {
    pub bytes: usize,
    pub min: f64,
    pub max: f64,
    pub scale: f64,
    /// The module's own unit ("km/h", "°C", "s"; empty for a count). Shown in US units where it converts.
    pub unit: String,
}

fn parked() -> Vec<Condition> {
    vec![Condition::EngineOff, Condition::Stationary]
}

/// Below this the module may not finish writing its memory.
const MIN_VOLTS: f64 = 12.0;
/// A setting is short: longer data is not a setting.
const MAX_LEN: usize = 16;
/// 2^53: whole numbers up to here are exact in an f64, so a numeric setting's stored number stays below it.
const EXACT: f64 = 9_007_199_254_740_992.0;
/// Distance units, as their letters alone (lowercase): a number in one could be an odometer.
const DISTANCE_UNITS: &[&str] = &[
    "km",
    "kilometer",
    "kilometers",
    "kilometre",
    "kilometres",
    "mi",
    "mile",
    "miles",
    "m",
    "meter",
    "meters",
    "metre",
    "metres",
    "ft",
    "foot",
    "feet",
    "yd",
    "yard",
    "yards",
];
/// Units a number of 3 bytes or more may be in, as their letters alone (lowercase): time, speed, temperature, pressure,
/// flow, torque, electricity, engine speed, frequency, light. Not a distance, and never no unit at all.
const KNOWN_UNITS: &[&str] = &[
    "s", "ms", "min", "h", "kmh", "mph", "c", "f", "kpa", "psi", "bar", "lh", "galh", "nm", "lbft",
    "v", "mv", "a", "ma", "rpm", "hz", "lx",
];

impl SettingDef {
    pub fn rx(&self) -> u16 {
        self.rx.unwrap_or(self.module + 8)
    }

    /// Where the module is: its request ID, and its address byte behind a gateway ("7C0", "750.40").
    pub fn at(&self) -> crate::fence::At {
        crate::fence::At {
            id: self.module,
            ext: self.ext,
        }
    }

    /// Why this definition is refused, whatever it says.
    pub fn refused(&self) -> Option<String> {
        let words = format!("{} {}", self.name, self.note).to_lowercase();
        if let Some(why) = crate::actuator::not_one_module(self.module) {
            return Some(why);
        }
        // the one airbag check (actuator::is_airbag), by request ID, answer ID and name
        if crate::actuator::is_airbag(self.module.into(), &words)
            || crate::actuator::is_airbag(self.rx().into(), "")
        {
            return Some("airbag and occupant-detection modules are never changed".into());
        }
        if [
            "immobil",
            "transponder",
            "smart key",
            "key code",
            "pats",
            "anti-theft",
            "antitheft",
        ]
        .iter()
        .any(|w| words.contains(w))
        {
            return Some("immobilizer and key settings are never changed".into());
        }
        if ["odometer", "mileage", "odo "]
            .iter()
            .any(|w| words.contains(w))
        {
            return Some("odometer values are never changed".into());
        }
        // a number could be a distance kept by the module under another name (ICA-186 review): numeric settings only, so
        // a named value such as "trip computer: on" is not caught
        if self.number.is_some()
            && ["distance", "total", "trip"]
                .iter()
                .any(|w| words.contains(w))
        {
            return Some(
                "odometer values are never changed: a number named for a distance, a total or a trip could be one"
                    .into(),
            );
        }
        if self.protocol == Protocol::Kwp && self.id > 0xFF {
            return Some("a KWP2000 local identifier is one byte".into());
        }
        if self.module > 0x7FF || self.rx() > 0x7FF {
            return Some("not an 11-bit CAN ID".into());
        }
        let len = match (&self.number, self.values.is_empty()) {
            (Some(_), false) => {
                return Some("a setting has values or a number, never both".into());
            }
            (None, true) => {
                return Some(
                    "a setting needs values (named values) or a number, and has neither".into(),
                );
            }
            (Some(n), true) => {
                if n.bytes == 0 || n.bytes > 8 {
                    return Some("a number is 1 to 8 bytes".into());
                }
                n.bytes
            }
            (None, false) => {
                let mut lens = self.values.values().map(Vec::len);
                let len = lens.next().unwrap_or(0);
                if len == 0 || len > MAX_LEN || lens.any(|l| l != len) {
                    return Some(format!(
                        "every value is the same length, 1 to {MAX_LEN} bytes"
                    ));
                }
                len
            }
        };
        match &self.mask {
            Some(m) if m.len() != len => {
                return Some(format!(
                    "the mask is as long as the values ({len} byte(s)), not {}",
                    m.len()
                ))
            }
            Some(m) if m.iter().all(|&b| b == 0) => {
                return Some("a mask of no bits leaves nothing to change".into())
            }
            _ => {}
        }
        self.number.as_ref().and_then(|n| self.number_refused(n))
    }

    /// Why a numeric setting's number is refused: a scale or a range that is not a number, a range backwards or below
    /// zero (the number is unsigned), a mask whose bits are not one unbroken run, or a `max` that does not fit its bits.
    fn number_refused(&self, n: &NumberDef) -> Option<String> {
        if !(n.scale.is_finite() && n.scale > 0.0) {
            return Some("a number's scale is above 0".into());
        }
        if !(n.min.is_finite() && n.max.is_finite()) || n.min < 0.0 || n.min > n.max {
            return Some("a number's min and max are 0 or more, min no more than max".into());
        }
        if n.unit.chars().count() > 12 || n.unit.chars().any(char::is_control) {
            return Some("a number's unit is a short word (km/h, °C, s)".into());
        }
        // a distance that could be an odometer: 3 bytes or more, or up to 10,000 or more; the unit's letters alone, so a
        // scaled form ("0.1km", "10 m") is the distance it scales
        let letters: String = n
            .unit
            .to_lowercase()
            .chars()
            .filter(|c| c.is_alphabetic())
            .collect();
        let distance = DISTANCE_UNITS.contains(&letters.as_str());
        if distance && (n.bytes >= 3 || n.max >= 10_000.0) {
            return Some(
                "odometer values are never changed: a distance of 3 bytes or more, or reaching 10,000, could be one"
                    .into(),
            );
        }
        // 3 bytes or more of a number in no unit, or one Icarus does not know, could be an odometer under another name
        // ("K factor", a count of pulses): refused (ICA-186 review)
        if n.bytes >= 3 && !KNOWN_UNITS.contains(&letters.as_str()) {
            return Some(format!(
                "odometer values are never changed: a number of {} bytes in {} could be one",
                n.bytes,
                if n.unit.trim().is_empty() {
                    "no unit".to_string()
                } else {
                    format!("{:?}, a unit Icarus does not know,", n.unit)
                }
            ));
        }
        let (field, _) = self.field();
        if field.count_ones() != 64 - field.leading_zeros() - field.trailing_zeros() {
            return Some("a number's mask is one unbroken run of bits".into());
        }
        // whole numbers stay exact in an f64 up to 2^53: past that a value would be rounded without a word
        if (n.max / n.scale).round() > EXACT {
            return Some(format!(
                "a number's max over its scale ({}) is more than 2^53, past what Icarus keeps exact",
                num(n.max / n.scale)
            ));
        }
        let top = field >> field.trailing_zeros();
        if (n.max / n.scale).round() as u64 > top {
            return Some(format!(
                "a number's max ({}) does not fit its {} bit(s) at a scale of {}",
                num(n.max),
                field.count_ones(),
                num(n.scale)
            ));
        }
        None
    }

    /// A numeric setting's bits in the whole value, as one big-endian number, and how far up they sit (the mask's, else
    /// every bit of its bytes).
    fn field(&self) -> (u64, u32) {
        let bytes = self.number.as_ref().map_or(0, |n| n.bytes).min(8);
        let whole = match &self.mask {
            Some(m) => m.iter().take(8).fold(0u64, |a, b| (a << 8) | *b as u64),
            None if bytes == 8 => u64::MAX,
            None => (1u64 << (bytes * 8)) - 1,
        };
        (whole, whole.trailing_zeros().min(63))
    }

    /// How many bytes a value of this setting is: its number's, else its values'.
    pub fn value_len(&self) -> usize {
        match &self.number {
            Some(n) => n.bytes,
            None => self.values.values().next().map(Vec::len).unwrap_or(0),
        }
    }

    /// A numeric setting's number in a value as read (in its own unit), when it is one and the value is its length.
    pub fn number_in(&self, value: &[u8]) -> Option<f64> {
        let n = self.number.as_ref()?;
        if value.len() != n.bytes || n.bytes > 8 {
            return None;
        }
        let whole = value.iter().fold(0u64, |a, b| (a << 8) | *b as u64);
        let (field, shift) = self.field();
        Some(((whole & field) >> shift) as f64 * n.scale)
    }

    /// The bytes for `x` (in the setting's own unit): the stored number nearest it, refused when that is outside min..max.
    /// With a mask, only the mask's bits are set (a change takes the others from the value read just before).
    pub fn number_bytes(&self, x: f64) -> Result<Vec<u8>, String> {
        let n = self
            .number
            .as_ref()
            .ok_or_else(|| format!("{} is not a numeric setting", self.name))?;
        if let Some(why) = self.refused() {
            return Err(why);
        }
        if !x.is_finite() {
            return Err("not a number".into());
        }
        let raw = (x / n.scale).round();
        let outside = || {
            format!(
                "{} takes {} to {}: {} is outside it",
                self.name,
                self.amount(n.min, true),
                self.amount(n.max, true),
                self.amount(raw * n.scale, false)
            )
        };
        // compared as whole stored numbers (exact up to 2^53, which `refused` holds max to); a hair of slack for the
        // scale's rounding (0.1 * 3 is not quite 0.3)
        let (lo, hi) = self.raw_range(n);
        if !(0.0..=EXACT).contains(&raw) {
            return Err(outside());
        }
        let raw = raw as u64;
        if raw < lo || raw > hi {
            return Err(outside());
        }
        let (field, shift) = self.field();
        let placed = raw << shift;
        if placed & !field != 0 || raw > (field >> shift) {
            return Err(format!("{raw} does not fit the setting's bits"));
        }
        Ok(placed.to_be_bytes()[8 - n.bytes..].to_vec())
    }

    /// The stored numbers min and max allow, as whole numbers: min over the scale rounded up, max rounded down.
    fn raw_range(&self, n: &NumberDef) -> (u64, u64) {
        let lo = (n.min / n.scale - 1e-9).ceil().clamp(0.0, EXACT) as u64;
        let hi = (n.max / n.scale + 1e-9).floor().clamp(0.0, EXACT) as u64;
        (lo, hi)
    }

    /// Whether a value's number (its stored whole number) is within min..max.
    pub fn number_within(&self, value: &[u8]) -> bool {
        let Some(n) = &self.number else {
            return true;
        };
        if value.len() != n.bytes || n.bytes > 8 {
            return false;
        }
        let whole = value.iter().fold(0u64, |a, b| (a << 8) | *b as u64);
        let (field, shift) = self.field();
        let raw = (whole & field) >> shift;
        let (lo, hi) = self.raw_range(n);
        (lo..=hi).contains(&raw)
    }

    /// `x` (in the setting's own unit) as shown: "44.74 mph (72 km/h)" where its unit converts and `us`, else "72 km/h".
    fn amount(&self, x: f64, us: bool) -> String {
        let unit = self.number.as_ref().map_or("", |n| n.unit.as_str());
        let own = format!("{} {unit}", num(x)).trim_end().to_string();
        let (v, u) = icarus_core::moddata::units::shown(unit, x, us);
        if u == unit {
            own
        } else {
            format!("{} {u} ({own})", num(v))
        }
    }

    /// The bytes for a value as typed: one of the setting's names, or for a numeric setting a number. A number with a unit
    /// ("45mph", "72 °F", "116 km/h") is converted from it, and only its own unit or the US unit it is shown in are taken.
    /// A bare number is taken only where the unit does not convert ("30" seconds); "72" for a km/h setting is refused,
    /// since it could be meant in either.
    pub fn parse_value(&self, typed: &str) -> Result<Vec<u8>, String> {
        let Some(n) = &self.number else {
            return self.values.get(typed.trim()).cloned().ok_or_else(|| {
                format!(
                    "{} takes {} (a value not seen on the vehicle goes into its profile first)",
                    self.name,
                    self.values
                        .keys()
                        .map(String::as_str)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            });
        };
        if let Some(why) = self.refused() {
            return Err(why);
        }
        let t = typed.trim();
        let end = t
            .char_indices()
            .find(|(i, c)| !(c.is_ascii_digit() || *c == '.' || (*i == 0 && "+-".contains(*c))))
            .map_or(t.len(), |(i, _)| i);
        let (number, unit) = (&t[..end], t[end..].trim());
        let x: f64 = number
            .parse()
            .ok()
            .filter(|x: &f64| x.is_finite())
            .ok_or_else(|| format!("{typed:?} is not a number ({})", self.takes()))?;
        let us_unit = icarus_core::moddata::units::shown(&n.unit, 0.0, true).1;
        // a unit that converts is shown one way and kept the other, so a bare number could be read either way: it is
        // refused, as a bare number is on the Maps page (ICA-142); a unit that does not convert takes a bare number
        if unit.is_empty() && us_unit != n.unit {
            return Err(format!(
                "{} is shown in {us_unit} and kept in {}: name the unit, as in {}{us_unit} or {} {}",
                self.name,
                n.unit,
                num(x),
                num(x),
                n.unit
            ));
        }
        let x = if unit.is_empty() || unit_key(unit) == unit_key(&n.unit) {
            x
        } else if us_unit != n.unit && unit_key(unit) == unit_key(us_unit) {
            icarus_core::moddata::units::from_shown(&n.unit, x)
        } else {
            return Err(format!(
                "{} is set in {}: type a number{}",
                self.name,
                if n.unit.is_empty() {
                    "a count"
                } else {
                    &n.unit
                },
                if us_unit != n.unit {
                    format!(" in {} or {us_unit}", n.unit)
                } else {
                    String::new()
                }
            ));
        };
        self.number_bytes(x)
    }

    /// What a setting takes, in words: its names, or a numeric setting's range ("30 to 180 km/h (18.64 to 111.85 mph)").
    pub fn takes(&self) -> String {
        match &self.number {
            Some(n) => {
                let own = format!("{} to {} {}", num(n.min), num(n.max), n.unit);
                let (lo, u) = icarus_core::moddata::units::shown(&n.unit, n.min, true);
                if u == n.unit {
                    format!("a number, {}", own.trim_end())
                } else {
                    let hi = icarus_core::moddata::units::shown(&n.unit, n.max, true).0;
                    format!("a number, {own} ({} to {} {u})", num(lo), num(hi))
                }
            }
            None => self
                .values
                .keys()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(", "),
        }
    }

    /// Why Icarus will not touch this setting now: `refused`, or a key module at its address (`fence`).
    fn allowed(&self) -> Result<(), String> {
        if let Some(why) = self.refused() {
            return Err(why);
        }
        match crate::fence::current()
            .refuses_at(self.at(), self.rx().into())
            .or_else(|| crate::fence::not_sent_behind(self.at()))
        {
            Some(why) => Err(why),
            None => Ok(()),
        }
    }

    /// `value` with only this setting's bits kept (the whole value without a mask).
    pub fn masked(&self, value: &[u8]) -> Vec<u8> {
        match &self.mask {
            Some(m) => value.iter().zip(m).map(|(v, m)| v & m).collect(),
            None => value.to_vec(),
        }
    }

    /// Whether two values are the same as far as this setting goes (its masked bits).
    pub fn same(&self, a: &[u8], b: &[u8]) -> bool {
        a.len() == b.len() && self.masked(a) == self.masked(b)
    }

    /// The identifier's value with this setting's bits taken from `new` and every other bit from `now` (the value read
    /// just before): what a change writes. Without a mask, `new`.
    pub fn apply(&self, now: &[u8], new: &[u8]) -> Vec<u8> {
        match &self.mask {
            Some(m) if now.len() == m.len() && new.len() == m.len() => now
                .iter()
                .zip(new)
                .zip(m)
                .map(|((n, v), m)| (n & !m) | (v & m))
                .collect(),
            _ => new.to_vec(),
        }
    }

    fn read_request(&self) -> Vec<u8> {
        match self.protocol {
            Protocol::Uds => vec![0x22, (self.id >> 8) as u8, self.id as u8],
            Protocol::Kwp => vec![0x21, self.id as u8],
        }
    }

    fn write_request(&self, value: &[u8]) -> Vec<u8> {
        let mut r = match self.protocol {
            Protocol::Uds => vec![0x2E, (self.id >> 8) as u8, self.id as u8],
            Protocol::Kwp => vec![0x3B, self.id as u8],
        };
        r.extend_from_slice(value);
        r
    }

    /// The value's bytes from a read answer (62 hi lo ... / 61 lid ...).
    fn value_in(&self, a: &Answer) -> Option<Vec<u8>> {
        match (self.protocol, a.data.as_slice()) {
            (Protocol::Uds, [0x62, hi, lo, v @ ..])
                if u16::from_be_bytes([*hi, *lo]) == self.id && !v.is_empty() =>
            {
                Some(v.to_vec())
            }
            (Protocol::Kwp, [0x61, lid, v @ ..]) if *lid as u16 == self.id && !v.is_empty() => {
                Some(v.to_vec())
            }
            _ => None,
        }
    }

    /// A value in words: its name, else its bytes (with a mask, only the setting's bits and the mask); a numeric
    /// setting's number in its unit, in US units where that is the custom here (`units::us_customary`).
    pub fn show(&self, value: &[u8]) -> String {
        self.show_in(value, icarus_core::moddata::units::us_customary())
    }

    /// `show`, in US units (mph, °F) where the unit converts when `us`.
    pub fn show_in(&self, value: &[u8], us: bool) -> String {
        if let Some(n) = &self.number {
            return match self.number_in(value) {
                Some(x) if x < n.min || x > n.max => format!(
                    "{} (outside {} to {})",
                    self.amount(x, us),
                    num(n.min),
                    num(n.max)
                ),
                Some(x) => self.amount(x, us),
                None => format!("{} (not {} byte(s) long)", hexs(value), n.bytes),
            };
        }
        match (self.name_of(value), &self.mask) {
            (Some(n), _) => n.to_string(),
            (None, None) => format!("{} (not one of its values)", hexs(value)),
            (None, Some(m)) => format!(
                "{} in the bits {} (not one of its values)",
                hexs(&self.masked(value)),
                hexs(m)
            ),
        }
    }

    /// The name of a value, when it is one of the setting's (compared on its masked bits).
    pub fn name_of(&self, value: &[u8]) -> Option<&str> {
        self.values
            .iter()
            .find(|(_, v)| self.same(v, value))
            .map(|(n, _)| n.as_str())
    }
}

/// The only requests the settings path sends.
pub fn check(data: &[u8]) -> Result<(), String> {
    let ok = match data {
        [0x10, 0x01 | 0x03] => true,
        [0x3E, 0x00 | 0x80] => true,
        [0x22, _, _] | [0x21, _] => true,
        [0x2E, _, _, v @ ..] => !v.is_empty() && v.len() <= MAX_LEN,
        [0x3B, _, v @ ..] => !v.is_empty() && v.len() <= MAX_LEN,
        [0x01, _] => true,
        _ => false,
    };
    if ok {
        Ok(())
    } else {
        Err(format!(
            "refused: {data:02X?} is not a request the settings path sends"
        ))
    }
}

fn send(link: &mut dyn Link, s: &SettingDef, data: &[u8]) -> Result<Answer, String> {
    send_told(link, s, data).map_err(|(_, why)| why)
}

/// `send`, saying whether a failure was the module's own refusal (`7F`: true), or no answer, an adapter error or a module
/// that stayed busy (false), after which the module may have done what was asked all the same.
fn send_told(link: &mut dyn Link, s: &SettingDef, data: &[u8]) -> Result<Answer, (bool, String)> {
    check(data).map_err(|e| (false, e))?;
    if let Some(why) = crate::fence::not_sent_behind(s.at()) {
        return Err((false, why));
    }
    for _ in 0..4 {
        let a = link
            .request_to(s.module.into(), s.rx().into(), data)
            .map_err(|e| (false, e.to_string()))?;
        let Some(a) = a.into_iter().last() else {
            return Err((false, "no answer".into()));
        };
        match a.refusal() {
            Some((_, 0x78)) | Some((_, 0x21)) => std::thread::sleep(Duration::from_millis(300)),
            Some((_, code)) => {
                return Err((
                    true,
                    format!("the module refused: {}", crate::uds::nrc(code)),
                ))
            }
            // a session change is taken only with its own session echoed (50 03, 50 01), as `sessionread` takes it
            // (ICA-186 review): 50 with another session is not this answer
            None if data[0] == 0x10 && a.data.get(..2) != Some(&[0x50, data[1]][..]) => {
                return Err((
                    false,
                    format!("an answer that is not this session's: {:02X?}", a.data),
                ))
            }
            None => return Ok(a),
        }
    }
    Err((false, "the module stayed busy".into()))
}

/// What is said when a module did not go back to its default session after a change: loudly, with how it gets there by
/// itself (as `sessionread` says it).
fn not_back(s: &SettingDef, why: &str) -> String {
    let w = format!(
        "WARNING: module {:03X} did not go back to its default session (10 01: {why}). It leaves the extended session \
         by itself a few seconds after the last request (its S3 timer, about 5 s); if in doubt, switch the ignition off \
         and on",
        s.module
    );
    crate::audit::log(&format!(
        "setting {:?} on {:03X}: 10 01 failed ({why})",
        s.name, s.module
    ));
    w
}

/// The setting's value now (and its name, when it is one of the setting's values). Reads only.
/// Not on a module that could be the airbag module where the vehicle's profile names none (`vehicles::caution_holds`,
/// ICA-200): module data reads nothing there either.
pub fn read(link: &mut dyn Link, s: &SettingDef) -> Result<(Vec<u8>, Option<String>), String> {
    s.allowed()?;
    crate::vehicles::caution_holds(link, s.module, s.rx(), "reading a setting")?;
    read_value(link, s)
}

/// `read` once its checks have passed (a change reads before and after writing, past the same checks).
fn read_value(link: &mut dyn Link, s: &SettingDef) -> Result<(Vec<u8>, Option<String>), String> {
    s.allowed()?;
    let a = send(link, s, &s.read_request())?;
    let v = s
        .value_in(&a)
        .ok_or_else(|| format!("an answer that is not the value: {:02X?}", a.data))?;
    let name = s.name_of(&v).map(str::to_string);
    Ok((v, name))
}

/// One change, as the vehicle's change log keeps it: the identifier's whole value before and after, and the setting's
/// mask when it has one (the bits that changed are only those).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub setting: String,
    pub module: u16,
    pub id: u16,
    pub before: Vec<u8>,
    pub after: Vec<u8>,
    pub mask: Option<Vec<u8>>,
}

impl Change {
    fn line(&self, when: &str) -> String {
        let mut l = format!(
            "{when}\t{}\t{:03X}\t{:04X}\t{}\t{}",
            log_name(&self.setting),
            self.module,
            self.id,
            hexs(&self.before),
            hexs(&self.after)
        );
        if let Some(m) = &self.mask {
            l += &format!("\t{}", hexs(m));
        }
        l
    }
}

/// A setting's name as a field of the change log: a tab or a line break in it would split the line.
fn log_name(name: &str) -> String {
    name.replace(['\t', '\n', '\r'], " ")
}

fn hexs(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect()
}

/// A number as shown: up to two decimals, without trailing zeros ("72", "44.74", "0.5").
fn num(x: f64) -> String {
    let t = format!("{x:.2}");
    let t = t.trim_end_matches('0').trim_end_matches('.');
    if t == "-0" {
        "0".into()
    } else {
        t.to_string()
    }
}

/// A unit as typed, for comparing: lowercase, without spaces, degree signs or "deg" ("°F", "F", "deg f" alike), and
/// "kph" taken for km/h.
fn unit_key(u: &str) -> String {
    let k: String = u
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '°')
        .collect();
    let k = k.strip_prefix("deg").unwrap_or(&k).to_string();
    match k.as_str() {
        "kph" | "kmh" | "kmph" => "km/h".into(),
        "lbft" | "ft-lb" | "ftlb" => "lb-ft".into(),
        _ => k,
    }
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.is_empty() || !s.len().is_multiple_of(2) || !s.is_ascii() {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok())
        .collect()
}

/// The vehicle's change log (`Logs/settings-changes.tsv` in its folder): when, setting, module, identifier, before, after,
/// and the mask of a setting that has one.
pub fn log_path(vehicle_dir: &Path) -> std::path::PathBuf {
    vehicle_dir.join("Logs").join("settings-changes.tsv")
}

/// The change log for the vehicle with this VIN (`garage::logs_dir`).
pub fn log_for(vin: Option<&str>) -> Result<std::path::PathBuf, String> {
    Ok(crate::garage::logs_dir(vin)?.join("settings-changes.tsv"))
}

fn append(log: &Path, c: &Change) -> Result<(), String> {
    // never reached in a guest session, which changes no setting (ICA-172): asked all the same
    crate::guest::writes("a setting's change")?;
    if let Some(d) = log.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    use std::io::Write;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(log)
        .map_err(|e| format!("{}: {e}", log.display()))?;
    writeln!(f, "{}", c.line(&crate::report::now())).map_err(|e| e.to_string())
}

/// The last change of this setting in the log: a line with its name, module, identifier and mask (a line without a mask is
/// a setting without one), so the change of another setting on the same identifier (packed into other bits, given the
/// same bits under another name, or a whole-value setting beside it) is never taken for it, and an undo puts back only the
/// setting it names (ICA-201). A setting renamed since its change has no change under its new name.
pub fn last_change(log: &Path, s: &SettingDef) -> Option<Change> {
    // the log's lines hold no address byte, and nothing behind a gateway is changed: no line there is this setting's
    if s.ext.is_some() {
        return None;
    }
    let text = std::fs::read_to_string(log).ok()?;
    text.lines().rev().find_map(|l| {
        let f: Vec<&str> = l.split('\t').collect();
        let (name, module, id, before, after, mask) = match f.as_slice() {
            [_, name, module, id, before, after] => (name, module, id, before, after, None),
            [_, name, module, id, before, after, mask] => {
                (name, module, id, before, after, Some(unhex(mask)?))
            }
            _ => return None,
        };
        let (module, id) = (
            u16::from_str_radix(module, 16).ok()?,
            u16::from_str_radix(id, 16).ok()?,
        );
        if *name != log_name(&s.name) || module != s.module || id != s.id || mask != s.mask {
            return None;
        }
        Some(Change {
            setting: name.to_string(),
            module,
            id,
            before: unhex(before)?,
            after: unhex(after)?,
            mask,
        })
    })
}

/// Whether the setting can be changed now: the battery measured at 12 V or more (an adapter that cannot measure it is
/// refused) and the setting's conditions (checked again by `change`).
pub fn ready(link: &mut dyn Link, s: &SettingDef) -> Result<(), String> {
    s.allowed()?;
    battery_holds(link, MIN_VOLTS, "changing a setting")?;
    conditions_hold(link, &s.conditions)
}

/// What to say of the battery before a setting is changed (ICA-111): between 12.0 and 12.4 V the change goes ahead and
/// a charger is safer (`actuator::battery_advice`). Words only; `ready` and `change` refuse under 12 V as before.
pub fn battery_advice(link: &mut dyn Link) -> Option<String> {
    crate::actuator::battery_advice(link, MIN_VOLTS)
}

/// `battery_advice` for a reading already taken (the window reads it when a change is about to be confirmed).
pub fn battery_advice_at(volts: f64) -> Option<String> {
    crate::actuator::battery_advice_at(volts, MIN_VOLTS)
}

/// Changes the setting to `value` (bytes): conditions and battery first, the value there before read and written to `log`,
/// the new one written and read back (the old one written back if it did not take). With a mask, only the setting's bits
/// are taken from `value`, and the read-back and the put-back look at and touch only them. Returns the change, or None
/// when the setting already had that value (nothing written).
pub fn change(
    link: &mut dyn Link,
    s: &SettingDef,
    value: &[u8],
    log: &Path,
) -> Result<Option<Change>, String> {
    change_to(link, s, value, log, true)
}

/// `change`; `new_value` when `value` is a new one (typed or chosen), whose number a numeric setting checks against its
/// range before anything is sent. An undo puts back the exact bytes the log kept, whatever the range says: a module's
/// own value before (00 00 for "off") may be outside it, and the way back must stay open (ICA-186 review).
fn change_to(
    link: &mut dyn Link,
    s: &SettingDef,
    value: &[u8],
    log: &Path,
    new_value: bool,
) -> Result<Option<Change>, String> {
    s.allowed()?;
    crate::lock::writes_allowed(link)?;
    let len = s.value_len();
    if value.len() != len {
        return Err(format!("{} takes {len} byte(s)", s.name));
    }
    // a new numeric value outside its range is refused before anything is sent (ICA-186)
    if new_value && !s.number_within(value) {
        return Err(format!(
            "not changed: {} is outside what {} takes ({})",
            s.show_in(value, false),
            s.name,
            s.takes()
        ));
    }
    ready(link, s)?;
    // where the vehicle's profile names no airbag module, not on a module it does not name (ICA-200)
    crate::vehicles::caution_holds(link, s.module, s.rx(), "changing a setting")?;
    let session = s.extended && s.protocol == Protocol::Uds;
    if session {
        match send_told(link, s, &[0x10, 0x03]) {
            Ok(_) => {}
            // refused: the module stayed in its default session, and nothing more is sent
            Err((true, why)) => return Err(why),
            // no answer, or the adapter's error: the module may have entered the session all the same, so it is asked
            // back to its default one before the error is given
            Err((false, why)) => {
                let back = match send(link, s, &[0x10, 0x01]) {
                    Ok(_) => String::new(),
                    Err(e) => format!("; {}", not_back(s, &e)),
                };
                return Err(format!(
                    "not changed: the extended session could not be opened ({why}){back}"
                ));
            }
        }
    }
    let result = (|| {
        let (before, _) = read_value(link, s)?;
        if s.mask.is_some() && before.len() != len {
            return Err(format!(
                "not changed: the module's value is {} byte(s), and {} covers {len}, so its other bits cannot be kept",
                before.len(),
                s.name
            ));
        }
        // the identifier's whole value as it will be: this setting's bits from `value`, every other bit as it is now
        let target = s.apply(&before, value);
        if target == before {
            return Ok(None);
        }
        let c = Change {
            setting: s.name.clone(),
            module: s.module,
            id: s.id,
            before: before.clone(),
            after: target.clone(),
            mask: s.mask.clone(),
        };
        // the way back is on disk before anything is written
        append(log, &c)
            .map_err(|e| format!("not changed: the change log could not be written ({e})"))?;
        send(link, s, &s.write_request(&target))?;
        let (now, _) = read_value(link, s)?;
        if !s.same(&now, &target) {
            // only this setting's bits go back: whatever the module did with the others stays as it is
            let back = s.apply(&now, &before);
            let sent = send(link, s, &s.write_request(&back));
            return Err(format!(
                "the module kept {} instead of {}; {}",
                hexs(&now),
                hexs(&target),
                if sent.is_ok() {
                    format!("{} written back", hexs(&back))
                } else {
                    "writing the old value back failed too".into()
                }
            ));
        }
        crate::audit::log(&format!(
            "setting {:?} on {:03X} {:04X}: {} -> {}{}",
            s.name,
            s.module,
            s.id,
            hexs(&before),
            hexs(&target),
            s.mask
                .as_ref()
                .map(|m| format!(" (bits {})", hexs(m)))
                .unwrap_or_default()
        ));
        Ok(Some(c))
    })();
    // back to the default session, whatever happened; a failure is said, never dropped (a change made and read back is
    // still said as made)
    if session {
        if let Err(e) = send(link, s, &[0x10, 0x01]) {
            let warn = not_back(s, &e);
            return Err(match result {
                Ok(Some(c)) => format!(
                    "{CHANGED_BUT}{warn}. The change itself was made: {} -> {} (read back from the module)",
                    s.show(&c.before),
                    s.show(&c.after)
                ),
                Ok(None) => format!("{ALREADY_BUT}{warn}"),
                Err(why) => format!("{why}; {warn}"),
            });
        }
    }
    result
}

/// How `change`'s error begins when the change was made and read back, but the module did not go back to its default
/// session afterward: a write that worked, said with its warning, never as "not changed" (`done_but`).
pub const CHANGED_BUT: &str = "Changed, but: ";
/// The same when nothing needed changing (already so) and the module did not go back.
pub const ALREADY_BUT: &str = "Already so, but: ";

/// Whether `change`'s (or `undo`'s) error is one of a setting that is as asked, made or already so, with a warning
/// that its module did not go back to its default session (`CHANGED_BUT`, `ALREADY_BUT`): the window and the command
/// say it as done, with the warning, not as "not changed". Keeps `change`'s `Result<Option<Change>, String>`, which the
/// window's worker hands on as it is.
pub fn done_but(msg: &str) -> bool {
    msg.starts_with(CHANGED_BUT) || msg.starts_with(ALREADY_BUT)
}

/// Puts the setting back to what it was before its last change in `log` (with a mask, only its own bits: a setting
/// packed into the same identifier and changed since keeps its value).
///
/// Only when the module still holds what that change left (its bits, compared as `same` does): a log names no VIN and
/// no module's serial, and some logs are shared (a bench label's, the simulated vehicle's and replayed captures', which
/// VIN-less and masked vehicles use too), so another module's value from before must never be written to this one
/// (ICA-186 review). A log in the shared simulated or replay folder is never undone on a real link at all.
pub fn undo(link: &mut dyn Link, s: &SettingDef, log: &Path) -> Result<Option<Change>, String> {
    let last = last_change(log, s)
        .ok_or_else(|| format!("no change of {} in {}", s.name, log.display()))?;
    if let Some(why) = shared_log_refused(log, link.stand_in()) {
        return Err(why);
    }
    let (now, _) = read(link, s)?;
    if !s.same(&now, &last.after) {
        return Err(format!(
            "the module now holds {}, not the {} this change left: not undone",
            s.show(&now),
            s.show(&last.after)
        ));
    }
    change_to(link, s, &last.before, log, false)
}

/// Why an undo from `log` is refused on a link that is (`stand_in`) or is not a stand-in: a log in the folder the
/// simulated vehicle and replayed captures share (`garage::shared_logs`) is never undone on a real vehicle, whose
/// module it never came from.
pub fn shared_log_refused(log: &Path, stand_in: Option<crate::link::StandIn>) -> Option<String> {
    let whose = crate::garage::shared_logs(log)?;
    stand_in.is_none().then(|| {
        format!(
            "not undone: {} is {whose} change log, shared by every vehicle without a VIN of its own, and this is a real \
             vehicle",
            log.display()
        )
    })
}

/// A `[[setting]]` entry for a vehicle profile.
pub fn to_toml(s: &SettingDef) -> String {
    let mut t = format!(
        "[[setting]]\nname = {}\nmodule = 0x{:03X}\n",
        crate::vehicles::toml_string(&s.name),
        s.module
    );
    if let Some(rx) = s.rx {
        t += &format!("rx = 0x{rx:03X}\n");
    }
    if let Some(ext) = s.ext {
        t += &format!("ext = 0x{ext:02X}\n");
    }
    t += &format!(
        "protocol = \"{}\"\nid = 0x{:X}\n",
        if s.protocol == Protocol::Uds {
            "uds"
        } else {
            "kwp"
        },
        s.id
    );
    let vals: Vec<String> = s
        .values
        .iter()
        .map(|(n, v)| {
            format!(
                "{} = [{}]",
                toml_key(n),
                v.iter()
                    .map(|b| format!("0x{b:02X}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        })
        .collect();
    match &s.number {
        // a float written as TOML takes it back the same (Rust's shortest form, with a ".0" on a whole number)
        Some(n) => {
            t += &format!(
                "number = {{ bytes = {}, min = {:?}, max = {:?}, scale = {:?}, unit = {} }}\n",
                n.bytes,
                n.min,
                n.max,
                n.scale,
                crate::vehicles::toml_string(&n.unit)
            )
        }
        None => t += &format!("values = {{ {} }}\n", vals.join(", ")),
    }
    if let Some(m) = &s.mask {
        t += &format!(
            "mask = [{}]\n",
            m.iter()
                .map(|b| format!("0x{b:02X}"))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    if s.extended {
        t += "extended = true\n";
    }
    if s.conditions != parked() {
        let c: Vec<&str> = s
            .conditions
            .iter()
            .map(|c| match c {
                Condition::EngineOff => "\"engine-off\"",
                Condition::EngineRunning => "\"engine-running\"",
                Condition::Stationary => "\"stationary\"",
            })
            .collect();
        t += &format!("conditions = [{}]\n", c.join(", "));
    }
    if !s.note.is_empty() {
        t += &format!("note = {}\n", crate::vehicles::toml_string(&s.note));
    }
    t += &format!("checked = {}\n", s.checked);
    t
}

fn toml_key(k: &str) -> String {
    if !k.is_empty()
        && k.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        k.to_string()
    } else {
        crate::vehicles::toml_string(k)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::Elm;
    use crate::sim::SimCar;

    fn chime() -> SettingDef {
        crate::sim::settings()
            .into_iter()
            .find(|s| s.module == 0x7C0)
            .unwrap()
    }

    /// A test's own folder, removed when the test ends (ICA-240: a failing test's too).
    fn scratch(name: &str) -> crate::TestDir {
        crate::TestDir::new(&format!("settings-{name}"))
    }

    #[test]
    fn a_setting_is_changed_kept_and_undone() {
        let mut elm = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
        let s = chime();
        let dir = scratch("change");
        let log = log_path(&dir);
        assert_eq!(read(&mut elm, &s).unwrap(), (vec![0x01], Some("on".into())));
        let c = change(&mut elm, &s, &s.values["off"], &log)
            .unwrap()
            .unwrap();
        assert_eq!(
            (c.before.clone(), c.after.clone()),
            (vec![0x01], vec![0x00])
        );
        assert_eq!(read(&mut elm, &s).unwrap().1.as_deref(), Some("off"));
        assert_eq!(
            last_change(&log, &s),
            Some(c),
            "the way back is in the vehicle's log"
        );
        assert!(
            change(&mut elm, &s, &s.values["off"], &log)
                .unwrap()
                .is_none(),
            "already so: nothing written"
        );
        undo(&mut elm, &s, &log).unwrap();
        assert_eq!(read(&mut elm, &s).unwrap().1.as_deref(), Some("on"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ICA-102: two settings share the simulated cluster's A002 (the auto door lock in bit 0, the interior light's fade in
    /// bits 2-3; 05 to start: lock on, fade short). Changing the lock, then the fade, then undoing the lock leaves the fade's
    /// bits as they were set at each step, and the log keeps each setting's own way back.
    #[test]
    fn settings_that_share_an_identifier_keep_each_others_bits() {
        crate::lock::switch_for_test(&[]);
        let all = crate::sim::settings();
        let find = |n: &str| all.iter().find(|s| s.name.contains(n)).unwrap().clone();
        let (lock, fade) = (find("auto door lock"), find("interior light"));
        let mut elm = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
        let dir = scratch("packed");
        let log = log_path(&dir);
        let raw = |elm: &mut Elm| read(elm, &lock).unwrap().0;
        assert_eq!(raw(&mut elm), vec![0x05]);
        assert_eq!(read(&mut elm, &lock).unwrap().1.as_deref(), Some("on"));
        assert_eq!(read(&mut elm, &fade).unwrap().1.as_deref(), Some("short"));
        // A: the lock off; the fade's bits stay
        let a = change(&mut elm, &lock, &lock.values["off"], &log)
            .unwrap()
            .unwrap();
        assert_eq!((a.before, a.after), (vec![0x05], vec![0x04]));
        assert_eq!(raw(&mut elm), vec![0x04]);
        assert_eq!(read(&mut elm, &fade).unwrap().1.as_deref(), Some("short"));
        // B: the fade long; the lock's bit stays off
        let b = change(&mut elm, &fade, &fade.values["long"], &log)
            .unwrap()
            .unwrap();
        assert_eq!((b.before, b.after), (vec![0x04], vec![0x08]));
        assert_eq!(read(&mut elm, &lock).unwrap().1.as_deref(), Some("off"));
        // undo A: the lock on again, and the fade stays long (a whole-value undo would have put 05 back: fade short)
        assert_eq!(last_change(&log, &lock).unwrap().after, vec![0x04]);
        assert_eq!(last_change(&log, &fade).unwrap().after, vec![0x08]);
        let u = undo(&mut elm, &lock, &log).unwrap().unwrap();
        assert_eq!((u.before, u.after), (vec![0x08], vec![0x09]));
        assert_eq!(raw(&mut elm), vec![0x09]);
        assert_eq!(read(&mut elm, &lock).unwrap().1.as_deref(), Some("on"));
        assert_eq!(read(&mut elm, &fade).unwrap().1.as_deref(), Some("long"));
        // already so, on its own bits: nothing written
        assert!(change(&mut elm, &fade, &[0x0B], &log).unwrap().is_none());
        // the log line names the mask, and an unmasked setting on the same identifier never takes a masked line
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(
            text.lines()
                .all(|l| l.ends_with("\t01") || l.ends_with("\t0C")),
            "{text}"
        );
        let whole = SettingDef {
            mask: None,
            ..lock.clone()
        };
        assert_eq!(last_change(&log, &whole), None);
        assert_eq!(lock.show(&[0x09]), "on");
        assert_eq!(
            fade.show(&[0x0D]),
            "0C in the bits 0C (not one of its values)"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ICA-201: an undo undoes the setting it names, and only it. On the simulated A002 (05 to start): A, the auto door
    /// lock, is changed, then B, the interior light's fade; undoing A takes A's own line and leaves B as it was set. The
    /// same with two whole-value settings on that identifier (no mask tells them apart, only their names), and a setting
    /// never changed has no change even when another one on its identifier (with its very mask) was changed.
    #[test]
    fn an_undo_undoes_the_named_setting_only() {
        crate::lock::switch_for_test(&[]);
        let all = crate::sim::settings();
        let find = |n: &str| all.iter().find(|s| s.name.contains(n)).unwrap().clone();
        let (lock, fade) = (find("auto door lock"), find("interior light"));
        let mut elm = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
        let dir = scratch("named");
        let log = log_path(&dir);
        let raw = |elm: &mut Elm| read(elm, &lock).unwrap().0;
        let never = |elm: &mut Elm, s: &SettingDef| {
            let now = raw(elm);
            let why = undo(elm, s, &log).unwrap_err();
            assert!(
                why.starts_with(&format!("no change of {} in ", s.name)),
                "{why}"
            );
            assert_eq!(raw(elm), now, "nothing written");
        };
        // A, then B
        change(&mut elm, &lock, &lock.values["off"], &log)
            .unwrap()
            .unwrap();
        change(&mut elm, &fade, &fade.values["long"], &log)
            .unwrap()
            .unwrap();
        assert_eq!(raw(&mut elm), vec![0x08]);
        // the line undone is A's, and A reads its value from before; B stays long
        let a = last_change(&log, &lock).unwrap();
        assert_eq!(
            (a.setting.as_str(), a.before.clone(), a.after.clone()),
            (lock.name.as_str(), vec![0x05], vec![0x04])
        );
        let u = undo(&mut elm, &lock, &log).unwrap().unwrap();
        assert_eq!(
            (u.setting.as_str(), u.before.clone(), u.after.clone()),
            (lock.name.as_str(), vec![0x08], vec![0x09])
        );
        assert_eq!(read(&mut elm, &lock).unwrap().1.as_deref(), Some("on"));
        assert_eq!(read(&mut elm, &fade).unwrap().1.as_deref(), Some("long"));
        // another name for the lock's very bit, never changed: no change of it (the lock's lines are not its)
        never(
            &mut elm,
            &SettingDef {
                name: "Cluster: lock when driving off".into(),
                ..lock.clone()
            },
        );
        // two whole-value settings on A002 (as learned before ICA-102, or with no read before the write): A, then B. Each
        // line is A's or B's own; and since the module no longer holds what A's change left (B wrote over the whole
        // byte), A is not undone until B is (ICA-186 review: an undo only over the value its change left)
        let whole = |name: &str| SettingDef {
            name: name.into(),
            mask: None,
            ..lock.clone()
        };
        let (wa, wb) = (
            whole("Cluster: comfort byte"),
            whole("Cluster: lighting byte"),
        );
        change(&mut elm, &wa, &[0x01], &log).unwrap().unwrap();
        change(&mut elm, &wb, &[0x03], &log).unwrap().unwrap();
        let b = last_change(&log, &wb).unwrap();
        assert_eq!(
            (b.setting.as_str(), b.before.clone(), b.after.clone()),
            (wb.name.as_str(), vec![0x01], vec![0x03])
        );
        let why = undo(&mut elm, &wa, &log).unwrap_err();
        assert!(
            why.starts_with("the module now holds 03")
                && why.ends_with("this change left: not undone"),
            "{why}"
        );
        assert_eq!(raw(&mut elm), vec![0x03], "nothing written");
        undo(&mut elm, &wb, &log).unwrap().unwrap();
        let u = undo(&mut elm, &wa, &log).unwrap().unwrap();
        assert_eq!(
            (u.setting.as_str(), u.before.clone(), u.after.clone()),
            (wa.name.as_str(), vec![0x01], vec![0x09])
        );
        assert_eq!(raw(&mut elm), vec![0x09]);
        never(&mut elm, &whole("Cluster: something else"));
        // the fade, never undone, still has its own change
        assert_eq!(last_change(&log, &fade).unwrap().after, vec![0x08]);
        // a name with a tab in it is kept in the log as one field and still found
        let tabbed = whole("Cluster:\tcomfort");
        change(&mut elm, &tabbed, &[0x05], &log).unwrap().unwrap();
        assert_eq!(
            last_change(&log, &tabbed).unwrap().setting,
            "Cluster: comfort"
        );
        assert_eq!(
            undo(&mut elm, &tabbed, &log).unwrap().unwrap().after,
            vec![0x09]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ICA-102: the read-back and the put-back of a setting with a mask look at and touch only its bits. The simulated
    /// cluster takes a write to A002 but keeps it with some bits flipped: a bit outside the auto door lock's (the module's
    /// own business) leaves the change done, with nothing written back; its own bit as well makes the change fail, and
    /// what is written back is (the value the module kept AND NOT the mask) OR (the value before AND the mask), so the
    /// other bits stay as the module left them.
    #[test]
    fn the_read_back_and_the_put_back_of_a_masked_setting_touch_only_its_bits() {
        crate::lock::switch_for_test(&[]);
        let lock = crate::sim::settings()
            .into_iter()
            .find(|s| s.name.contains("auto door lock"))
            .unwrap();
        assert_eq!(lock.mask, Some(vec![0x01]));
        let dir = scratch("putback");
        let log = log_path(&dir);
        let writes = |sent: Vec<(std::time::Instant, u32, Vec<u8>)>| -> Vec<Vec<u8>> {
            sent.into_iter()
                .map(|(_, _, d)| d)
                .filter(|d| d.first() == Some(&0x2E))
                .collect()
        };
        // bit 1 flipped (no setting's): 05 to 04 is kept as 06, the lock's bit took
        let mut elm =
            Elm::connect(Box::new(SimCar::engine_off().keeping_a002_flipped(0x02))).unwrap();
        elm.take_sent();
        let c = change(&mut elm, &lock, &lock.values["off"], &log)
            .unwrap()
            .unwrap();
        assert_eq!((c.before, c.after), (vec![0x05], vec![0x04]));
        assert_eq!(
            read(&mut elm, &lock).unwrap(),
            (vec![0x06], Some("off".into()))
        );
        assert_eq!(
            writes(elm.take_sent()),
            [vec![0x2E, 0xA0, 0x02, 0x04]],
            "one write, nothing put back"
        );
        // bits 0 and 1 flipped: 05 to 04 is kept as 07, the lock's bit did not take
        let mut elm =
            Elm::connect(Box::new(SimCar::engine_off().keeping_a002_flipped(0x03))).unwrap();
        elm.take_sent();
        let e = change(&mut elm, &lock, &lock.values["off"], &log).unwrap_err();
        // put back: (07 AND NOT 01) OR (05 AND 01) = 07 (a whole-value put-back would have written 05)
        assert!(
            e.contains("kept 07 instead of 04") && e.contains("07 written back"),
            "{e}"
        );
        assert_eq!(
            writes(elm.take_sent()),
            [vec![0x2E, 0xA0, 0x02, 0x04], vec![0x2E, 0xA0, 0x02, 0x07]]
        );
        assert_eq!(
            read(&mut elm, &lock).unwrap(),
            (vec![0x07], Some("on".into()))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn kwp_settings_and_the_conditions() {
        let s = crate::sim::settings()
            .into_iter()
            .find(|s| s.protocol == Protocol::Kwp)
            .unwrap();
        let dir = scratch("kwp");
        let mut running = Elm::connect(Box::new(SimCar::new())).unwrap();
        assert!(
            change(&mut running, &s, &s.values["on"], &log_path(&dir))
                .unwrap_err()
                .contains("engine must be off"),
            "parked, engine off"
        );
        let mut off = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
        change(&mut off, &s, &s.values["on"], &log_path(&dir)).unwrap();
        assert_eq!(read(&mut off, &s).unwrap().1.as_deref(), Some("on"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_same_through_a_j2534_device() {
        use crate::passthru::{PassThruLink, SimPassThru};
        let mut link = PassThruLink::connect(SimPassThru::new(SimCar::engine_off())).unwrap();
        let s = chime();
        let dir = scratch("j2534");
        change(&mut link, &s, &s.values["off"], &log_path(&dir))
            .unwrap()
            .unwrap();
        assert_eq!(read(&mut link, &s).unwrap().1.as_deref(), Some("off"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A link that cannot measure the battery (a SocketCAN interface) is refused before anything is sent, and a
    /// low reading is refused too; with the battery measured above 12 V the same change goes as before.
    #[test]
    fn a_setting_is_changed_only_with_the_battery_measured() {
        use crate::canlink::{CanLink, SimBus};
        crate::lock::switch_for_test(&[]);
        let s = chime();
        let dir = scratch("battery");
        let log = log_path(&dir);
        let on_bus = |volts: Option<f64>| {
            let mut bus = SimBus::new(SimCar::engine_off());
            bus.voltage = volts;
            CanLink::connect(bus, "vcan0").unwrap()
        };
        let mut l = on_bus(None);
        let sent = l.frames().sent.len();
        let e = change(&mut l, &s, &s.values["off"], &log).unwrap_err();
        assert!(
            e.contains("cannot measure the battery") && e.contains("changing a setting"),
            "{e}"
        );
        assert_eq!(l.frames().sent.len(), sent, "nothing was sent");
        assert!(!log.exists(), "nothing was logged as changed");
        let mut l = on_bus(Some(11.2));
        let e = change(&mut l, &s, &s.values["off"], &log).unwrap_err();
        assert!(e.contains("11.2 V") && e.contains("at least 12 V"), "{e}");
        assert!(!log.exists());
        let mut l = on_bus(Some(12.6));
        let c = change(&mut l, &s, &s.values["off"], &log).unwrap().unwrap();
        assert_eq!((c.before, c.after), (vec![0x01], vec![0x00]));
        assert_eq!(read(&mut l, &s).unwrap().1.as_deref(), Some("off"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ICA-111: at 12.2 V a setting is ready and its change goes ahead, with the advice that a charger is safer; at
    /// 12.6 V there is none; at 11.9 V it is refused as before (and no advice stands in for the refusal); a link that
    /// cannot measure is refused as before, with no advice either.
    #[test]
    fn a_low_battery_that_passes_is_changed_with_advice_and_never_let_through() {
        use crate::canlink::{CanLink, SimBus};
        crate::lock::switch_for_test(&[]);
        let s = chime();
        let dir = scratch("advice");
        let log = log_path(&dir);
        let on_bus = |volts: Option<f64>| {
            let mut bus = SimBus::new(SimCar::engine_off());
            bus.voltage = volts;
            CanLink::connect(bus, "vcan0").unwrap()
        };
        let mut l = on_bus(Some(12.2));
        let said = battery_advice(&mut l).expect("advice at 12.2 V");
        assert!(
            said.contains("12.2 V") && said.contains("a charger on the battery is safer"),
            "{said}"
        );
        assert!(
            said.contains("ATRV") && said.contains("multimeter"),
            "{said}"
        );
        assert!(ready(&mut l, &s).is_ok(), "ready all the same");
        let c = change(&mut l, &s, &s.values["off"], &log).unwrap().unwrap();
        assert_eq!((c.before, c.after), (vec![0x01], vec![0x00]), "and changed");
        let mut l = on_bus(Some(12.6));
        assert_eq!(battery_advice(&mut l), None, "none at 12.6 V");
        assert!(ready(&mut l, &s).is_ok());
        // the edges: 12.0 V passes with advice, 12.4 V with none
        assert!(battery_advice(&mut on_bus(Some(12.0))).is_some());
        assert_eq!(battery_advice(&mut on_bus(Some(12.4))), None);
        let mut l = on_bus(Some(11.9));
        assert_eq!(battery_advice(&mut l), None, "a refusal is not advice");
        let sent = l.frames().sent.len();
        let e = ready(&mut l, &s).unwrap_err();
        assert!(e.contains("11.9 V") && e.contains("at least 12 V"), "{e}");
        let e = change(&mut l, &s, &s.values["on"], &log).unwrap_err();
        assert!(e.contains("11.9 V") && e.contains("at least 12 V"), "{e}");
        assert!(
            !l.frames().sent[sent..]
                .iter()
                .any(|f| f.id == s.module as u32),
            "nothing went to the module"
        );
        for volts in [None, Some(f64::NAN)] {
            let mut l = on_bus(volts);
            assert_eq!(battery_advice(&mut l), None);
            assert!(ready(&mut l, &s)
                .unwrap_err()
                .contains("cannot measure the battery"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_value_the_module_does_not_take_is_put_back() {
        let mut elm = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
        let mut s = chime();
        s.values.insert("two".into(), vec![0x02]); // the simulated cluster refuses 02
        let dir = scratch("refused");
        let e = change(&mut elm, &s, &[0x02], &log_path(&dir)).unwrap_err();
        assert!(e.contains("refused"), "{e}");
        assert_eq!(
            read(&mut elm, &s).unwrap().1.as_deref(),
            Some("on"),
            "unchanged"
        );
        let mut no_session = chime();
        no_session.extended = false;
        assert!(change(&mut elm, &no_session, &[0x00], &log_path(&dir))
            .unwrap_err()
            .contains("refused"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_is_never_changed() {
        let mut s = chime();
        s.module = 0x780;
        assert!(s.refused().unwrap().contains("airbag"));
        let mut s = chime();
        s.name = "Smart key: register".into();
        assert!(s.refused().unwrap().contains("immobilizer"));
        let mut s = chime();
        s.mask = Some(vec![0x01, 0x00]);
        assert!(s.refused().unwrap().contains("as long as the values"));
        s.mask = Some(vec![0x00]);
        assert!(s.refused().unwrap().contains("no bits"));
        let mut s = chime();
        s.note = "odometer offset".into();
        assert!(s.refused().unwrap().contains("odometer"));
        let mut s = chime();
        s.values.insert("long".into(), vec![0, 0]);
        assert!(s.refused().is_some(), "values of different lengths");
        assert!(
            check(&[0x27, 0x01]).is_err()
                && check(&[0x31, 0x01, 0xFF, 0x00]).is_err()
                && check(&[0x34, 0, 0x44]).is_err()
        );
        assert!(check(&[0x2E, 0xA0, 0x01, 0x00]).is_ok() && check(&[0x2E, 0xA0, 0x01]).is_err());
    }

    #[test]
    fn a_profile_entry_round_trips() {
        let s = chime();
        let text = format!("name = \"x\"\n{}", to_toml(&s));
        let p = crate::vehicles::parse("x", "test", &text).unwrap();
        assert_eq!(p.settings, vec![s]);
        // ICA-186: a numeric one too, with and without a mask
        for n in ["speed warning", "dome lamp", "cabin temperature"] {
            let s = named(n);
            let text = format!("name = \"x\"\n{}", to_toml(&s));
            assert!(text.contains("number = { bytes = "), "{text}");
            let p = crate::vehicles::parse("x", "test", &text).unwrap();
            assert_eq!(p.settings, vec![s]);
        }
    }

    /// One of the simulated settings, by a word of its name.
    fn named(n: &str) -> SettingDef {
        crate::sim::settings()
            .into_iter()
            .find(|s| s.name.contains(n))
            .unwrap()
    }

    /// The requests a link sent since it was last asked.
    fn sent(elm: &mut Elm) -> Vec<Vec<u8>> {
        elm.take_sent().into_iter().map(|(_, _, d)| d).collect()
    }

    /// ICA-186: the simulated cluster's speed warning (A003: 2 bytes, big-endian, 30 to 180 km/h, 100 to start) reads
    /// back in mph and km/h; "45mph" writes the stored number nearest it (72 km/h, 00 48) through the one write path, with
    /// its way back in the change log; out of range, before or after the nearest stored number is taken, is refused with
    /// nothing sent. The cabin temperature (A004: half degrees C) takes "72F" as 22.0 °C and reads back as 71.6 °F.
    #[test]
    fn a_numeric_setting_is_changed_in_range_refused_outside_and_read_in_its_unit() {
        crate::lock::switch_for_test(&[]);
        let s = named("speed warning");
        assert_eq!(s.refused(), None);
        let mut elm = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
        let dir = scratch("number");
        let log = log_path(&dir);
        let (v, name) = read(&mut elm, &s).unwrap();
        assert_eq!((v.clone(), name), (vec![0x00, 0x64], None));
        assert_eq!(s.show_in(&v, true), "62.14 mph (100 km/h)");
        assert_eq!(s.show_in(&v, false), "100 km/h");
        assert_eq!(s.takes(), "a number, 30 to 180 km/h (18.64 to 111.85 mph)");
        // typed with a unit, its own or the one it is shown in
        assert_eq!(s.parse_value("45mph").unwrap(), vec![0x00, 0x48]);
        assert_eq!(s.parse_value(" 45 MPH ").unwrap(), vec![0x00, 0x48]);
        assert_eq!(s.parse_value("72 kph").unwrap(), vec![0x00, 0x48]);
        assert_eq!(s.parse_value("72km/h").unwrap(), vec![0x00, 0x48]);
        assert_eq!(s.parse_value("180 km/h").unwrap(), vec![0x00, 0xB4]);
        // a bare number could be meant in mph or km/h: refused, naming the unit (ICA-186 review, as on the Maps page)
        let why = s.parse_value("72").unwrap_err();
        assert!(
            why.contains("name the unit") && why.contains("72mph") && why.contains("72 km/h"),
            "{why}"
        );
        // the stored number nearest it, then the range: 29.6 is 30, 29.4 is 29 and refused
        assert_eq!(s.parse_value("29.6kph").unwrap(), vec![0x00, 0x1E]);
        for bad in [
            "29.4kph", "181kph", "200kph", "120mph", "-5kph", "45 psi", "fast", "", "180",
        ] {
            let why = s.parse_value(bad).unwrap_err();
            assert!(!why.is_empty(), "{bad}");
        }
        assert!(s.parse_value("120mph").unwrap_err().contains(
            "takes 18.64 mph (30 km/h) to 111.85 mph (180 km/h): 193 km/h is outside it"
        ));
        // the change itself
        elm.take_sent();
        let c = change(&mut elm, &s, &s.parse_value("45mph").unwrap(), &log)
            .unwrap()
            .unwrap();
        assert_eq!(
            (c.before.clone(), c.after.clone()),
            (vec![0x00, 0x64], vec![0x00, 0x48])
        );
        assert!(
            sent(&mut elm).contains(&vec![0x2E, 0xA0, 0x03, 0x00, 0x48]),
            "written big-endian"
        );
        let (v, _) = read(&mut elm, &s).unwrap();
        assert_eq!(s.show_in(&v, true), "44.74 mph (72 km/h)");
        assert_eq!(last_change(&log, &s), Some(c), "its way back is kept");
        // a new value out of range at the write path itself (200 km/h): refused before anything is sent
        elm.take_sent();
        let why = change(&mut elm, &s, &[0x00, 0xC8], &log).unwrap_err();
        assert!(
            why.starts_with("not changed:") && why.contains("outside"),
            "{why}"
        );
        assert!(elm.take_sent().is_empty(), "nothing sent");
        undo(&mut elm, &s, &log).unwrap().unwrap();
        assert_eq!(read(&mut elm, &s).unwrap().0, vec![0x00, 0x64]);
        // ICA-186 review: a module whose own value is outside the range (00 00, the warning off from the factory) is
        // changed, and its undo puts the exact bytes back, out of range or not: the way back stays open
        let mut off = Elm::connect(Box::new(SimCar::engine_off().with_setting(
            0x7C0,
            0xA003,
            &[0, 0],
        )))
        .unwrap();
        assert_eq!(
            s.show_in(&read(&mut off, &s).unwrap().0, false),
            "0 km/h (outside 30 to 180)"
        );
        let c = change(&mut off, &s, &s.parse_value("45mph").unwrap(), &log)
            .unwrap()
            .unwrap();
        assert_eq!(c.before, vec![0x00, 0x00]);
        let u = undo(&mut off, &s, &log).unwrap().unwrap();
        assert_eq!((u.before, u.after), (vec![0x00, 0x48], vec![0x00, 0x00]));
        assert_eq!(
            read(&mut off, &s).unwrap().0,
            vec![0x00, 0x00],
            "back to off"
        );
        // the cabin temperature: °F typed, half degrees C kept, read back in °F
        let t = named("cabin temperature");
        assert_eq!(t.show_in(&[42], true), "69.8 °F (21 °C)");
        for typed in ["72F", "72 °F", "72 degF", "22C", "22 °C"] {
            assert_eq!(t.parse_value(typed).unwrap(), vec![44], "{typed}");
        }
        assert!(t.parse_value("22").unwrap_err().contains("name the unit"));
        assert!(t.parse_value("100F").is_err() && t.parse_value("15C").is_err());
        // a unit that does not convert takes a bare number: the dome lamp delay's seconds
        assert_eq!(named("dome lamp").parse_value("30").unwrap(), vec![0x60]);
        change(&mut elm, &t, &t.parse_value("72F").unwrap(), &log)
            .unwrap()
            .unwrap();
        let (v, _) = read(&mut elm, &t).unwrap();
        assert_eq!(v, vec![44]);
        assert_eq!(t.show_in(&v, true), "71.6 °F (22 °C)");
        assert_eq!(t.show_in(&v, false), "22 °C");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ICA-186 with ICA-102: the dome lamp delay is a number in A002's bits 4-7 (5 s steps, 0 to 60 s), beside the auto
    /// door lock (bit 0) and the interior light's fade (bits 2-3). Changing it writes only its bits: the lock and the
    /// fade read as before, and its undo puts back only its bits after the fade was changed.
    #[test]
    fn a_masked_numeric_setting_leaves_the_other_bits_alone() {
        crate::lock::switch_for_test(&[]);
        let (dome, lock, fade) = (
            named("dome lamp"),
            named("auto door lock"),
            named("interior light"),
        );
        assert_eq!(dome.refused(), None);
        let mut elm = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
        let dir = scratch("masked-number");
        let log = log_path(&dir);
        assert_eq!(read(&mut elm, &dome).unwrap().0, vec![0x05]);
        assert_eq!(dome.show_in(&[0x05], true), "0 s");
        assert_eq!(dome.parse_value("30").unwrap(), vec![0x60]);
        assert_eq!(dome.parse_value("62").unwrap(), vec![0xC0], "60 s: nearest");
        assert!(dome.parse_value("63").is_err(), "65 s: over 60");
        let c = change(&mut elm, &dome, &dome.parse_value("30").unwrap(), &log)
            .unwrap()
            .unwrap();
        assert_eq!((c.before, c.after), (vec![0x05], vec![0x65]));
        let now = read(&mut elm, &dome).unwrap().0;
        assert_eq!(dome.show_in(&now, false), "30 s");
        assert_eq!(read(&mut elm, &lock).unwrap().1.as_deref(), Some("on"));
        assert_eq!(read(&mut elm, &fade).unwrap().1.as_deref(), Some("short"));
        // the fade changed after it; the delay's undo leaves the fade long
        change(&mut elm, &fade, &fade.values["long"], &log)
            .unwrap()
            .unwrap();
        let u = undo(&mut elm, &dome, &log).unwrap().unwrap();
        assert_eq!((u.before, u.after), (vec![0x69], vec![0x09]));
        assert_eq!(read(&mut elm, &fade).unwrap().1.as_deref(), Some("long"));
        assert_eq!(read(&mut elm, &lock).unwrap().1.as_deref(), Some("on"));
        // a number that would spill out of its bits is refused in the definition: 80 s at 5 s steps is 16, and 4 bits
        // hold 15 at most
        let wide = SettingDef {
            number: Some(NumberDef {
                max: 80.0,
                ..dome.number.clone().unwrap()
            }),
            ..dome.clone()
        };
        assert!(wide.refused().unwrap().contains("does not fit"), "{wide:?}");
        // a mask in two pieces holds no one number
        let split = SettingDef {
            mask: Some(vec![0x90]),
            number: Some(NumberDef {
                max: 15.0,
                ..dome.number.clone().unwrap()
            }),
            ..dome.clone()
        };
        assert!(split.refused().unwrap().contains("unbroken"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ICA-186: a definition has `values` or `number`, never both and never neither, whether in a profile's text or
    /// built in code; a number's own fields are checked too.
    #[test]
    fn a_setting_with_both_or_neither_values_and_number_is_refused() {
        let entry = |body: &str| {
            format!(
                "name = \"x\"\n[[setting]]\nname = \"Cluster: test\"\nmodule = 0x7C0\nprotocol = \"uds\"\nid = 0xA003\n{body}\nextended = true\n"
            )
        };
        let number =
            "number = { bytes = 2, min = 30.0, max = 180.0, scale = 1.0, unit = \"km/h\" }";
        let values = "values = { off = [0x00, 0x00], on = [0x00, 0x01] }";
        assert!(crate::vehicles::parse("x", "test", &entry(number)).is_ok());
        assert!(crate::vehicles::parse("x", "test", &entry(values)).is_ok());
        let both = crate::vehicles::parse("x", "test", &entry(&format!("{number}\n{values}")))
            .unwrap_err();
        assert!(both.contains("never both"), "{both}");
        let neither = crate::vehicles::parse("x", "test", &entry("")).unwrap_err();
        assert!(neither.contains("has neither"), "{neither}");
        // a number missing a field, or with one it does not know, does not read
        assert!(crate::vehicles::parse(
            "x",
            "test",
            &entry("number = { bytes = 2, min = 30.0, max = 180.0, unit = \"km/h\" }")
        )
        .is_err());
        assert!(crate::vehicles::parse(
            "x",
            "test",
            &entry("number = { bytes = 2, min = 30.0, max = 180.0, scale = 1.0, unit = \"km/h\", signed = true }")
        )
        .is_err());
        // built in code, the same
        let s = named("speed warning");
        let mut both = s.clone();
        both.values.insert("off".into(), vec![0, 0]);
        assert!(both.refused().unwrap().contains("never both"));
        let neither = SettingDef {
            number: None,
            ..s.clone()
        };
        assert!(neither.refused().unwrap().contains("has neither"));
        let with = |f: &dyn Fn(&mut NumberDef)| {
            let mut n = s.number.clone().unwrap();
            f(&mut n);
            SettingDef {
                number: Some(n),
                ..s.clone()
            }
            .refused()
        };
        assert!(with(&|n| n.scale = 0.0).is_some());
        assert!(with(&|n| n.min = 200.0).is_some(), "min over max");
        assert!(with(&|n| n.min = -1.0).is_some(), "below zero");
        assert!(with(&|n| n.bytes = 9).is_some());
        assert!(with(&|n| n.max = f64::NAN).is_some());
        assert!(with(&|n| n.max = 65535.0).is_none());
        assert!(with(&|n| n.max = 65536.0).is_some(), "over 2 bytes");
        let short_mask = SettingDef {
            mask: Some(vec![0xFF]),
            ..s.clone()
        };
        assert!(short_mask.refused().unwrap().contains("as long as"));
        // ICA-186 review: an 8-byte number with no mask is held to 2^53 over its scale, where an f64 stops being exact,
        // and its stored numbers are compared as whole numbers
        let eight = |max: f64| SettingDef {
            number: Some(NumberDef {
                bytes: 8,
                min: 0.0,
                max,
                scale: 1.0,
                unit: "s".into(),
            }),
            ..s.clone()
        };
        let top = 9_007_199_254_740_992.0; // 2^53
        assert!(
            eight(18_446_744_073_709_551_616.0)
                .refused()
                .unwrap()
                .contains("2^53"),
            "2^64"
        );
        assert!(eight(top + 2.0).refused().unwrap().contains("2^53"));
        let e = eight(top);
        assert_eq!(e.refused(), None);
        assert_eq!(
            e.number_bytes(top).unwrap(),
            vec![0x00, 0x20, 0, 0, 0, 0, 0, 0],
            "2^53 exactly"
        );
        assert_eq!(
            e.number_bytes(top - 1.0).unwrap(),
            vec![0x00, 0x1F, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]
        );
        assert!(e.number_bytes(top + 2.0).unwrap_err().contains("outside"));
        assert!(e.number_bytes(1e300).unwrap_err().contains("outside"));
        assert!(e.number_within(&[0x00, 0x20, 0, 0, 0, 0, 0, 0]));
        assert!(!e.number_within(&[0x00, 0x20, 0, 0, 0, 0, 0, 1]));
    }

    /// ICA-186: an odometer or immobilizer value is never changed as a number either: refused in the definition, at the
    /// write path with nothing sent, and when typed. So are a Read-Only vehicle and a guest session, as for any setting.
    #[test]
    fn a_numeric_setting_named_for_the_odometer_is_refused() {
        crate::lock::switch_for_test(&[]);
        let s = named("speed warning");
        let dir = scratch("odometer");
        let log = log_path(&dir);
        for (name, note, word) in [
            ("Cluster: odometer offset", "", "odometer"),
            ("Cluster: mileage at last service", "", "odometer"),
            ("Cluster: speed warning", "odometer correction", "odometer"),
            ("Body: immobilizer delay", "", "immobilizer"),
        ] {
            let bad = SettingDef {
                name: name.into(),
                note: note.into(),
                ..s.clone()
            };
            let why = bad.refused().unwrap();
            assert!(why.contains(word), "{name}: {why}");
            let mut elm = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
            elm.take_sent();
            let e = change(&mut elm, &bad, &[0x00, 0x48], &log).unwrap_err();
            assert!(e.contains(word), "{e}");
            assert!(elm.take_sent().is_empty(), "{name}: nothing sent");
            assert!(bad.parse_value("72").unwrap_err().contains(word));
            let text = format!("name = \"x\"\n{}", to_toml(&bad));
            assert!(crate::vehicles::parse("x", "test", &text)
                .unwrap_err()
                .contains(word));
        }
        assert!(!log.exists(), "nothing was logged as changed");
        // a Read-Only vehicle and a guest session: refused through the same path, nothing written
        crate::lock::switch_for_test(&[crate::sim::VIN]);
        let mut elm = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
        let e = change(&mut elm, &s, &[0x00, 0x48], &log).unwrap_err();
        assert!(e.starts_with("read-only"), "{e}");
        crate::lock::switch_for_test(&[]);
        crate::guest::switch(true);
        let mut elm = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
        elm.take_sent();
        let e = change(&mut elm, &s, &[0x00, 0x48], &log).unwrap_err();
        assert!(e.starts_with("session read-only"), "{e}");
        assert!(elm.take_sent().is_empty());
        crate::guest::switch(false);
        assert!(!log.exists());
        let mut elm = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
        assert_eq!(read(&mut elm, &s).unwrap().0, vec![0x00, 0x64], "unchanged");
    }

    /// ICA-186 review: an undo writes the value from before only over the value its change left. A change log names no
    /// VIN or serial, and some are shared, so cluster A's change log is never undone onto cluster B (which holds another
    /// value), nor a hand-edited line whose "after" the module does not hold; a value-list setting and a numeric one
    /// alike. A log in the shared simulated or replay folder is never undone on a real link, and is on a stand-in.
    #[test]
    fn an_undo_writes_only_over_what_its_change_left() {
        crate::lock::switch_for_test(&[]);
        let s = chime();
        let dir = scratch("undo-guard");
        let log = log_path(&dir);
        // cluster A: on -> off, kept in the log
        let mut a = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
        change(&mut a, &s, &s.values["off"], &log).unwrap().unwrap();
        // cluster B, on: its value is not the "off" A's change left
        let mut b = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
        b.take_sent();
        let why = undo(&mut b, &s, &log).unwrap_err();
        assert_eq!(
            why,
            "the module now holds on, not the off this change left: not undone"
        );
        assert!(
            !sent(&mut b).iter().any(|d| d[0] == 0x2E),
            "nothing written to B"
        );
        // A itself is undone
        undo(&mut a, &s, &log).unwrap().unwrap();
        assert_eq!(read(&mut a, &s).unwrap().1.as_deref(), Some("on"));
        // a hand-edited line whose "after" the module does not hold: refused; a numeric setting the same
        std::fs::write(
            &log,
            "2026-12-02 10:00\tCluster: seat belt chime\t7C0\tA001\t00\t02\n",
        )
        .unwrap();
        assert!(undo(&mut a, &s, &log).unwrap_err().ends_with("not undone"));
        let n = named("speed warning");
        let mut c = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
        change(&mut c, &n, &n.parse_value("45mph").unwrap(), &log)
            .unwrap()
            .unwrap();
        let mut d = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
        let why = undo(&mut d, &n, &log).unwrap_err();
        assert!(
            why.starts_with("the module now holds") && why.contains("not undone"),
            "{why}"
        );
        undo(&mut c, &n, &log).unwrap().unwrap();
        // the shared folders: refused on a real link, taken on a stand-in; a vehicle's own folder is not shared
        let shared = crate::garage::logs_dir(None)
            .unwrap()
            .join("settings-changes.tsv");
        let why = shared_log_refused(&shared, None).unwrap();
        assert!(
            why.contains("the simulated vehicle's change log") && why.contains("real vehicle"),
            "{why}"
        );
        let replayed = shared
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("replay/settings-changes.tsv");
        assert!(shared_log_refused(&replayed, None)
            .unwrap()
            .contains("replayed captures'"));
        assert_eq!(
            shared_log_refused(&shared, Some(crate::link::StandIn::Sim)),
            None
        );
        assert_eq!(shared_log_refused(&log, None), None, "a folder of its own");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ICA-186 review, an existing bug: a setting's change in the extended session always asks for 10 01 afterward, and a
    /// 10 01 that fails is said loudly (before, it was dropped); a 10 03 that got no answer, after which the module may be
    /// in the session all the same, is followed by 10 01 before the error is given; a 10 03 the module refused is not.
    #[test]
    fn a_setting_change_always_ends_its_session_and_says_when_it_could_not() {
        crate::lock::switch_for_test(&[]);
        let s = chime();
        assert!(s.extended);
        let dir = scratch("session-back");
        let log = log_path(&dir);
        let sessions = |sent: Vec<Vec<u8>>| -> Vec<Vec<u8>> {
            sent.into_iter()
                .filter(|d| d.first() == Some(&0x10))
                .collect()
        };
        // 10 01 refused after a change that took: said as made, with the warning
        let mut elm =
            Elm::connect(Box::new(SimCar::engine_off().refusing_session(0x7C0, 0x01))).unwrap();
        elm.take_sent();
        let e = change(&mut elm, &s, &s.values["off"], &log).unwrap_err();
        // second review: a result of its own, so the window and the command say it as made, with the warning
        assert!(done_but(&e), "{e}");
        assert!(
            e.starts_with("Changed, but: WARNING: module 7C0 did not go back")
                && e.contains("by itself")
                && e.ends_with("The change itself was made: on -> off (read back from the module)"),
            "{e}"
        );
        assert_eq!(
            sessions(sent(&mut elm)),
            [vec![0x10, 0x03], vec![0x10, 0x01]]
        );
        assert_eq!(read(&mut elm, &s).unwrap().1.as_deref(), Some("off"));
        // 10 03 answered by nothing (the module went into the session all the same): 10 01 asked, then the error
        let mut elm = Elm::connect(Box::new(
            SimCar::engine_off().opening_the_session_silently(0x7C0),
        ))
        .unwrap();
        elm.take_sent();
        let e = change(&mut elm, &s, &s.values["off"], &log).unwrap_err();
        assert!(
            e.starts_with("not changed: the extended session could not be opened")
                && !e.contains("WARNING"),
            "{e}"
        );
        let sent_now = sent(&mut elm);
        assert_eq!(
            sessions(sent_now.clone()),
            [vec![0x10, 0x03], vec![0x10, 0x01]]
        );
        assert!(!sent_now.iter().any(|d| d[0] == 0x2E), "nothing written");
        // back in its default session: a write without the session is refused by the module (7F 7F)
        let mut plain = s.clone();
        plain.extended = false;
        assert!(change(&mut elm, &plain, &s.values["off"], &log)
            .unwrap_err()
            .contains("refused"));
        // 10 03 refused: the module stayed in its default session, and no 10 01 is sent
        let mut elm =
            Elm::connect(Box::new(SimCar::engine_off().refusing_session(0x7C0, 0x03))).unwrap();
        elm.take_sent();
        let e = change(&mut elm, &s, &s.values["off"], &log).unwrap_err();
        assert!(e.contains("refused") && !done_but(&e), "{e}");
        assert_eq!(sessions(sent(&mut elm)), [vec![0x10, 0x03]]);
        // already so, and 10 01 refused: as is, with the warning
        let mut elm =
            Elm::connect(Box::new(SimCar::engine_off().refusing_session(0x7C0, 0x01))).unwrap();
        let e = change(&mut elm, &s, &s.values["on"], &log).unwrap_err();
        assert!(
            done_but(&e) && e.starts_with("Already so, but: WARNING"),
            "{e}"
        );
        // second review: 10 03 answered with another session echoed (50 01) is not the session opened: nothing written,
        // 10 01 asked, the error given
        let mut elm = Elm::connect(Box::new(
            SimCar::engine_off().echoing_another_session(0x7C0),
        ))
        .unwrap();
        elm.take_sent();
        let e = change(&mut elm, &s, &s.values["off"], &log).unwrap_err();
        assert!(
            e.starts_with("not changed: the extended session could not be opened (an answer that is not this session's"),
            "{e}"
        );
        let sent_now = sent(&mut elm);
        assert_eq!(
            sessions(sent_now.clone()),
            [vec![0x10, 0x03], vec![0x10, 0x01]]
        );
        assert!(!sent_now.iter().any(|d| d[0] == 0x2E), "nothing written");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ICA-186 review: a number that could be an odometer under another name is refused too: one named for a distance, a
    /// total or a trip, and one whose unit is a distance (km, mi, m, miles) that is 3 bytes or more or reaches 10,000. A
    /// short distance is still a setting, and a named value with those words (a value list) is not touched by them.
    #[test]
    fn a_number_that_could_be_an_odometer_under_another_name_is_refused() {
        let s = named("speed warning");
        let with = |name: &str, unit: &str, bytes: usize, max: f64| SettingDef {
            name: name.into(),
            number: Some(NumberDef {
                bytes,
                min: 0.0,
                max,
                scale: 1.0,
                unit: unit.into(),
            }),
            ..s.clone()
        };
        for bad in [
            with("Cluster: total distance", "s", 2, 100.0),
            with("Cluster: trip A start", "s", 2, 100.0),
            with("Cluster: service reminder", "km", 3, 100.0),
            with("Cluster: service reminder", "km", 2, 10_000.0),
            with("Cluster: service reminder", "mi", 2, 20_000.0),
            with("Cluster: service reminder", "miles", 4, 100.0),
            with("Cluster: service reminder", "m", 2, 65_000.0),
            // second review: wider distance units, scaled forms, and 3 bytes or more in no unit or an unknown one
            with("Cluster: service reminder", "kilometres", 2, 20_000.0),
            with("Cluster: service reminder", "Kilometers", 3, 100.0),
            with("Cluster: service reminder", "0.1km", 3, 100.0),
            with("Cluster: service reminder", "10 m", 2, 50_000.0),
            with("Cluster: service reminder", "ft", 3, 100.0),
            with("Cluster: service reminder", "feet", 2, 30_000.0),
            with("Cluster: service reminder", "yd", 4, 100.0),
            with("Cluster: service reminder", "yards", 2, 12_000.0),
            with("Cluster: K factor", "", 4, 100.0),
            with("Cluster: pulse count", "pulses", 3, 100.0),
        ] {
            let why = bad.refused().unwrap_or_default();
            assert!(why.contains("odometer"), "{bad:?}: {why}");
        }
        assert_eq!(
            with("Cluster: service reminder", "km", 2, 9_999.0).refused(),
            None,
            "a short distance"
        );
        assert_eq!(
            with("Cluster: speed warning", "km/h", 2, 60_000.0).refused(),
            None
        );
        // a known unit at 3 bytes or more is a setting; so is a short number in no unit
        assert_eq!(with("Cluster: delay", "ms", 4, 100_000.0).refused(), None);
        assert_eq!(with("Cluster: chime volume", "", 2, 100.0).refused(), None);
        let k = with("Cluster: K factor", "", 4, 100.0).refused().unwrap();
        assert!(k.contains("4 bytes in no unit"), "{k}");
        // a value list with those words in its name is as before
        let listed = SettingDef {
            name: "Cluster: trip computer total".into(),
            ..chime()
        };
        assert_eq!(listed.refused(), None);
    }
}
