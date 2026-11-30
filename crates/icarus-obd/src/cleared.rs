//! "Were this vehicle's codes cleared recently?" (ICA-174): the question to ask of a used vehicle, or a friend's, before
//! trusting an empty code list. A clear (service 04, a scan tool's button) wipes the codes, the freeze frame and the
//! monitors' results, and sets three counters the engine computer keeps back to zero; they are standard values anyone
//! may read:
//!
//! - distance since codes were cleared (01 PID 31, km; stops at 65,535);
//! - warm-ups since codes were cleared (01 PID 30; stops at 255);
//! - engine run time since codes were cleared (01 PID 4E, minutes; stops at 65,535).
//!
//! Any one of them under its threshold says the counters were reset recently: each counts only what happened since, so
//! one low counter is enough, whatever the others say. The thresholds are Icarus's own, about what an emissions shop's
//! readiness rule of thumb comes to: `RECENT_KM` (100 miles), `RECENT_WARM_UPS`, `RECENT_MINUTES`. A counter that has
//! stopped at its top value is said as "at least".
//!
//! **Low counters do not prove a clear.** Disconnecting the battery, or fitting another engine computer, resets the
//! same counters, and nothing read here tells the three apart. So the verdict never states a clear as a fact: its first
//! words are "counters recently reset: codes cleared, the battery disconnected, or the engine computer replaced", a
//! reason to ask, not proof that a fault was hidden.
//!
//! Beside the verdict: the monitors that have not run since, and the check-engine light's own distance and time (01
//! PIDs 21 and 4D), which a clear zeroes too, so nonzero with the light off is a fault that came and went by itself with
//! no clear since. Reads only.

use crate::elm::ObdError;
use crate::j1979::{self, Monitors};
use crate::link::Link;
use crate::units;

/// Under this distance since the clear, in km (100 miles), it was recent.
pub const RECENT_KM: u16 = 161;
/// Under this many warm-ups since the clear, it was recent.
pub const RECENT_WARM_UPS: u8 = 10;
/// Under this much engine run time since the clear, in minutes (3 hours), it was recent.
pub const RECENT_MINUTES: u16 = 180;

/// What the engine computer has counted since its codes were last cleared, and what goes with it. A value the vehicle
/// does not give is None.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Counters {
    /// Distance since codes were cleared, km (01 PID 31).
    pub km: Option<u16>,
    /// Warm-ups since codes were cleared (01 PID 30).
    pub warm_ups: Option<u8>,
    /// Engine run time since codes were cleared, minutes (01 PID 4E).
    pub minutes: Option<u16>,
    /// Distance with the check-engine light on, km (01 PID 21).
    pub mil_km: Option<u16>,
    /// Engine run time with the check-engine light on, minutes (01 PID 4D).
    pub mil_minutes: Option<u16>,
    /// The check-engine light now (01 PID 01).
    pub mil: Option<bool>,
    /// The monitors that have not run since codes were cleared (01 PID 01).
    pub incomplete: Vec<String>,
    /// Whether the vehicle gave its monitors at all.
    pub monitors_read: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// At least one counter is under its threshold.
    Recent,
    /// Every counter the vehicle gives is at or over its threshold.
    NoSign,
    /// The vehicle gives none of the three counters.
    CannotTell,
}

impl Verdict {
    pub fn words(self) -> &'static str {
        match self {
            // never a clear stated as fact: the counters cannot tell a clear from the other two
            Verdict::Recent => {
                "counters recently reset: codes cleared, the battery disconnected, or the engine computer replaced"
            }
            Verdict::NoSign => "no sign of a recent clear",
            Verdict::CannotTell => "cannot tell",
        }
    }
}

/// The verdict with what it rests on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cleared {
    pub verdict: Verdict,
    pub counters: Counters,
}

/// "62 mi (100 km)", distances in miles first; "at least" when the counter has stopped at its top value.
fn distance(km: u16) -> String {
    format!(
        "{}{}",
        if km == u16::MAX { "at least " } else { "" },
        units::both("km", km as f64, 0)
    )
}

