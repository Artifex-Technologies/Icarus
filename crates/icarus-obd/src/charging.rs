//! Battery and charging: the voltage the engine module sees (PID 42, else the adapter's reading of the port, and the
//! verdict says which: ICA-111), with engine
//! speed, over some seconds, judged for the battery fitted. Engine running: is the alternator charging enough for this
//! battery (an AGM wants a higher absorption voltage than a flooded one) and not too much. Engine off (after sitting an
//! hour, so the surface charge has gone): about how charged it is.
//!
//! The ranges are the usual guidance for 12 V lead-acid batteries; the battery maker's figures come first. The module's
//! reading is a little below the battery's terminals (wiring), and many newer vehicles lower the alternator voltage on
//! purpose once the battery is full ("smart charging"), so one low reading is not a fault: watch a whole drive.

use crate::elm::ObdError;
use crate::j1979;
use crate::link::Link;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Battery {
    Agm,
    Flooded,
}

impl Battery {
    pub fn parse(s: &str) -> Option<Battery> {
        match s.to_lowercase().as_str() {
            "agm" => Some(Battery::Agm),
            "flooded" | "lead-acid" | "wet" => Some(Battery::Flooded),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Battery::Agm => "AGM",
            Battery::Flooded => "flooded (wet) lead-acid",
        }
    }
}

/// The voltage at which the battery is being charged, for this battery: its full resting voltage (12.8 V for an AGM,
/// 12.6 V for a flooded one, the first step of `judge`'s state of charge) plus 0.4 V. A battery alone does not hold
/// above that for long (the surface charge after a drive fades), so a reading there means the alternator is running: the
/// cranking test's sign that the engine started (`crank`), and a parked window's sign to read the vehicle again
/// (ICA-180). For a flooded battery it is `judge`'s own 13 V, under which a running engine is not charging.
pub fn charging_level(battery: Battery) -> f64 {
    match battery {
        Battery::Agm => 13.2,
        Battery::Flooded => 13.0,
    }
}

/// Where a check's voltages came from (ICA-111).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The engine computer's own reading (OBD-II PID 42, control module voltage).
    Module,
    /// The adapter's reading at the OBD port (an ELM327's ATRV): the engine computer gave none. A clone's can be about
    /// 1.5 V off.
    Adapter,
    /// Some samples from each.
    Both,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub running: bool,
    pub samples: usize,
    pub avg: f64,
    pub min: f64,
    pub max: f64,
    /// What the voltages mean, and (from `check`) where they were measured.
    pub verdict: String,
    pub ok: bool,
    /// Where the voltages were measured (`check` says; None from `judge` alone, which is given only numbers).
    pub source: Option<Source>,
}

impl Check {
    /// Where the voltages came from, in words (ICA-111); for the adapter's own reading, that it can be off, and to
    /// check with a multimeter when the verdict is not good or would be another within 0.3 V (`close`).
    pub fn source_words(source: Source, close: bool) -> String {
        let multimeter = if close {
            " This reading is one to check with a multimeter on the battery before acting on it."
        } else {
            ""
        };
        match source {
            Source::Module => "Measured by the engine computer (PID 42), which can read a few tenths of a volt under the \
                               battery's own terminals."
                .into(),
            Source::Adapter => format!(
                "Measured by the adapter at the OBD port (ATRV): the engine computer gives no voltage here (PID 42), \
                 and an adapter's own reading can be off (a clone's by about 1.5 V).{multimeter}"
            ),
            Source::Both => format!(
                "Measured partly by the engine computer (PID 42) and partly by the adapter at the OBD port (ATRV), \
                 whose own reading can be off (a clone's by about 1.5 V).{multimeter}"
            ),
        }
    }

    /// This check as measured from `source`: the source kept, and said after the verdict.
    fn measured_by(mut self, source: Source, battery: Battery) -> Check {
        // a borderline reading: the verdict would be good or not good the other way 0.3 V higher or lower
        let close = !self.ok
            || [self.avg - 0.3, self.avg + 0.3]
                .iter()
                .any(|v| judge(&[*v], self.running, battery).is_some_and(|c| c.ok != self.ok));
        self.verdict = format!("{} {}", self.verdict, Check::source_words(source, close));
        self.source = Some(source);
        self
    }
}

