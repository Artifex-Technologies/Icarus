//! New trouble codes during a drive (ICA-183): while live values are read or a drive is recorded, the worker reads the
//! codes again every `EVERY` seconds, through the code read the Vehicle page's information uses (stored, pending and
//! permanent: services 03, 07 and 0A, reads only), and says each code it had not seen since I connected once (kept
//! through the worker opening the adapter again on the same vehicle, started again after a clear). Nothing read here is
//! kept: the code history is written by the connection's own read, as before.

/// How often the codes are read again during a drive, in seconds. A code is set by a monitor that runs once or twice a
/// drive cycle (a misfire's within a few hundred engine turns, a catalyst's or the evaporative system's once a drive), so a
/// look every five minutes says it within minutes of being set, for three requests where a recording sends thousands.
pub const EVERY: f64 = 300.0;

/// The vehicle must have answered the drive's reads this recently (seconds) for a check: none goes to a vehicle falling
/// asleep that has not parked yet.
pub const FRESH: f64 = 5.0;

/// Each code of a read ((kind, module, codes) for each module), one by one.
pub fn each(codes: &[(&'static str, String, Vec<String>)]) -> Vec<Found> {
    codes
        .iter()
        .flat_map(|(kind, module, list)| {
            list.iter().map(move |c| (*kind, module.clone(), c.clone()))
        })
        .collect()
}

/// The codes seen since I connected, and when they were last read.
pub struct CodeWatch {
    seen: std::collections::BTreeSet<String>,
    last: f64,
}

/// A code as read: (kind, module, code).
pub type Found = (&'static str, String, String);

/// The codes a read gave: (kind, module, codes) for each module that gave any.
pub type Codes = Vec<(&'static str, String, Vec<String>)>;

impl CodeWatch {
    /// The codes the connection read (the Vehicle page's, (kind, module, codes)), at `now`.
    pub fn new(codes: &[(&'static str, String, Vec<String>)], now: f64) -> CodeWatch {
        CodeWatch {
            seen: codes
                .iter()
                .flat_map(|(_, _, list)| list.iter().cloned())
                .collect(),
            last: now,
        }
    }

    /// Whether a check is due at `now`.
    pub fn due(&self, now: f64) -> bool {
        now - self.last >= EVERY
    }

    /// The check at `now` did not read (refused, or nothing answered): the next is `EVERY` from now.
    pub fn skipped(&mut self, now: f64) {
        self.last = now;
    }

    /// The codes a check at `now` read: those not seen on this connection before, each once (a code in several kinds or
    /// modules is one code), in the order read.
    pub fn read(&mut self, found: Vec<Found>, now: f64) -> Vec<Found> {
        self.last = now;
        found
            .into_iter()
            .filter(|(_, _, code)| self.seen.insert(code.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(list: &[(&'static str, &str)]) -> Vec<Found> {
        list.iter()
            .map(|(k, c)| (*k, "engine (7E8)".to_string(), c.to_string()))
            .collect()
    }

    /// ICA-183: a check is due every `EVERY` on the clock given; a code the connection read is never new, and a new one
    /// is new once, in whichever kind it comes back.
    #[test]
    fn a_new_code_once_and_an_old_one_never() {
        let mut w = CodeWatch::new(
            &[("stored", "engine (7E8)".into(), vec!["P0171".into()])],
            0.0,
        );
        assert!(!w.due(EVERY - 1.0) && w.due(EVERY));
        let new = w.read(found(&[("stored", "P0171"), ("pending", "P0301")]), EVERY);
        assert_eq!(new, found(&[("pending", "P0301")]));
        assert!(!w.due(EVERY + 1.0), "the next one EVERY from this one");
        let again = w.read(
            found(&[
                ("stored", "P0171"),
                ("stored", "P0301"),
                ("pending", "P0301"),
            ]),
            2.0 * EVERY,
        );
        assert!(again.is_empty(), "{again:?}");
        w.skipped(3.0 * EVERY);
        assert!(!w.due(3.5 * EVERY) && w.due(4.0 * EVERY));
    }
}
