//! Checks around an outside tool's flash (ICA-117, the Task of ICA-144): `icarus preflight --external`. The flash is my
//! own act, made with another program (VF Tuner's WiFlash from Windows, or a dealer's reflash) after Icarus has let go
//! of the port. This module is read-only by construction and is never a permission: nothing in it sends a request that
//! changes the vehicle (`calibration::read` asks service 09 only, the battery is read from the adapter), and its
//! report says what it saw, never "go".
//!
//! - **Before** (`before`): two parts. *Measured* by Icarus: the vehicle battery's level and steadiness over a sampled
//!   window with the flash-rated supply on, judged against Toyota's window for this family (13.5 V held, never below
//!   11.8 V or above 16.0 V, T-SB-0134-16), and the calibration ID and CVN of every module that answers. Each is
//!   `Pass` or `Fail`; a reading that cannot be taken fails. *Confirmed by me*, never measured, because they belong to
//!   the flashing machine and its link: every one is listed as `Confirm`, whatever else is true. Then I am told to
//!   disconnect Icarus (or not to flash yet).
//! - **After** (`compare`): the calibration ID and CVN read again (ICA-113), the speed error (ICA-116) and the limiter
//!   (ICA-115) as I give them, set beside the before in words. ICA-115 and ICA-116 are not built: their figures are
//!   typed in, and said to be not compared when not given.
//! - **Tires**: after a flash that changes the ECU's tire size or axle ratio the vehicle's reported speed and odometer
//!   read true, so a saved tire factor (tires.toml) must become 1.0 then, or every corrected figure is corrected twice
//!   (`tire_note`, `reset_tire_setting`).

use crate::calibration::{self, Module};
use crate::garage::TireSetting;
use crate::link::Link;
use crate::preflight::{Reading, VoltSample, MIN_SAMPLES, MIN_SPAN_MS, STEADY_SPREAD};
use serde::{Deserialize, Serialize};

/// Toyota's window for this family (T-SB-0134-16): held at this, never below `FLOOR_VOLTS` or above `CEILING_VOLTS`.
pub const HELD_VOLTS: f64 = 13.5;
pub const FLOOR_VOLTS: f64 = 11.8;
pub const CEILING_VOLTS: f64 = 16.0;
/// How far from the held level the window's average may sit before the flash-rated supply is called off (volts):
/// Icarus's own figure (stated in docs/COMMANDS.md); Toyota gives none.
pub const HELD_TOLERANCE: f64 = 0.5;

/// Said under every report: what this is not.
pub const NOT_A_PERMISSION: &str =
    "This checks and tells; it permits nothing. The flash is my own act, made with the \
     other tool after Icarus has disconnected.";

/// What the flashing machine and link need that Icarus cannot measure: each is for me to confirm.
pub const CONFIRM: [(&str, &str); 13] = [
    (
        "laptop power",
        "that laptop's battery is charged and it is on AC",
    ),
    (
        "laptop sleep",
        "its sleep and lid settings keep it awake for the whole flash",
    ),
    (
        "WiFlash cable",
        "the WiFlash is on its USB cable and not on Wi-Fi (on Wi-Fi, DESIGN rule 5 is not met: a warning, not a pass)",
    ),
    (
        "internet",
        "internet at the truck is strong and steady (VF's guide asks for it)",
    ),
    ("administrator", "VF runs as administrator"),
    ("laptop placement", "the laptop is secure on the driver's seat"),
    (
        "OBDLink MX+",
        "the MX+ is unpaired and the OBDLink app is closed",
    ),
    ("the port", "nothing else is using the port"),
    (
        "CAN devices",
        "CAN devices and the remote-start module are disconnected, as VF's guide says",
    ),
    ("lights", "lights are off"),
    ("HVAC", "HVAC is off"),
    (
        "Windows",
        "Windows runs on bare metal, or a USB-passthrough test passed",
    ),
    (
        "Icarus",
        "Icarus is disconnected from the adapter before the flash starts",
    ),
];

/// An item's result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Pass,
    Fail,
    /// Not measured: mine to confirm.
    Confirm,
}

impl Status {
    pub fn word(self) -> &'static str {
        match self {
            Status::Pass => "pass",
            Status::Fail => "FAIL",
            Status::Confirm => "confirm",
        }
    }
}

/// One line of the report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub name: &'static str,
    pub status: Status,
    /// What was seen, or what to confirm.
    pub detail: String,
}