/// Engine running time: "25 min", "2 h 50 min", "9 h"; from 10 hours on in whole hours ("87 h"), where the minutes no
/// longer matter; "at least 1092 h" for a counter stopped at its top value. Under 10 hours nothing is rounded, so a time
/// just under a threshold never reads as the threshold itself.
fn run_time(minutes: u16) -> String {
    let at_least = if minutes == u16::MAX { "at least " } else { "" };
    let (h, m) = (minutes / 60, minutes % 60);
    match (h, m) {
        (0..=1, _) => format!("{at_least}{minutes} min"),
        (2..=9, 0) => format!("{at_least}{h} h"),
        (2..=9, _) => format!("{at_least}{h} h {m} min"),
        _ => format!("{at_least}{:.0} h", minutes as f64 / 60.0),
    }
}

fn warm_ups(n: u8) -> String {
    format!(
        "{}{n} warm-up{}",
        if n == u8::MAX { "at least " } else { "" },
        if n == 1 { "" } else { "s" }
    )
}

/// The verdict from the counters: any one of the three under its threshold says recent.
pub fn judge(counters: Counters) -> Cleared {
    let c = &counters;
    let recent = c.km.is_some_and(|v| v < RECENT_KM)
        || c.warm_ups.is_some_and(|v| v < RECENT_WARM_UPS)
        || c.minutes.is_some_and(|v| v < RECENT_MINUTES);
    let verdict = if recent {
        Verdict::Recent
    } else if c.km.is_none() && c.warm_ups.is_none() && c.minutes.is_none() {
        Verdict::CannotTell
    } else {
        Verdict::NoSign
    };
    Cleared { verdict, counters }
}

impl Cleared {
    /// The verdict in one line: "counters recently reset: codes cleared, the battery disconnected, or the engine computer
    /// replaced. 12 mi (20 km), 2 warm-ups and 25 min of engine running since (recent by distance, under 100 mi; ...)".
    pub fn headline(&self) -> String {
        let c = &self.counters;
        let mut since = Vec::new();
        let mut by = Vec::new();
        if let Some(km) = c.km {
            since.push(distance(km));
            if km < RECENT_KM {
                by.push("distance, under 100 mi".to_string());
            }
        }
        if let Some(n) = c.warm_ups {
            since.push(warm_ups(n));
            if n < RECENT_WARM_UPS {
                by.push(format!("warm-ups, under {RECENT_WARM_UPS}"));
            }
        }
        if let Some(m) = c.minutes {
            since.push(format!("{} of engine running", run_time(m)));
            if m < RECENT_MINUTES {
                by.push(format!("engine time, under {} h", RECENT_MINUTES / 60));
            }
        }
        let since = match since.as_slice() {
            [] => String::new(),
            [one] => one.clone(),
            [first @ .., last] => format!("{} and {last}", first.join(", ")),
        };
        match self.verdict {
            Verdict::CannotTell => format!(
                "{}: this vehicle gives none of the three counters since a clear (distance, warm-ups, engine time)",
                self.verdict.words()
            ),
            Verdict::Recent => format!(
                "{}. {} since (recent by {})",
                self.verdict.words(),
                crate::report::capital(&since),
                by.join("; ")
            ),
            Verdict::NoSign => format!(
                "{}: {since} since the counters were last reset",
                self.verdict.words()
            ),
        }
    }