/// Judges voltages (engine running or not) for a battery.
pub fn judge(volts: &[f64], running: bool, battery: Battery) -> Option<Check> {
    if volts.is_empty() {
        return None;
    }
    let avg = volts.iter().sum::<f64>() / volts.len() as f64;
    let (min, max) = volts
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), v| {
            (a.min(*v), b.max(*v))
        });
    let agm = battery == Battery::Agm;
    let (verdict, ok) = if running {
        let (good_from, good_to) = if agm { (14.1, 14.8) } else { (13.8, 14.5) };
        if avg < 13.0 {
            ("Not charging (or resting on purpose: some vehicles lower the alternator voltage when the battery is full). Watch a whole drive; if it stays under 13 V, check the alternator, its belt and the battery cables.".to_string(), false)
        } else if avg < good_from {
            (
                format!(
                    "Charging lightly ({avg:.2} V). {}",
                    if agm {
                        "An AGM is kept up at this voltage but not fully charged (it wants about 14.4-14.8 V to finish): a smart charger with an AGM mode now and then keeps it at its best."
                    } else {
                        "Enough to keep a flooded battery up; a full charge takes longer."
                    }
                ),
                true,
            )
        } else if avg <= good_to {
            (format!("Good for {} ({avg:.2} V).", battery.name()), true)
        } else {
            (format!("High ({avg:.2} V): over about {good_to} V a {} battery is overcharged and dries out. Check the voltage regulator.", battery.name()), false)
        }
    } else {
        // resting voltage to state of charge (after sitting)
        let steps: [(f64, &str); 4] = if agm {
            [
                (12.8, "full"),
                (12.6, "about 75 %"),
                (12.4, "about 50 %"),
                (12.2, "about 25 %"),
            ]
        } else {
            [
                (12.6, "full"),
                (12.4, "about 75 %"),
                (12.2, "about 50 %"),
                (12.0, "about 25 %"),
            ]
        };
        let state = steps
            .iter()
            .find(|(v, _)| avg >= *v)
            .map(|(_, s)| *s)
            .unwrap_or("low");
        let ok = avg >= steps[1].0;
        (format!("Resting at {avg:.2} V: {state} for {} (read it after the vehicle has sat an hour; just after driving the reading is high). {}", battery.name(), if ok { "" } else { "Charge it soon: a lead-acid battery left low loses capacity for good." }), ok)
    };
    Some(Check {
        running,
        samples: volts.len(),
        avg,
        min,
        max,
        verdict: verdict.trim_end().to_string(),
        ok,
        source: None,
    })
}

/// The least a sound battery reads with the key on and the engine off: the lights, pumps and modules that wakes hold it
/// well under its resting voltage (my truck's reads 11.4 to 11.7 V there, and starts at once).
pub const KEY_ON_LOW: f64 = 11.0;

/// A stopped engine's voltage read with the key on (the engine computer answers only then), judged for what it can say:
/// no state of charge, since the loads the key brings hold the voltage down, unless it is high in spite of them. Read as
/// a resting voltage, a sound battery would be called empty (ICA-270).
fn key_on(c: Check, battery: Battery) -> Check {
    if c.ok {
        return Check {
            verdict: format!(
                "{} It was read with the key on, so the battery holds at least that.",
                c.verdict
            ),
            ..c
        };
    }
    let v = c.avg;
    let how = "For its state of charge: measure at the battery after an hour with the key off.";
    let (verdict, ok) = if v >= KEY_ON_LOW {
        (
            format!(
                "{v:.2} V with the key on and the engine off: what the key turns on holds the voltage down, so this does \
                 not say how charged the {} battery is, and is not low by itself. {how}",
                battery.name()
            ),
            true,
        )
    } else {
        (
            format!(
                "{v:.2} V with the key on and the engine off is low, even with what the key turns on: charge the {} \
                 battery and have it tested. {how}",
                battery.name()
            ),
            false,
        )
    };
    Check { verdict, ok, ..c }
}