/// The before report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub items: Vec<Item>,
}

impl Report {
    /// The items Icarus measured.
    pub fn measured(&self) -> Vec<&Item> {
        self.items
            .iter()
            .filter(|i| i.status != Status::Confirm)
            .collect()
    }

    pub fn measured_pass(&self) -> bool {
        self.measured().iter().all(|i| i.status == Status::Pass)
    }

    /// The report in words, ending with what to do next (never a go-ahead).
    pub fn lines(&self) -> Vec<String> {
        let mut v: Vec<String> = self
            .items
            .iter()
            .map(|i| format!("{:<7} {}: {}", i.status.word(), i.name, i.detail))
            .collect();
        v.push(String::new());
        v.push(if self.measured_pass() {
            "What Icarus measured is in order. Confirm each item marked confirm yourself, then disconnect Icarus \
             and flash with the other tool."
                .to_string()
        } else {
            "Something Icarus measured failed. Fix it and run this again before any flash.".to_string()
        });
        v.push(NOT_A_PERMISSION.to_string());
        v
    }
}

/// Reads the battery `count` times, `interval_ms` apart (`sleep` waits that long), as the window of samples the
/// supply is judged over. Each sample is stamped from `now_ms` (a clock in milliseconds), not from the nominal
/// interval, so a slow or timed-out reading stretches the window as it did in real time. One reading that cannot be
/// taken makes the window unreadable.
pub fn sample_supply(
    read: &mut dyn FnMut() -> Reading<f64>,
    count: usize,
    interval_ms: u64,
    sleep: &mut dyn FnMut(u64),
    now_ms: &mut dyn FnMut() -> u64,
) -> Reading<Vec<VoltSample>> {
    let mut out = Vec::with_capacity(count);
    let start = now_ms();
    for i in 0..count {
        if i > 0 {
            sleep(interval_ms);
        }
        match read() {
            Reading::Got(volts) => out.push(VoltSample {
                at_ms: now_ms().saturating_sub(start),
                volts,
            }),
            Reading::Unreadable(why) => {
                return Reading::Unreadable(format!("reading {} failed: {why}", i + 1))
            }
        }
    }
    Reading::Got(out)
}

/// The adapter's own battery reading as a `Reading`.
pub fn adapter_volts(link: &mut dyn Link) -> Reading<f64> {
    match link.voltage() {
        Some(v) if v.is_finite() => Reading::Got(v),
        Some(_) => Reading::unread("the adapter gave a reading that is not a number"),
        None => Reading::unread("this adapter does not measure the battery"),
    }
}

/// The battery over its window against Toyota's: unreadable, too few readings or too short a window, below 11.8 V,
/// above 16.0 V, not steady, or not held near 13.5 V (the flash-rated supply is not on) all fail.
pub fn judge_supply(w: &Reading<Vec<VoltSample>>) -> Item {
    let name = "battery level and steadiness";
    let fail = |detail: String| Item {
        name,
        status: Status::Fail,
        detail,
    };
    let w = match w {
        Reading::Unreadable(why) => {
            return fail(format!(
                "not read ({why}); a reading that cannot be taken fails"
            ))
        }
        Reading::Got(w) => w,
    };
    if w.len() < MIN_SAMPLES {
        return fail(format!(
            "{} readings: at least {MIN_SAMPLES} are needed to call it steady",
            w.len()
        ));
    }
    if w.iter().any(|s| !s.volts.is_finite()) {
        return fail("a reading is not a number".into());
    }
    let lo = w.iter().map(|s| s.volts).fold(f64::INFINITY, f64::min);
    let hi = w.iter().map(|s| s.volts).fold(f64::NEG_INFINITY, f64::max);
    let mean = w.iter().map(|s| s.volts).sum::<f64>() / w.len() as f64;
    let first = w.iter().map(|s| s.at_ms).min().unwrap_or(0);
    let last = w.iter().map(|s| s.at_ms).max().unwrap_or(0);
    let seen = format!(
        "{} readings over {} s, {lo:.2} to {hi:.2} V, average {mean:.2} V",
        w.len(),
        (last - first) / 1000
    );
    if last - first < MIN_SPAN_MS {
        return fail(format!(
            "{seen}: the window must span at least {} s",
            MIN_SPAN_MS / 1000
        ));
    }
    if hi > CEILING_VOLTS {
        return fail(format!("{seen}: it rose above {CEILING_VOLTS:.1} V"));
    }
    if lo < FLOOR_VOLTS {
        return fail(format!("{seen}: it fell below {FLOOR_VOLTS:.1} V"));
    }
    if hi - lo >= STEADY_SPREAD {
        return fail(format!(
            "{seen}: not steady (the readings spread {:.2} V; under {STEADY_SPREAD:.1} V wanted)",
            hi - lo
        ));
    }
    if (mean - HELD_VOLTS).abs() > HELD_TOLERANCE {
        return fail(format!(
            "{seen}: not held near {HELD_VOLTS:.1} V (is the flash-rated supply on?)"
        ));
    }
    Item {
        name,
        status: Status::Pass,
        detail: format!(
            "{seen}; Toyota's window is {HELD_VOLTS:.1} V held, {FLOOR_VOLTS:.1} to {CEILING_VOLTS:.1} V"
        ),
    }
}