    /// What goes with the verdict: the monitors not yet run, the check-engine light's own counters, and what else
    /// resets the counters.
    pub fn notes(&self) -> Vec<String> {
        let c = &self.counters;
        let mut out = Vec::new();
        let n = c.incomplete.len();
        let list = c.incomplete.join(", ");
        let plural = if n == 1 { "" } else { "s" };
        match self.verdict {
            Verdict::Recent if n > 0 => out.push(format!(
                "{n} monitor{plural} not yet run since: {list} (as after a reset; an emissions test wants them complete)"
            )),
            Verdict::Recent if c.monitors_read => {
                out.push("every monitor has run again since".to_string())
            }
            Verdict::NoSign if n > 0 => out.push(format!(
                "{n} monitor{plural} still not run: {list} (some wait for particular conditions, a fuel level or a cold \
                 start; a fault can keep one from running)"
            )),
            Verdict::CannotTell if n > 0 => out.push(format!(
                "{n} monitor{plural} not yet run since codes were cleared: {list} (the only sign there is here: it fits \
                 a recent reset, and a monitor that seldom runs)"
            )),
            _ => {}
        }
        if c.mil == Some(false) {
            let mut lit = Vec::new();
            if let Some(km) = c.mil_km.filter(|v| *v > 0) {
                lit.push(distance(km));
            }
            if let Some(m) = c.mil_minutes.filter(|v| *v > 0) {
                lit.push(run_time(m));
            }
            if !lit.is_empty() {
                out.push(format!(
                    "the check-engine light was on for {} and is off now: the fault stopped by itself and nothing was \
                     cleared since (a clear puts these back to zero), so read the stored and pending codes for what it was",
                    lit.join(", ")
                ));
            }
        }
        if self.verdict == Verdict::Recent {
            out.push(
                "the counters cannot say which of the three it was: a reason to ask, not proof a fault was hidden"
                    .to_string(),
            );
        }
        out
    }

    /// The headline and the notes, one line each.
    pub fn lines(&self) -> Vec<String> {
        let mut out = vec![self.headline()];
        out.extend(self.notes());
        out
    }
}

/// The engine's reading of a value (7E8, else the first module that answered), as a whole number.
fn engine(r: &[(u8, Vec<j1979::Reading>)], pid: u8) -> Option<f64> {
    let (_, list) = r.iter().find(|x| x.0 == pid)?;
    list.iter()
        .find(|x| x.from == "7E8")
        .or(list.first())
        .map(|x| x.value)
}

/// The engine's monitors among those read (each named "module (ID)", as the report names them): the engine's own
/// (7E8), else the first module's.
pub fn engine_monitors(list: &[(String, Monitors)]) -> Option<&Monitors> {
    list.iter()
        .find(|m| m.0.ends_with("(7E8)"))
        .or(list.first())
        .map(|m| &m.1)
}

