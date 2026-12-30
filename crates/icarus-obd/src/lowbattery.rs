//! A low battery is said before a vehicle is read, and stops a long read (ICA-306). With the engine off the ignition and
//! every module draw on the battery while Icarus reads, and a weak one can end up unable to start the engine.
//!
//! The voltage at the OBD port is measured first. Under `LOW` with the engine not running it is said in plain words; under
//! `FLAT` a long read does not start unless told to, and one under way stops. A running engine charges the battery, so
//! nothing is said of it here. An adapter that cannot measure is no reason to refuse a read. Reads only: the writes keep
//! their own, stricter check (`actuator::battery_holds`).

use std::time::{Duration, Instant};

use crate::link::Link;

/// Under this, with the ignition on and the engine off, a battery is low.
pub const LOW: f64 = 11.8;
/// Under this a long read does not start by itself: an engine may not start on it.
pub const FLAT: f64 = 11.0;
/// A reading under this is an adapter that measures nothing, not a battery: no module would answer on it.
const NOT_A_BATTERY: f64 = 3.0;
/// How often a long read measures the battery again.
const EVERY: Duration = Duration::from_secs(10);
/// Above this engine speed (rpm) the engine runs.
const RUNNING: f64 = 50.0;

/// The battery before or during a read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Level {
    /// High enough, or the engine is running.
    Fine,
    /// This adapter cannot measure it.
    Unmeasured,
    Low(f64),
    Flat(f64),
}

/// Measures the battery now. The engine computer is asked for its speed only when the voltage is low.
pub fn level(link: &mut dyn Link) -> Level {
    let Some(v) = link
        .voltage()
        .filter(|v| v.is_finite() && *v >= NOT_A_BATTERY)
    else {
        return Level::Unmeasured;
    };
    if v >= LOW || running(link) {
        Level::Fine
    } else if v >= FLAT {
        Level::Low(v)
    } else {
        Level::Flat(v)
    }
}

fn running(link: &mut dyn Link) -> bool {
    crate::j1979::read(link, 0x0C).is_ok_and(|r| r.iter().any(|x| x.value > RUNNING))
}

impl Level {
    /// What to say of it before a read; None where there is nothing to say.
    pub fn words(&self) -> Option<String> {
        match self {
            Level::Fine | Level::Unmeasured => None,
            Level::Low(v) => Some(format!(
                "Low battery: {v:.1} V with the engine off. Start the engine, or keep this short and switch the ignition \
                 off after."
            )),
            Level::Flat(v) => Some(format!(
                "Very low battery: {v:.1} V with the engine off. Reading on could leave the vehicle unable to start. \
                 Start the engine now, or switch the ignition off and charge the battery."
            )),
        }
    }
}

/// The battery watched through a long read.
#[derive(Debug)]
pub struct Watch {
    /// None: not watched.
    every: Option<Duration>,
    last: Instant,
}

impl Watch {
    /// One that never stops a read: the user said to read anyway, or the read is short.
    pub fn off() -> Watch {
        Watch {
            every: None,
            last: Instant::now(),
        }
    }

    /// For a read on `link`: a simulated vehicle answers in no time, so it is measured at every step.
    pub fn on(link: &dyn Link) -> Watch {
        let every = match link.stand_in() {
            Some(_) => Duration::ZERO,
            None => EVERY,
        };
        Watch {
            every: Some(every),
            last: Instant::now(),
        }
    }

    /// Whether it can stop a read at all.
    pub fn watches(&self) -> bool {
        self.every.is_some()
    }

    /// For live values in the window, simulated or not: measured every `EVERY`.
    pub fn paced() -> Watch {
        Watch {
            every: Some(EVERY),
            last: Instant::now(),
        }
    }

    /// Between two steps of a read: measures when it is time to, and says why the read must stop, if it must.
    pub fn stops(&mut self, link: &mut dyn Link) -> Option<String> {
        if self.last.elapsed() < self.every? {
            return None;
        }
        self.last = Instant::now();
        match level(link) {
            Level::Flat(v) => Some(format!(
                "stopped: the battery fell to {v:.1} V with the engine off (start the engine, or switch the ignition off \
                 and charge the battery)"
            )),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::Elm;
    use crate::sim::SimCar;

    fn at(car: SimCar, volts: &[f64]) -> Elm {
        Elm::connect(Box::new(car.with_battery(volts))).unwrap()
    }

    #[test]
    fn the_battery_is_judged_with_the_engine_off_only() {
        let off = |v| level(&mut at(SimCar::engine_off(), &[v]));
        assert_eq!(off(12.6), Level::Fine);
        assert_eq!(off(11.8), Level::Fine);
        assert_eq!(off(11.4), Level::Low(11.4));
        assert_eq!(off(11.0), Level::Low(11.0));
        assert_eq!(off(5.6), Level::Flat(5.6));
        assert_eq!(off(0.0), Level::Unmeasured);
        // running: charging at 13.5 V, or low for a reason of its own
        assert_eq!(level(&mut at(SimCar::new(), &[13.5])), Level::Fine);
        assert_eq!(level(&mut at(SimCar::new(), &[10.5])), Level::Fine);
        assert!(Level::Fine.words().is_none() && Level::Unmeasured.words().is_none());
        assert!(Level::Low(11.4).words().unwrap().contains("11.4 V"));
        assert!(Level::Flat(5.6)
            .words()
            .unwrap()
            .contains("unable to start"));
    }

    #[test]
    fn a_battery_that_falls_stops_the_read_and_one_let_through_does_not() {
        // connecting takes the first measurement
        let mut e = at(SimCar::engine_off(), &[11.4, 11.4, 11.2, 10.8]);
        let mut w = Watch::on(&e);
        assert_eq!(w.stops(&mut e), None, "11.4 V");
        assert_eq!(w.stops(&mut e), None, "11.2 V");
        assert!(w.stops(&mut e).unwrap().contains("fell to 10.8 V"));
        assert_eq!(Watch::off().stops(&mut e), None);
        // measured only now and then on a real vehicle
        let mut w = Watch::paced();
        assert_eq!(w.stops(&mut e), None);
    }

    /// The report keeps what was read before the battery fell, and says at its top that it is not whole.
    #[test]
    fn a_report_cut_short_says_so() {
        let ps = crate::vehicles::builtin();
        let mut e = at(SimCar::engine_off(), &[11.4, 11.4, 10.8]);
        let mut w = Watch::on(&e);
        let d = crate::report::collect_watched(&mut e, &ps, true, &mut w).unwrap();
        assert!(d.vin.is_some() && !d.codes.is_empty() && d.modules.is_empty());
        let text = crate::report::markdown(&d);
        assert!(
            text.contains("not whole") && text.contains("10.8 V"),
            "{text}"
        );
        let whole = crate::report::collect(&mut at(SimCar::engine_off(), &[12.6]), &ps, false);
        assert!(!crate::report::markdown(&whole.unwrap()).contains("not whole"));
    }
}