/// The calibration read as a measured item: nothing read, or read in part, fails.
pub fn judge_calibration(r: &calibration::Reading) -> Item {
    let name = "calibration ID and CVN";
    match r.line() {
        None => Item {
            name,
            status: Status::Fail,
            detail: "the vehicle gave no calibration ID or CVN".into(),
        },
        Some(_) if r.ids_failed || r.cvns_failed => Item {
            name,
            status: Status::Fail,
            detail: format!(
                "read in part ({}): {}",
                if r.ids_failed {
                    "IDs not read"
                } else {
                    "CVNs not read"
                },
                calibration::label(&r.modules)
            ),
        },
        Some(_) => Item {
            name,
            status: Status::Pass,
            detail: calibration::label(&r.modules),
        },
    }
}

/// What was read (kept in a file for the after), and what I typed in for the readings not built yet.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    #[serde(default)]
    pub taken: String,
    /// The VIN masked (its last six characters hidden), to tell a later after is of the same vehicle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vin_masked: Option<String>,
    #[serde(default)]
    pub modules: Vec<Module>,
    /// The speedometer's error against true speed, percent (ICA-116), positive when it reads high.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed_error_percent: Option<f64>,
    /// The speed limiter, mph (ICA-115).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limiter_mph: Option<f64>,
}

/// The before check's result: the report, and what to keep for the after.
#[derive(Clone, Debug, PartialEq)]
pub struct Before {
    pub report: Report,
    pub snapshot: Snapshot,
}

/// The before check: the calibration read (reads only), the supply judged from `window`, every other item left to me.
pub fn before(
    link: &mut dyn Link,
    window: &Reading<Vec<VoltSample>>,
    speed_error_percent: Option<f64>,
    limiter_mph: Option<f64>,
) -> Before {
    let cal = calibration::read(link);
    let mut items = vec![judge_supply(window), judge_calibration(&cal)];
    items.extend(CONFIRM.iter().map(|(name, what)| Item {
        name,
        status: Status::Confirm,
        detail: what.to_string(),
    }));
    Before {
        report: Report { items },
        snapshot: Snapshot {
            modules: cal.modules,
            speed_error_percent,
            limiter_mph,
            ..Default::default()
        },
    }
}

/// The after read: the calibration again, with the figures I typed in.
pub fn after(
    link: &mut dyn Link,
    speed_error_percent: Option<f64>,
    limiter_mph: Option<f64>,
) -> Snapshot {
    Snapshot {
        modules: calibration::read(link).modules,
        speed_error_percent,
        limiter_mph,
        ..Default::default()
    }
}

/// Whether an after belongs with a before by the masked VINs: `Some(true)` the same, `Some(false)` different, `None`
/// when either side did not keep one (an older record, or a VIN not read).
pub fn same_vehicle(before: &Snapshot, after: &Snapshot) -> Option<bool> {
    match (&before.vin_masked, &after.vin_masked) {
        (Some(a), Some(b)) => Some(a == b),
        _ => None,
    }
}