/// Samples for `seconds` (every half second) and judges.
pub fn check(elm: &mut dyn Link, seconds: u64, battery: Battery) -> Result<Check, String> {
    let e = |x: ObdError| x.to_string();
    let first = |r: Vec<j1979::Reading>| {
        r.iter()
            .find(|x| x.from == "7E8")
            .or(r.first())
            .map(|x| x.value)
    };
    let mut volts = Vec::new();
    // how many of them the engine computer gave, and how many the adapter (ICA-111)
    let (mut module, mut adapter) = (0usize, 0usize);
    let mut rpm_max: f64 = 0.0;
    // the engine computer answered: the key is on
    let mut awake = false;
    let end = Instant::now() + Duration::from_secs(seconds.max(2));
    while Instant::now() < end {
        let t0 = Instant::now();
        let v = match j1979::read(elm, 0x42) {
            Ok(r) => first(r),
            Err(ObdError::NoData) => None,
            Err(x) => return Err(e(x)),
        };
        let v = match v {
            Some(v) => {
                module += 1;
                Some(v)
            }
            None => elm.voltage().inspect(|_| adapter += 1),
        };
        if let Some(v) = v {
            volts.push(v);
        }
        if let Ok(r) = j1979::read(elm, 0x0C) {
            awake |= !r.is_empty();
            rpm_max = rpm_max.max(first(r).unwrap_or(0.0));
        }
        std::thread::sleep(Duration::from_millis(500).saturating_sub(t0.elapsed()));
    }
    let source = match (module, adapter) {
        (_, 0) => Source::Module,
        (0, _) => Source::Adapter,
        _ => Source::Both,
    };
    let running = rpm_max >= 400.0;
    judge(&volts, running, battery)
        .map(|c| {
            if !running && (awake || module > 0) {
                key_on(c, battery)
            } else {
                c
            }
        })
        .map(|c| c.measured_by(source, battery))
        .ok_or_else(|| "no voltage could be read".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::Elm;

    #[test]
    fn verdicts() {
        let agm = |v: f64, run: bool| judge(&[v, v], run, Battery::Agm).unwrap();
        assert!(agm(14.4, true).ok && agm(14.4, true).verdict.starts_with("Good"));
        assert!(
            agm(13.6, true).verdict.starts_with("Charging lightly")
                && agm(13.6, true).verdict.contains("AGM mode")
        );
        assert!(!agm(15.2, true).ok);
        assert!(!agm(12.4, true).ok, "under 13 V running");
        assert!(agm(12.85, false).verdict.contains("full"));
        assert!(!agm(12.3, false).ok && agm(12.3, false).verdict.contains("Charge it soon"));
        let flooded = judge(&[12.65], false, Battery::Flooded).unwrap();
        assert!(
            flooded.verdict.contains("full"),
            "12.65 V is full for a flooded battery"
        );
        assert!(judge(&[], true, Battery::Agm).is_none());
        assert_eq!(Battery::parse("AGM"), Some(Battery::Agm));
    }

    /// ICA-270: the key on and the engine off is not a rested battery: 11.6 V there is no empty one, 10.6 V is low
    /// whatever is on, and a good reading in spite of the loads still counts.
    #[test]
    fn a_reading_with_the_key_on_is_not_a_resting_one() {
        let at = |v: f64| key_on(judge(&[v], false, Battery::Agm).unwrap(), Battery::Agm);
        assert!(!judge(&[11.6], false, Battery::Agm).unwrap().ok);
        let c = at(11.6);
        assert!(
            c.ok && c.verdict.contains("does not say how charged"),
            "{c:?}"
        );
        assert!(!c.verdict.contains("Charge it soon"));
        assert!(!at(10.6).ok);
        let c = at(12.7);
        assert!(c.ok && c.verdict.contains("at least that"), "{c:?}");
    }

    #[test]
    fn the_simulated_vehicle() {
        let mut elm = Elm::connect(Box::new(crate::sim::SimCar::new())).unwrap();
        let c = check(&mut elm, 2, Battery::Agm).unwrap();
        assert!(c.running && c.ok && (c.avg - 14.1).abs() < 0.01, "{c:?}");
        // ICA-111: the verdict says where the voltage came from
        assert_eq!(c.source, Some(Source::Module));
        assert!(
            c.verdict
                .contains("Measured by the engine computer (PID 42)"),
            "{}",
            c.verdict
        );
        assert!(!c.verdict.contains("ATRV") && !c.verdict.contains("multimeter"));
        let mut elm = Elm::connect(Box::new(crate::sim::SimCar::engine_off())).unwrap();
        let c = check(&mut elm, 2, Battery::Agm).unwrap();
        assert!(!c.running && (c.avg - 12.65).abs() < 0.01, "{c:?}");
        assert_eq!(c.source, Some(Source::Module));
    }

    /// The simulated vehicle, engine off, behind an adapter that passes everything on but the engine computer's
    /// voltage: `01 42` gets NO DATA, as from a vehicle that does not offer it.
    struct NoPid42 {
        car: crate::sim::SimCar,
        said: std::collections::VecDeque<u8>,
    }

    impl crate::port::Port for NoPid42 {
        fn send(&mut self, data: &[u8]) -> std::io::Result<()> {
            let asked: String = data
                .iter()
                .map(|b| *b as char)
                .filter(|c| !c.is_whitespace())
                .collect();
            if asked.starts_with("0142") {
                self.said.extend(b"NO DATA\r\r>".iter());
                return Ok(());
            }
            self.car.send(data)
        }
        fn recv(&mut self, buf: &mut [u8], timeout: Duration) -> std::io::Result<usize> {
            if self.said.is_empty() {
                return self.car.recv(buf, timeout);
            }
            let n = buf.len().min(self.said.len());
            for (b, s) in buf.iter_mut().zip(self.said.drain(..n)) {
                *b = s;
            }
            Ok(n)
        }
    }

    /// ICA-111: with PID 42 unanswered the check falls back to the adapter's ATRV (12.6 V on the simulated adapter)
    /// and says so: the adapter's reading, that a clone's can be off, and, since 12.6 V resting is within 0.3 V of
    /// another verdict for an AGM, a multimeter.
    #[test]
    fn a_verdict_from_the_adapters_reading_says_so() {
        let mut elm = Elm::connect(Box::new(NoPid42 {
            car: crate::sim::SimCar::engine_off(),
            said: Default::default(),
        }))
        .unwrap();
        let c = check(&mut elm, 2, Battery::Agm).unwrap();
        assert_eq!(c.source, Some(Source::Adapter));
        assert!(!c.running && (c.avg - 12.6).abs() < 0.01, "{c:?}");
        assert!(
            c.verdict
                .contains("Measured by the adapter at the OBD port (ATRV)")
                && c.verdict
                    .contains("the engine computer gives no voltage here (PID 42)")
                && c.verdict.contains("a clone's by about 1.5 V"),
            "{}",
            c.verdict
        );
        assert!(c.verdict.contains("multimeter"), "{}", c.verdict);
        assert!(c.verdict.starts_with("Resting at 12.60 V"), "{}", c.verdict);
    }

    /// The source's words: the multimeter only for a reading close to the line (or a verdict that is not good), and
    /// never for the engine computer's own.
    #[test]
    fn the_source_in_words() {
        let far = judge(&[14.45], true, Battery::Agm)
            .unwrap()
            .measured_by(Source::Adapter, Battery::Agm);
        assert!(far.ok && far.verdict.contains("(ATRV)"), "{}", far.verdict);
        assert!(!far.verdict.contains("multimeter"), "{}", far.verdict);
        let close = judge(&[14.6], true, Battery::Agm)
            .unwrap()
            .measured_by(Source::Adapter, Battery::Agm);
        assert!(
            close.ok && close.verdict.contains("multimeter"),
            "{}",
            close.verdict
        );
        let bad = judge(&[12.1], false, Battery::Flooded)
            .unwrap()
            .measured_by(Source::Both, Battery::Flooded);
        assert!(!bad.ok && bad.verdict.contains("partly") && bad.verdict.contains("multimeter"));
        let module = judge(&[12.1], false, Battery::Flooded)
            .unwrap()
            .measured_by(Source::Module, Battery::Flooded);
        assert!(!module.verdict.contains("multimeter") && module.source == Some(Source::Module));
        assert_eq!(judge(&[12.6], false, Battery::Agm).unwrap().source, None);
    }
}