/// Reads the counters (01 PIDs 31, 30, 4E, 21 and 4D: one request on CAN) and judges them, with the engine's `monitors`
/// (01 PID 01) as the caller already read them: the check-engine light and the monitors not yet run. Reads only.
pub fn check(link: &mut dyn Link, monitors: Option<&Monitors>) -> Result<Cleared, ObdError> {
    let r = j1979::read_many(link, &[0x31, 0x30, 0x4E, 0x21, 0x4D])?;
    let whole = |pid: u8| engine(&r, pid).map(|v| v.round().clamp(0.0, 65_535.0) as u16);
    Ok(judge(Counters {
        km: whole(0x31),
        warm_ups: whole(0x30).map(|v| v.min(255) as u8),
        minutes: whole(0x4E),
        mil_km: whole(0x21),
        mil_minutes: whole(0x4D),
        mil: monitors.map(|m| m.mil),
        incomplete: monitors
            .map(|m| {
                m.tests
                    .iter()
                    .filter(|t| !t.1)
                    .map(|t| t.0.to_string())
                    .collect()
            })
            .unwrap_or_default(),
        monitors_read: monitors.is_some(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::Elm;
    use crate::sim::SimCar;

    fn engine_monitors(elm: &mut Elm) -> Option<Monitors> {
        let a = elm.request(&[0x01, 0x01]).ok()?;
        a.iter()
            .filter(|x| x.data.len() >= 6 && x.data[..2] == [0x41, 0x01])
            .find_map(|x| j1979::monitors(&x.data[2..]))
    }

    fn on(car: SimCar) -> Cleared {
        let mut elm = Elm::connect(Box::new(car)).unwrap();
        let m = engine_monitors(&mut elm);
        check(&mut elm, m.as_ref()).unwrap()
    }

    /// ICA-174's done: the simulator with low counters gives the recent verdict and with high counters "no sign of a
    /// recent clear", distances in miles. The recent verdict names the three things that reset the counters, never a
    /// clear as a fact.
    #[test]
    fn low_counters_say_recently_cleared_and_high_ones_no_sign() {
        let low = on(SimCar::new().since_clear(20, 2, 25));
        assert_eq!(low.verdict, Verdict::Recent);
        assert_eq!(
            low.headline(),
            "counters recently reset: codes cleared, the battery disconnected, or the engine computer replaced. 12 mi \
             (20 km), 2 warm-ups and 25 min of engine running since (recent by distance, under 100 mi; warm-ups, under \
             10; engine time, under 3 h)"
        );
        let notes = low.notes();
        assert_eq!(
            notes[0],
            "1 monitor not yet run since: evaporative system (as after a reset; an emissions test wants them complete)"
        );
        assert_eq!(
            notes.last().unwrap(),
            "the counters cannot say which of the three it was: a reason to ask, not proof a fault was hidden"
        );
        // the light is on: its distance and time are no note
        assert_eq!(low.counters.mil, Some(true));
        assert_eq!(
            (low.counters.mil_km, low.counters.mil_minutes),
            (Some(40), Some(55))
        );
        assert_eq!(notes.len(), 2, "{notes:?}");

        let high = on(SimCar::new().since_clear(4000, 180, 5200));
        assert_eq!(high.verdict, Verdict::NoSign);
        assert_eq!(
            high.headline(),
            "no sign of a recent clear: 2485 mi (4000 km), 180 warm-ups and 87 h of engine running since the counters \
             were last reset"
        );
        assert_eq!(
            high.notes(),
            vec![
                "1 monitor still not run: evaporative system (some wait for particular conditions, a fuel level or a \
                 cold start; a fault can keep one from running)"
                    .to_string()
            ]
        );
        // a vehicle that gives none of the counters (the simulated vehicle as it was)
        let none = on(SimCar::new());
        assert_eq!(none.verdict, Verdict::CannotTell);
        assert!(
            none.headline()
                .starts_with("cannot tell: this vehicle gives none of the three counters"),
            "{}",
            none.headline()
        );
    }

    /// Any one recent counter decides, and a counter stopped at its top value is "at least".
    #[test]
    fn one_recent_counter_decides_and_a_stopped_counter_is_at_least() {
        // a long highway trip since: far, but two warm-ups
        let trip = judge(Counters {
            km: Some(900),
            warm_ups: Some(2),
            minutes: Some(540),
            ..Default::default()
        });
        assert_eq!(trip.verdict, Verdict::Recent);
        assert_eq!(
            trip.headline(),
            "counters recently reset: codes cleared, the battery disconnected, or the engine computer replaced. 559 mi \
             (900 km), 2 warm-ups and 9 h of engine running since (recent by warm-ups, under 10)"
        );
        // at the thresholds: not recent
        let edge = judge(Counters {
            km: Some(RECENT_KM),
            warm_ups: Some(RECENT_WARM_UPS),
            minutes: Some(RECENT_MINUTES),
            ..Default::default()
        });
        assert_eq!(edge.verdict, Verdict::NoSign);
        for c in [
            Counters {
                km: Some(RECENT_KM - 1),
                ..Default::default()
            },
            Counters {
                warm_ups: Some(RECENT_WARM_UPS - 1),
                ..Default::default()
            },
            Counters {
                minutes: Some(RECENT_MINUTES - 1),
                ..Default::default()
            },
        ] {
            assert_eq!(judge(c.clone()).verdict, Verdict::Recent, "{c:?}");
        }
        // only one counter given, and it is high
        let one = judge(Counters {
            km: Some(12_000),
            ..Default::default()
        });
        assert_eq!(
            one.headline(),
            "no sign of a recent clear: 7456 mi (12000 km) since the counters were last reset"
        );
        // every counter stopped at its top
        let top = judge(Counters {
            km: Some(65_535),
            warm_ups: Some(255),
            minutes: Some(65_535),
            ..Default::default()
        });
        assert_eq!(top.verdict, Verdict::NoSign);
        assert_eq!(
            top.headline(),
            "no sign of a recent clear: at least 40722 mi (65535 km), at least 255 warm-ups and at least 1092 h of \
             engine running since the counters were last reset"
        );
        assert_eq!(warm_ups(1), "1 warm-up");
        // engine time just under its threshold never reads as the threshold: "2 h 50 min ... under 3 h", not "3 h"
        let near = judge(Counters {
            km: Some(900),
            warm_ups: Some(40),
            minutes: Some(170),
            ..Default::default()
        });
        assert_eq!(near.verdict, Verdict::Recent);
        assert!(
            near.headline()
                .ends_with("40 warm-ups and 2 h 50 min of engine running since (recent by engine time, under 3 h)"),
            "{}",
            near.headline()
        );
        for (minutes, words) in [
            (0, "0 min"),
            (119, "119 min"),
            (120, "2 h"),
            (151, "2 h 31 min"),
            (179, "2 h 59 min"),
            (180, "3 h"),
            (599, "9 h 59 min"),
            (600, "10 h"),
            (5200, "87 h"),
            (65_535, "at least 1092 h"),
        ] {
            assert_eq!(run_time(minutes), words, "{minutes} min");
        }
    }

    /// The light's own distance and time, nonzero with the light off: a fault that came and went, and no clear since.
    #[test]
    fn the_lights_counters_nonzero_with_the_light_off_are_noted() {
        let healed = judge(Counters {
            km: Some(3000),
            warm_ups: Some(120),
            minutes: Some(4000),
            mil_km: Some(40),
            mil_minutes: Some(55),
            mil: Some(false),
            monitors_read: true,
            ..Default::default()
        });
        assert_eq!(healed.verdict, Verdict::NoSign);
        let notes = healed.notes();
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(
            notes[0].starts_with(
                "the check-engine light was on for 25 mi (40 km), 55 min and is off now: the fault stopped by itself"
            ),
            "{notes:?}"
        );
        // zero with the light off, or nonzero with it on: nothing to note
        for (km, mil) in [(0, false), (40, true)] {
            let c = judge(Counters {
                km: Some(3000),
                mil_km: Some(km),
                mil_minutes: Some(km),
                mil: Some(mil),
                monitors_read: true,
                ..Default::default()
            });
            assert!(c.notes().is_empty(), "{:?}", c.notes());
        }
        // recent, every monitor already run again
        let rerun = judge(Counters {
            km: Some(100),
            mil: Some(false),
            monitors_read: true,
            ..Default::default()
        });
        assert_eq!(rerun.notes()[0], "every monitor has run again since");
        // no counters: the monitors are the only sign
        let blind = judge(Counters {
            incomplete: vec!["catalyst".into(), "evaporative system".into()],
            monitors_read: true,
            ..Default::default()
        });
        assert_eq!(blind.verdict, Verdict::CannotTell);
        assert!(
            blind.notes()[0].starts_with(
                "2 monitors not yet run since codes were cleared: catalyst, evaporative system"
            ),
            "{:?}",
            blind.notes()
        );
    }

    /// After a clear on the simulated vehicle (engine off), the counters are back at zero and the verdict follows.
    #[test]
    fn a_clear_puts_the_counters_back_to_zero() {
        let car = SimCar::engine_off().since_clear(4000, 180, 5200);
        let mut elm = Elm::connect(Box::new(car)).unwrap();
        assert_eq!(check(&mut elm, None).unwrap().verdict, Verdict::NoSign);
        crate::clear::clear_obd(&mut elm).unwrap();
        let m = engine_monitors(&mut elm);
        let after = check(&mut elm, m.as_ref()).unwrap();
        assert_eq!(after.verdict, Verdict::Recent);
        assert_eq!(
            (
                after.counters.km,
                after.counters.warm_ups,
                after.counters.minutes
            ),
            (Some(0), Some(0), Some(0))
        );
        assert_eq!(
            (after.counters.mil_km, after.counters.mil_minutes),
            (Some(0), Some(0))
        );
        assert!(after.counters.incomplete.len() >= 4, "{after:?}");
        assert!(
            after.headline().starts_with(
                "counters recently reset: codes cleared, the battery disconnected, or the engine computer replaced. 0 \
                 mi (0 km), 0 warm-ups and 0 min of engine running since"
            ),
            "{}",
            after.headline()
        );
    }
}