/// The two reads set beside each other in words: each changed calibration ID or CVN by module, the speed error's change,
/// the limiter's. A figure missing on either side is said to be.
pub fn compare(b: &Snapshot, a: &Snapshot) -> Vec<String> {
    let mut v = Vec::new();
    let mut mods: Vec<&str> = b
        .modules
        .iter()
        .chain(&a.modules)
        .map(|m| m.module.as_str())
        .collect();
    mods.sort();
    mods.dedup();
    let mut changed = false;
    for id in &mods {
        let (x, y) = (
            b.modules.iter().find(|m| m.module == *id),
            a.modules.iter().find(|m| m.module == *id),
        );
        match (x, y) {
            (Some(x), Some(y)) => {
                for (what, p, q) in [
                    ("calibration ID", &x.ids, &y.ids),
                    ("CVN", &x.cvns, &y.cvns),
                ] {
                    if p != q {
                        changed = true;
                        v.push(format!(
                            "{id}: {what} changed from {} to {}",
                            list(p),
                            list(q)
                        ));
                    }
                }
            }
            (Some(_), None) => {
                changed = true;
                v.push(format!("{id}: answered before, does not answer now"));
            }
            (None, Some(_)) => {
                changed = true;
                v.push(format!("{id}: did not answer before, answers now"));
            }
            (None, None) => {}
        }
    }
    if mods.is_empty() {
        v.push("No calibration was read before or after.".into());
    } else if !changed {
        v.push(
            "Every calibration ID and CVN is the same as before: the flash did not change what these report."
                .into(),
        );
    }
    v.push(match (b.speed_error_percent, a.speed_error_percent) {
        (Some(x), Some(y)) => format!(
            "Speed error: {x:+.1}% before, {y:+.1}% after (a change of {:+.1} points).",
            y - x
        ),
        _ => "Speed error: not compared (give it before and after).".into(),
    });
    v.push(match (b.limiter_mph, a.limiter_mph) {
        (Some(x), Some(y)) if x == y => format!("Limiter: {x:.0} mph, unchanged."),
        (Some(x), Some(y)) => format!("Limiter: {x:.0} mph before, {y:.0} mph after."),
        _ => "Limiter: not compared (give it before and after).".into(),
    });
    v
}

fn list(v: &[String]) -> String {
    if v.is_empty() {
        "none".into()
    } else {
        v.join(", ")
    }
}

/// What to tell me about the saved tire factor after a flash: when the flash changed the ECU's tire size or axle ratio,
/// the vehicle's own speed and odometer read true, so a factor other than 1.0 corrects twice. None when the factor is
/// already 1.0 or the flash did not touch either.
pub fn tire_note(saved: &TireSetting, flash_changed_tires_or_axle: bool) -> Option<String> {
    if !flash_changed_tires_or_axle {
        return None;
    }
    let f = saved.factor().ok()?;
    if (f - 1.0).abs() < 1e-9 {
        return None;
    }
    Some(format!(
        "The flash changed the ECU's tire size or axle ratio, so the vehicle's reported speed and odometer now read \
         true. Icarus's saved tire factor is {f:.3}: it must become 1.0, or every corrected figure (trip miles, \
         acceleration times, the fuel correction, speedometer checks) is corrected twice."
    ))
}

/// The setting with the ECU's new tires taken as the stock ones: its factor is 1.0 (the installed size and ratio on
/// both sides).
pub fn reset_tire_setting(saved: &TireSetting) -> TireSetting {
    TireSetting {
        stock: saved.installed.clone(),
        installed: saved.installed.clone(),
        at_transmission: saved.at_transmission,
        stock_ratio: saved.installed_ratio,
        installed_ratio: saved.installed_ratio,
        measured: None,
    }
}

