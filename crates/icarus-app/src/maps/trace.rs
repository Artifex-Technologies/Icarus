//! ICA-145: a live trace on the map in use. While the window is connected and reading live values, the cell the engine
//! is operating in on the table shown gets a cursor, and the few cells it was in before it a fading trail. The axes'
//! values are the live readings whose unit is the axis's (engine speed for an rpm axis, engine load for a percent
//! axis...), worked out by `cell` on the table's own numbers; the nearest breakpoint is the cell. Read-only: nothing is
//! sent to a vehicle from here (the readings are the Live data page's, kept by the window), and nothing is written.
//! The idea is the live tracing of tuning suites and RomRaider's overlay log; no code is taken from them.

use icarus_core::table::{Ends, Map};
use icarus_obd::drivelog::preview::norm_unit;
use std::collections::{HashMap, VecDeque};

/// How many earlier cells the trail keeps.
pub(crate) const TRAIL: usize = 6;

/// The live readings the page was given, by PID, in the vehicle's units (rpm, %, km/h, kPa, °C).
pub(crate) type Readings = HashMap<u8, f64>;

/// The PIDs the trace reads: what the window keeps for the Maps page.
pub(crate) const PIDS: [u8; 5] = [0x0C, 0x04, 0x0D, 0x0B, 0x05];

/// A live value an axis can follow: its PID, its name, and how its reading becomes the axis's unit.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Source {
    pub(crate) pid: u8,
    pub(crate) name: &'static str,
    convert: fn(f64) -> f64,
}

fn same(v: f64) -> f64 {
    v
}

/// The live value that follows an axis in `unit` (as the definition gives it), or None when there is none for it.
pub(crate) fn source_for(unit: &str) -> Option<Source> {
    let s = |pid, name, convert: fn(f64) -> f64| Some(Source { pid, name, convert });
    match norm_unit(unit).as_str() {
        "rpm" => s(0x0C, "engine speed", same),
        "%" => s(0x04, "engine load", same),
        "km/h" => s(0x0D, "road speed", same),
        "mph" => s(0x0D, "road speed", |v| v * 0.621_371),
        "kpa" => s(0x0B, "intake manifold pressure", same),
        "c" => s(0x05, "coolant temperature", same),
        "f" => s(0x05, "coolant temperature", |v| v * 9.0 / 5.0 + 32.0),
        _ => None,
    }
}

impl Source {
    /// The reading, in the axis's unit.
    pub(crate) fn value(&self, readings: &Readings) -> Option<f64> {
        readings.get(&self.pid).map(|v| (self.convert)(*v))
    }
}

/// The cell (row, column) the point (`x` across, `y` down) is nearest to on `map`. A side with one breakpoint takes no
/// value; a side with more needs its value, else there is no cell.
pub(crate) fn cell(
    map: &Map,
    x: Option<f64>,
    y: Option<f64>,
    ends: Ends,
) -> Option<(usize, usize)> {
    let at = |v: Option<f64>, n: usize| if n == 1 { Some(0.0) } else { v };
    let (x, y) = (at(x, map.x().len())?, at(y, map.y().len())?);
    Some(map.in_use(x, y, ends)?.nearest())
}

/// The cursor and trail for the table shown.
#[derive(Debug, Default)]
pub(crate) struct Trace {
    /// What the trail is of (the table shown): another table starts a new trail.
    key: Option<usize>,
    /// The cells before the cursor, oldest first.
    trail: VecDeque<(usize, usize)>,
    /// The cursor.
    now: Option<(usize, usize)>,
}

impl Trace {
    /// Takes the cell in use now for the table `key`; the cell left becomes the trail's newest.
    pub(crate) fn follow(&mut self, key: usize, now: Option<(usize, usize)>) {
        if self.key != Some(key) {
            *self = Trace {
                key: Some(key),
                ..Trace::default()
            };
        }
        match now {
            Some(n) if Some(n) != self.now => {
                if let Some(old) = self.now {
                    self.trail.retain(|c| *c != old);
                    self.trail.push_back(old);
                    while self.trail.len() > TRAIL {
                        self.trail.pop_front();
                    }
                }
                // the cursor's cell is not also on the trail
                self.trail.retain(|c| *c != n);
                self.now = Some(n);
            }
            // no reading: the cursor is gone, the trail stays
            None => self.now = None,
            _ => {}
        }
    }

    pub(crate) fn now(&self) -> Option<(usize, usize)> {
        self.now
    }

    /// How old a trail cell is: 0 the newest; None when it is not on the trail.
    pub(crate) fn age(&self, at: (usize, usize)) -> Option<usize> {
        let i = self.trail.iter().position(|c| *c == at)?;
        Some(self.trail.len() - 1 - i)
    }

