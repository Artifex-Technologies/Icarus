//! Decoded signals graphed over time on the Bus page (ICA-249): up to six signals a DBC names are picked, and each keeps
//! the values it had as the views came in, for the page's graph (the one Live data uses). Nothing is sent. A series has a
//! point per view (a few a second), not per frame: a signal that changes faster than that is sampled, not drawn whole.

use crate::worker::BusRow;
use std::collections::VecDeque;

/// How many signals can be graphed at once.
pub const MAX: usize = 6;
/// Seconds of history kept per signal.
pub const KEEP_S: f64 = 120.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    pub id: u32,
    pub ext: bool,
    pub signal: String,
    pub unit: String,
}

#[derive(Default)]
pub struct SignalPlots {
    pub picks: Vec<Pick>,
    /// (seconds, value) per pick, oldest first.
    pub hist: Vec<VecDeque<(f64, f64)>>,
}

impl SignalPlots {
    pub fn is_picked(&self, id: u32, ext: bool, signal: &str) -> bool {
        self.picks
            .iter()
            .any(|p| p.id == id && p.ext == ext && p.signal == signal)
    }

    /// Picks the signal, or drops it when it is picked already. False when six are picked and it is a seventh.
    pub fn toggle(&mut self, pick: Pick) -> bool {
        if let Some(i) = self
            .picks
            .iter()
            .position(|p| p.id == pick.id && p.ext == pick.ext && p.signal == pick.signal)
        {
            self.picks.remove(i);
            self.hist.remove(i);
            return true;
        }
        if self.picks.len() >= MAX {
            return false;
        }
        self.picks.push(pick);
        self.hist.push(VecDeque::new());
        true
    }

    pub fn clear(&mut self) {
        self.picks.clear();
        self.hist.clear();
    }