/// Makes the saved factor of the vehicle with `vin` in `file` 1.0 (this computer's file only; nothing goes to the
/// vehicle). Ok(false) when none was saved.
pub fn apply_tire_reset(file: &std::path::Path, vin: &str) -> Result<bool, String> {
    let Some(saved) = crate::garage::tires_in_file(file, vin) else {
        return Ok(false);
    };
    crate::garage::set_tires_in(file, vin, Some(reset_tire_setting(&saved)))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ecuswap::ReadLink;
    use crate::elm::Elm;
    use crate::sim::SimCar;

    fn steady(v: f64) -> Reading<Vec<VoltSample>> {
        Reading::Got(
            (0..6)
                .map(|i| VoltSample {
                    at_ms: i * 1000,
                    volts: v + if i % 2 == 0 { 0.05 } else { -0.05 },
                })
                .collect(),
        )
    }

    fn guarded(car: SimCar) -> ReadLink {
        ReadLink::new(Box::new(Elm::connect(Box::new(car)).unwrap()), &[])
    }

    #[test]
    fn a_steady_flash_rated_supply_passes_and_the_rest_fail_in_words() {
        assert_eq!(judge_supply(&steady(13.5)).status, Status::Pass);
        // engine off, no charger: held at 12.6 V is not the flash-rated supply
        let i = judge_supply(&steady(12.6));
        assert_eq!(i.status, Status::Fail);
        assert!(i.detail.contains("flash-rated supply"), "{}", i.detail);
        assert_eq!(judge_supply(&steady(11.5)).status, Status::Fail);
        assert_eq!(judge_supply(&steady(16.4)).status, Status::Fail);
        // unsteady: a charger's swing
        let swing = Reading::Got(
            [13.0, 14.0, 13.0, 14.0, 13.0, 14.0]
                .iter()
                .enumerate()
                .map(|(i, v)| VoltSample {
                    at_ms: i as u64 * 1000,
                    volts: *v,
                })
                .collect(),
        );
        assert!(judge_supply(&swing).detail.contains("not steady"));
        // a dip below Toyota's floor, though the rest is held
        let dip = Reading::Got(
            [13.5, 13.5, 11.7, 13.5, 13.5, 13.5]
                .iter()
                .enumerate()
                .map(|(i, v)| VoltSample {
                    at_ms: i as u64 * 1000,
                    volts: *v,
                })
                .collect(),
        );
        assert_eq!(judge_supply(&dip).status, Status::Fail);
        // unreadable, too few, too short
        assert_eq!(
            judge_supply(&Reading::unread("no reading")).status,
            Status::Fail
        );
        assert_eq!(judge_supply(&Reading::Got(vec![])).status, Status::Fail);
        let short = Reading::Got(
            (0..6)
                .map(|i| VoltSample {
                    at_ms: i * 100,
                    volts: 13.5,
                })
                .collect(),
        );
        assert_eq!(judge_supply(&short).status, Status::Fail);
        let nan = Reading::Got(
            (0..6)
                .map(|i| VoltSample {
                    at_ms: i * 1000,
                    volts: f64::NAN,
                })
                .collect(),
        );
        assert_eq!(judge_supply(&nan).status, Status::Fail);
    }

    #[test]
    fn sampling_makes_a_window_and_one_failed_reading_makes_it_unreadable() {
        let clock = std::cell::Cell::new(0u64);
        let mut n = 0;
        let w = sample_supply(
            &mut || {
                n += 1;
                Reading::Got(13.5)
            },
            6,
            1000,
            &mut |ms| clock.set(clock.get() + ms),
            &mut || clock.get(),
        );
        assert_eq!(clock.get(), 5000);
        assert_eq!(judge_supply(&w).status, Status::Pass);
        let mut n = 0;
        let w = sample_supply(
            &mut || {
                n += 1;
                if n == 3 {
                    Reading::unread("timeout")
                } else {
                    Reading::Got(13.5)
                }
            },
            6,
            1000,
            &mut |_| {},
            &mut || 0,
        );
        assert!(matches!(w, Reading::Unreadable(_)));
        assert_eq!(judge_supply(&w).status, Status::Fail);
    }

    #[test]
    fn an_after_of_another_vehicle_is_told_from_the_before() {
        let mut a = Snapshot {
            vin_masked: Some("JTE**************".into()),
            ..Default::default()
        };
        let mut b = a.clone();
        assert_eq!(same_vehicle(&a, &b), Some(true));
        b.vin_masked = Some("1FT*********123456".into());
        assert_eq!(same_vehicle(&a, &b), Some(false));
        a.vin_masked = None;
        assert_eq!(same_vehicle(&a, &b), None);
    }

    #[test]
    fn a_slow_reading_stretches_the_window_by_the_clock_not_the_nominal_interval() {
        // each read takes 3 s of real time on top of the 1 s wait: six samples span 20 s, not 5 s
        let clock = std::cell::Cell::new(0u64);
        let w = sample_supply(
            &mut || {
                clock.set(clock.get() + 3000);
                Reading::Got(13.5)
            },
            6,
            1000,
            &mut |ms| clock.set(clock.get() + ms),
            &mut || clock.get(),
        );
        let Reading::Got(w) = w else { panic!() };
        assert_eq!(w.last().unwrap().at_ms - w[0].at_ms, 20_000);
        // a clock that barely moves cannot satisfy the span check, whatever the nominal interval says
        let w = sample_supply(&mut || Reading::Got(13.5), 6, 1000, &mut |_| {}, &mut || 0);
        assert_eq!(judge_supply(&w).status, Status::Fail);
    }

    #[test]
    fn the_report_lists_each_measured_item_and_every_other_as_confirm_and_sends_no_change() {
        let mut link = guarded(SimCar::new());
        let b = before(&mut link, &steady(13.5), None, None);
        let status = |name: &str| {
            b.report
                .items
                .iter()
                .find(|i| i.name == name)
                .unwrap()
                .status
        };
        assert_eq!(status("battery level and steadiness"), Status::Pass);
        assert_eq!(status("calibration ID and CVN"), Status::Pass);
        assert_eq!(b.report.measured().len(), 2);
        assert!(b.report.measured_pass());
        let confirm: Vec<_> = b
            .report
            .items
            .iter()
            .filter(|i| i.status == Status::Confirm)
            .collect();
        assert_eq!(confirm.len(), CONFIRM.len());
        assert!(confirm.iter().any(|i| i.detail.contains("rule 5")));
        // nothing it sent changes the vehicle
        assert!(!link.sent().is_empty());
        for (_, data) in link.sent() {
            assert!(!crate::lock::changes_vehicle(data), "{data:02X?}");
        }
        let text = b.report.lines().join("\n");
        assert!(text.contains("disconnect Icarus") && text.contains("permits nothing"));
        // the sim's own battery (engine off, 12.6 V) is not the flash-rated supply: the report fails and says so
        let off = before(&mut guarded(SimCar::new()), &steady(12.6), None, None);
        assert!(!off.report.measured_pass());
        assert!(off.report.lines().join("\n").contains("before any flash"));
    }

    #[test]
    fn nothing_read_fails_the_calibration_item() {
        let none = calibration::Reading::default();
        assert_eq!(judge_calibration(&none).status, Status::Fail);
        let part = calibration::Reading {
            modules: vec![Module::new("7E8", &["A"], &[])],
            cvns_failed: true,
            ..Default::default()
        };
        assert_eq!(judge_calibration(&part).status, Status::Fail);
    }

    #[test]
    fn two_simulated_calibrations_are_compared_in_words() {
        let b = before(
            &mut guarded(SimCar::new()),
            &steady(13.5),
            Some(3.0),
            Some(88.0),
        )
        .snapshot;
        let a = after(
            &mut guarded(SimCar::new().reflashed()),
            Some(-0.2),
            Some(100.0),
        );
        let said = compare(&b, &a).join("\n");
        assert!(
            said.contains("7E8: calibration ID changed from ICARUS-SIM-CAL01 to ICARUS-SIM-CAL02"),
            "{said}"
        );
        assert!(
            said.contains("CVN changed from 1CA50F3E to 20000002"),
            "{said}"
        );
        assert!(
            !said.contains("7E9"),
            "an unchanged module is not named: {said}"
        );
        assert!(
            said.contains("+3.0% before, -0.2% after (a change of -3.2 points)"),
            "{said}"
        );
        assert!(
            said.contains("Limiter: 88 mph before, 100 mph after"),
            "{said}"
        );
        let same = compare(&b, &b).join("\n");
        assert!(same.contains("the flash did not change"), "{same}");
        assert!(compare(&Snapshot::default(), &a)
            .join("\n")
            .contains("Speed error: not compared"));
    }

    #[test]
    fn the_saved_tire_factor_becomes_1_0_after_a_flash_that_changes_the_ecu() {
        let dir = crate::TestDir::new("extflash");
        let file = dir.join("tires.toml");
        let t = TireSetting {
            stock: "265/70R16".into(),
            installed: "285/70R17".into(),
            at_transmission: false,
            stock_ratio: None,
            installed_ratio: None,
            measured: None,
        };
        let vin = "ZZFEXTFLASH000001";
        crate::garage::set_tires_in(&file, vin, Some(t.clone())).unwrap();
        assert!((t.factor().unwrap() - 1.0).abs() > 0.01);
        assert!(tire_note(&t, true).unwrap().contains("must become 1.0"));
        assert!(tire_note(&t, false).is_none());
        assert!(apply_tire_reset(&file, vin).unwrap());
        let now = crate::garage::tires_in_file(&file, vin).unwrap();
        assert!((now.factor().unwrap() - 1.0).abs() < 1e-12);
        assert!(tire_note(&now, true).is_none());
        assert!(!apply_tire_reset(&file, "ZZFEXTFLASH000002").unwrap());
    }
}