    /// Starts over (the trace is switched off).
    pub(crate) fn clear(&mut self) {
        *self = Trace::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use icarus_core::table::Breakpoints;

    /// A 3 x 4 map: engine speed across (1,000 to 4,000 rpm), load down (20, 40, 60 %).
    fn map() -> Map {
        let x = Breakpoints::new(vec![1000.0, 2000.0, 3000.0, 4000.0]).unwrap();
        let y = Breakpoints::new(vec![20.0, 40.0, 60.0]).unwrap();
        Map::new(x, y, vec![vec![0.0; 4]; 3]).unwrap()
    }

    #[test]
    fn the_cell_is_the_nearest_breakpoint_and_the_ends_hold() {
        let m = map();
        let c = |x, y| cell(&m, x, y, Ends::Clamp);
        assert_eq!(c(Some(1000.0), Some(20.0)), Some((0, 0)));
        assert_eq!(c(Some(2400.0), Some(41.0)), Some((1, 1)));
        assert_eq!(c(Some(2600.0), Some(55.0)), Some((2, 2)));
        // past the ends: the end cell
        assert_eq!(c(Some(9000.0), Some(0.0)), Some((0, 3)));
        // a side with more than one breakpoint needs its value
        assert_eq!(c(None, Some(20.0)), None);
        assert_eq!(c(Some(f64::NAN), Some(20.0)), None);
    }

    #[test]
    fn a_curve_needs_only_its_one_axis() {
        let x = Breakpoints::new(vec![1000.0, 2000.0]).unwrap();
        let m = Map::curve(x, vec![1.0, 2.0]).unwrap();
        assert_eq!(cell(&m, Some(1900.0), None, Ends::Clamp), Some((0, 1)));
    }

    #[test]
    fn an_axis_follows_the_live_value_of_its_unit() {
        assert_eq!(source_for("rpm").unwrap().pid, 0x0C);
        assert_eq!(source_for("RPM").unwrap().pid, 0x0C);
        assert_eq!(source_for("%").unwrap().pid, 0x04);
        assert!(source_for("deg").is_none());
        assert!(source_for("").is_none());
        let r: Readings = [(0x0D, 100.0), (0x05, 100.0)].into();
        let mph = source_for("mph").unwrap().value(&r).unwrap();
        assert!((mph - 62.1371).abs() < 1e-3, "{mph}");
        assert_eq!(source_for("km/h").unwrap().value(&r), Some(100.0));
        assert_eq!(source_for("f").unwrap().value(&r), Some(212.0));
        assert_eq!(source_for("rpm").unwrap().value(&r), None, "no reading");
    }

    #[test]
    fn the_trail_keeps_the_last_cells_the_cursor_left() {
        let mut t = Trace::default();
        for c in 0..9 {
            t.follow(1, Some((0, c)));
        }
        assert_eq!(t.now(), Some((0, 8)));
        // the six before it, the nearest the newest
        assert_eq!(t.age((0, 7)), Some(0));
        assert_eq!(t.age((0, 2)), Some(5));
        assert_eq!(t.age((0, 1)), None);
        // staying put adds nothing; going back takes the cell off the trail
        t.follow(1, Some((0, 8)));
        assert_eq!(t.age((0, 7)), Some(0));
        t.follow(1, Some((0, 7)));
        assert_eq!(t.now(), Some((0, 7)));
        assert_eq!(t.age((0, 7)), None);
        assert_eq!(t.age((0, 8)), Some(0));
        // no reading: no cursor; another table: a new trail
        t.follow(1, None);
        assert_eq!(t.now(), None);
        t.follow(2, Some((1, 1)));
        assert_eq!(t.age((0, 8)), None);
    }

    /// ICA-145's acceptance: the simulated vehicle revved up and down, read as the window reads it; the traced cell is
    /// the one nearest its engine speed and load at every reading, and it moves with the engine speed.
    #[test]
    fn the_traced_cell_follows_the_simulated_vehicles_rpm_and_load() {
        use icarus_obd::elm::Elm;
        let mut elm = Elm::connect(Box::new(icarus_obd::sim::SimCar::new().revving())).unwrap();
        let m = map();
        let (xs, ys) = (source_for("rpm").unwrap(), source_for("%").unwrap());
        let mut trace = Trace::default();
        let mut columns = std::collections::BTreeSet::new();
        for _ in 0..400 {
            let mut readings = Readings::new();
            for pid in [0x0C, 0x04] {
                let v = icarus_obd::j1979::read(&mut elm, pid).unwrap();
                readings.insert(pid, v[0].value);
            }
            let (rpm, load) = (readings[&0x0C], readings[&0x04]);
            let got = cell(&m, xs.value(&readings), ys.value(&readings), Ends::Clamp);
            // worked out apart from the map: the nearest of the breakpoints, the ends holding
            let near = |bp: &[f64], v: f64| {
                (0..bp.len())
                    .min_by(|a, b| (bp[*a] - v).abs().total_cmp(&(bp[*b] - v).abs()))
                    .unwrap()
            };
            let want = (
                near(&[20.0, 40.0, 60.0], load),
                near(&[1000.0, 2000.0, 3000.0, 4000.0], rpm),
            );
            assert_eq!(got, Some(want), "rpm {rpm}, load {load}");
            trace.follow(1, got);
            assert_eq!(trace.now(), Some(want));
            columns.insert(want.1);
        }
        assert!(
            columns.len() >= 3,
            "the cursor moved across the columns with the engine speed: {columns:?}"
        );
    }
}