    /// Takes each pick's value from a view's rows (the last bytes of each ID) at `at` seconds. A view at a time already
    /// taken (the same view twice) adds nothing; a new watch (time going back for any pick) starts every graph again.
    pub fn feed(&mut self, dbc: &icarus_core::dbc::Dbc, at: f64, rows: &[BusRow]) {
        if self
            .hist
            .iter()
            .any(|h| h.back().is_some_and(|(t, _)| at < *t))
        {
            self.hist.iter_mut().for_each(|h| h.clear());
        }
        for (p, h) in self.picks.iter().zip(self.hist.iter_mut()) {
            if h.back().is_some_and(|(t, _)| at == *t) {
                continue;
            }
            let Some((_, _, _, data, _, _)) = rows.iter().find(|r| r.0 == p.id && r.5 == p.ext)
            else {
                continue;
            };
            let Some((_, values)) = dbc.decode(p.id, p.ext, data) else {
                continue;
            };
            if let Some(v) = values.iter().find(|d| d.signal == p.signal) {
                h.push_back((at, v.value));
            }
            while h.front().is_some_and(|(t, _)| at - t > KEEP_S) {
                h.pop_front();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use icarus_obd::bus::{Analyzer, Frame};

    const DBC: &str = "VERSION \"\"\n\nBO_ 512 Engine: 8 ECU\n SG_ EngineSpeed : 0|16@1+ (0.25,0) [0|8000] \"rpm\" Vector__XXX\n SG_ Throttle : 16|8@1+ (0.5,0) [0|100] \"%\" Vector__XXX\n\nBO_ 513 Other: 2 ECU\n SG_ Temp : 0|8@1- (1,-40) [-40|215] \"degC\" Vector__XXX\n";

    fn pick(id: u32, s: &str) -> Pick {
        Pick {
            id,
            ext: false,
            signal: s.into(),
            unit: String::new(),
        }
    }

    #[test]
    fn six_at_most_and_toggling_removes() {
        let mut p = SignalPlots::default();
        for i in 0..MAX {
            assert!(p.toggle(pick(1, &format!("S{i}"))));
        }
        assert!(!p.toggle(pick(1, "S7")));
        assert!(p.toggle(pick(1, "S0")));
        assert_eq!((p.picks.len(), p.hist.len()), (5, 5));
        assert!(p.toggle(pick(1, "S7")));
    }

    /// A simulated bus sending Engine (ID 0x200) with a rising then falling speed and Other (0x201) with a
    /// temperature: the graphed series are the values sent, scaled as the DBC says.
    #[test]
    fn the_graphed_series_follow_the_values_sent() {
        let dbc = icarus_core::dbc::parse(DBC);
        assert!(dbc.skipped.is_empty(), "{:?}", dbc.skipped);
        let mut plots = SignalPlots::default();
        assert!(plots.toggle(pick(0x200, "EngineSpeed")));
        assert!(plots.toggle(pick(0x200, "Throttle")));
        assert!(plots.toggle(pick(0x201, "Temp")));
        let mut a = Analyzer::default();
        let rpm = [800.0, 1200.0, 2500.25, 3000.0, 1500.5, 900.0];
        for (i, r) in rpm.iter().enumerate() {
            let raw = (r * 4.0) as u16;
            let at = i as f64 * 0.25;
            let thr = (i * 10) as u8;
            let mut d = raw.to_le_bytes().to_vec();
            d.extend([thr * 2, 0, 0, 0, 0]);
            a.add(&Frame {
                id: 0x200,
                ext: false,
                data: d,
                at,
            });
            a.add(&Frame {
                id: 0x201,
                ext: false,
                data: vec![(60 + i) as u8, 0],
                at,
            });
            let v = crate::worker::view(&a, at, true, None);
            plots.feed(&dbc, v.at, &v.rows);
            // the same view again adds nothing
            plots.feed(&dbc, v.at, &v.rows);
        }
        let series = |i: usize| -> Vec<f64> { plots.hist[i].iter().map(|x| x.1).collect() };
        assert_eq!(series(0), rpm);
        assert_eq!(series(1), [0.0, 10.0, 20.0, 30.0, 40.0, 50.0]);
        assert_eq!(series(2), [20.0, 21.0, 22.0, 23.0, 24.0, 25.0]);
        let times: Vec<f64> = plots.hist[0].iter().map(|x| x.0).collect();
        assert_eq!(times, [0.0, 0.25, 0.5, 0.75, 1.0, 1.25]);
        // a new watch starts the graphs again
        plots.feed(&dbc, 0.0, &[]);
        let v = crate::worker::view(&a, 0.1, true, None);
        plots.feed(&dbc, v.at, &v.rows);
        assert_eq!(plots.hist[0].len(), 1);
    }

    /// A view that skips one pick's row leaves its series alone, and a new watch clears all the series, not only the
    /// pick whose last time was passed. An extended ID of 0x200 is not the standard one.
    #[test]
    fn a_new_watch_clears_every_series_and_ext_is_told_apart() {
        let dbc = icarus_core::dbc::parse(DBC);
        let mut plots = SignalPlots::default();
        plots.toggle(pick(0x200, "EngineSpeed"));
        plots.toggle(pick(0x201, "Temp"));
        let row = |id: u32, ext: bool, d: &[u8]| (id, 1, 0.0, d.to_vec(), vec![0.0; d.len()], ext);
        let both = [
            row(0x200, false, &[0x20, 0x03, 0, 0, 0, 0, 0, 0]),
            row(0x201, false, &[60, 0]),
        ];
        plots.feed(&dbc, 5.0, &both);
        plots.feed(&dbc, 5.5, &both[..1]);
        assert_eq!((plots.hist[0].len(), plots.hist[1].len()), (2, 1));
        // the same numbers as extended IDs are other messages: nothing taken
        let ext = [row(0x200, true, &[0x20, 0x03, 0, 0, 0, 0, 0, 0])];
        plots.feed(&dbc, 6.0, &ext);
        assert_eq!(plots.hist[0].len(), 2);
        plots.feed(&dbc, 1.0, &both);
        assert_eq!((plots.hist[0].len(), plots.hist[1].len()), (1, 1));
    }

    /// Two rows of the same number, one 11-bit and one 29-bit, are two messages: each pick takes its own row's bytes and
    /// its own DBC message (ICA-251).
    #[test]
    fn same_number_rows_with_different_ext_feed_their_own_picks() {
        let dbc = icarus_core::dbc::parse(
            "VERSION \"\"\n\nBO_ 512 Std: 1 ECU\n SG_ Level : 0|8@1+ (1,0) [0|255] \"\" Vector__XXX\n\nBO_ 2147484160 Wide: 1 ECU\n SG_ Level : 0|8@1+ (10,0) [0|2550] \"\" Vector__XXX\n",
        );
        assert!(dbc.skipped.is_empty(), "{:?}", dbc.skipped);
        let mut plots = SignalPlots::default();
        plots.toggle(pick(0x200, "Level"));
        plots.toggle(Pick {
            ext: true,
            ..pick(0x200, "Level")
        });
        assert_eq!(plots.picks.len(), 2);
        assert!(plots.is_picked(0x200, false, "Level") && plots.is_picked(0x200, true, "Level"));
        let row = |ext: bool, b: u8| (0x200, 1, 0.0, vec![b], vec![0.0], ext);
        plots.feed(&dbc, 1.0, &[row(true, 7), row(false, 3)]);
        let one = |i: usize| -> Vec<f64> { plots.hist[i].iter().map(|x| x.1).collect() };
        assert_eq!(one(0), [3.0]);
        assert_eq!(one(1), [70.0]);
    }
}
