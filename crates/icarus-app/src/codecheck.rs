//! New trouble codes during a drive (ICA-183): while live values are read or a drive is recorded, the worker reads the
//! codes again every `EVERY` seconds, through the code read the Vehicle page's information uses (stored, pending and
//! permanent: services 03, 07 and 0A, reads only), and says each code a module had not given since I connected once
//! (kept through the worker opening the adapter again on the same vehicle, started again after a clear). A module that
//! first answers later (asleep at the connection's read) is learned from that answer, nothing said of what it already
//! had. Nothing read here is kept: the code history is written by the connection's own read, as before.

/// How often the codes are read again during a drive, in seconds. A code is set by a monitor that runs once or twice a
/// drive cycle (a misfire's within a few hundred engine turns, a catalyst's or the evaporative system's once a drive), so a
/// look every five minutes says it within minutes of being set, for three requests where a recording sends thousands.
pub const EVERY: f64 = 300.0;

/// The vehicle must have answered the drive's reads this recently (seconds) for a check: none goes to a vehicle falling
/// asleep that has not parked yet.
pub const FRESH: f64 = 5.0;

/// The codes each module has given since I connected (by the module as the read names it, "engine (7E8)"), and when
/// they were last read.
pub struct CodeWatch {
    seen: std::collections::BTreeMap<String, std::collections::BTreeSet<String>>,
    last: f64,
}

/// A code as read: (kind, module, code).
pub type Found = (&'static str, String, String);

/// What a code read gave: (kind, module, codes) for each module that answered, those with none included.
pub type Codes = Vec<(&'static str, String, Vec<String>)>;

impl CodeWatch {
    /// The connection's code read (every module that answered it, with its codes), at `now`.
    pub fn new(codes: &[(&'static str, String, Vec<String>)], now: f64) -> CodeWatch {
        let mut w = CodeWatch {
            seen: Default::default(),
            last: now,
        };
        w.learn(codes, &Default::default());
        w
    }

    /// The modules of `codes` not in `known` learned with what they have, nothing said.
    fn learn(
        &mut self,
        codes: &[(&'static str, String, Vec<String>)],
        known: &std::collections::BTreeSet<String>,
    ) {
        for (_, module, list) in codes.iter().filter(|c| !known.contains(&c.1)) {
            self.seen
                .entry(module.clone())
                .or_default()
                .extend(list.iter().cloned());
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

    /// What a code read at `now` gave: the codes a module known before had not given, each once a module (a code in
    /// several kinds is one code), in the order read. A module answering for the first time is learned, nothing said.
    pub fn read(&mut self, codes: &[(&'static str, String, Vec<String>)], now: f64) -> Vec<Found> {
        self.last = now;
        let known: std::collections::BTreeSet<String> = self.seen.keys().cloned().collect();
        let mut new = Vec::new();
        for (kind, module, list) in codes.iter().filter(|c| known.contains(&c.1)) {
            let seen = self.seen.entry(module.clone()).or_default();
            for code in list {
                if seen.insert(code.clone()) {
                    new.push((*kind, module.clone(), code.clone()));
                }
            }
        }
        self.learn(codes, &known);
        new
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(list: &[(&'static str, &str, &[&str])]) -> Codes {
        list.iter()
            .map(|(k, m, c)| (*k, m.to_string(), c.iter().map(|c| c.to_string()).collect()))
            .collect()
    }

    /// ICA-183: a check is due every `EVERY` on the clock given; a code the connection read is never new, and a new one
    /// is new once, in whichever kind it comes back.
    #[test]
    fn a_new_code_once_and_an_old_one_never() {
        const ECM: &str = "engine (7E8)";
        let mut w = CodeWatch::new(&read(&[("stored", ECM, &["P0171"])]), 0.0);
        assert!(!w.due(EVERY - 1.0) && w.due(EVERY));
        let new = w.read(
            &read(&[("stored", ECM, &["P0171"]), ("pending", ECM, &["P0301"])]),
            EVERY,
        );
        assert_eq!(new, [("pending", ECM.to_string(), "P0301".to_string())]);
        assert!(!w.due(EVERY + 1.0), "the next one EVERY from this one");
        let again = w.read(
            &read(&[
                ("stored", ECM, &["P0171", "P0301"]),
                ("pending", ECM, &["P0301"]),
            ]),
            2.0 * EVERY,
        );
        assert!(again.is_empty(), "{again:?}");
        w.skipped(3.0 * EVERY);
        assert!(!w.due(3.5 * EVERY) && w.due(4.0 * EVERY));
    }

    /// ICA-183 (second review): what is new is a module's own: a module that answered the connection's read with no
    /// code has its first code said; one that did not answer then (asleep) is learned from its first answer, its codes
    /// in every kind taken as old, and only a code it gives after that is said.
    #[test]
    fn a_module_first_heard_later_is_learned_not_said() {
        const ECM: &str = "engine (7E8)";
        const TCM: &str = "transmission (7E9)";
        const ABS: &str = "brakes (7EA)";
        let mut w = CodeWatch::new(
            &read(&[("stored", ECM, &["P0171"]), ("stored", TCM, &[])]),
            0.0,
        );
        let first = w.read(
            &read(&[
                ("stored", ECM, &["P0171"]),
                ("stored", TCM, &["P0700"]),
                ("stored", ABS, &["C0035"]),
                ("pending", ABS, &["C0040"]),
            ]),
            EVERY,
        );
        assert_eq!(first, [("stored", TCM.to_string(), "P0700".to_string())]);
        let later = w.read(
            &read(&[("pending", ABS, &["C0035", "C0040", "C0051"])]),
            2.0 * EVERY,
        );
        assert_eq!(later, [("pending", ABS.to_string(), "C0051".to_string())]);
    }
}
