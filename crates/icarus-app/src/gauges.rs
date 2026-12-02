//! Trail gauges (ICA-27): a few standard values as big readouts for driving off-road, each colored when it wants watching
//! (amber) or stopping (red). The values come in the vehicle's units (°C, km/h, V); the bands are written in them too and
//! the page shows them in the units chosen (`logs::shown`).

/// How a reading stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Fine,
    /// Worth watching: getting hot, the battery not charging.
    Watch,
    /// Stop and look: overheating, the voltage too low to keep the modules up.
    Act,
}

/// A gauge: the standard value (OBD-II PID), and its bands (None: no band that way).
pub struct Gauge {
    pub pid: u8,
    pub low_act: Option<f64>,
    pub low_watch: Option<f64>,
    pub high_watch: Option<f64>,
    pub high_act: Option<f64>,
    /// What the colors mean, for the tile's hover text.
    pub about: &'static str,
}

const fn gauge(
    pid: u8,
    low: (Option<f64>, Option<f64>),
    high: (Option<f64>, Option<f64>),
    about: &'static str,
) -> Gauge {
    Gauge {
        pid,
        low_act: low.0,
        low_watch: low.1,
        high_watch: high.0,
        high_act: high.1,
        about,
    }
}

/// The gauges in their order on the page. The bands are general ones for a petrol engine, not this vehicle's own limits.
pub const GAUGES: &[Gauge] = &[
    gauge(0x05, (None, None), (Some(110.0), Some(118.0)), "amber from 110 °C (230 °F), red from 118 °C (245 °F): ease off and let it cool, then check the coolant"),
    gauge(0x5C, (None, None), (Some(125.0), Some(135.0)), "amber from 125 °C (257 °F), red from 135 °C (275 °F): the oil is thinning; slow down"),
    gauge(0x0F, (None, None), (Some(60.0), Some(75.0)), "amber from 60 °C (140 °F), red from 75 °C (167 °F): hot air in, less power, more knock"),
    gauge(0x42, (Some(11.5), Some(12.0)), (Some(15.0), Some(15.5)), "amber under 12.0 V or over 15.0 V, red under 11.5 V or over 15.5 V: not charging, or charging too hard"),
    gauge(0x0C, (None, None), (None, None), "engine speed"),
    gauge(0x0D, (None, None), (None, None), "road speed as the vehicle reads it (corrected for the tires below it, when they are set on the Garage page)"),
    gauge(0x04, (None, None), (None, None), "how hard the engine works, against what it could do"),
    gauge(0x2F, (Some(10.0), Some(20.0)), (None, None), "amber under 20 %, red under 10 %"),
    gauge(0x46, (None, None), (None, None), "outside air"),
    gauge(0x33, (None, None), (None, None), "air pressure outside: lower the higher you are (about 1 kPa, 0.15 psi, less every 100 m or 330 ft)"),
];

/// The gauges this vehicle can feed (`offered`: the PIDs it gives), in the page's order.
pub fn gauge_pids(offered: &[u8]) -> Vec<u8> {
    GAUGES
        .iter()
        .map(|g| g.pid)
        .filter(|p| offered.contains(p))
        .collect()
}

/// How `v` (in the vehicle's units) stands on `pid`'s gauge.
pub fn level(pid: u8, v: f64) -> Level {
    let Some(g) = GAUGES.iter().find(|g| g.pid == pid) else {
        return Level::Fine;
    };
    let below = |b: Option<f64>| b.is_some_and(|b| v < b);
    let above = |b: Option<f64>| b.is_some_and(|b| v >= b);
    if below(g.low_act) || above(g.high_act) {
        Level::Act
    } else if below(g.low_watch) || above(g.high_watch) {
        Level::Watch
    } else {
        Level::Fine
    }
}

/// How long a value stays in its red band before it is said with a desktop notification (ICA-183), in seconds. Long
/// enough to pass over what is red for a moment and nothing to stop for (the voltage dipping while the engine cranks, a
/// coolant reading spiking as a hot engine is started again, one reading out of line), short enough that an engine
/// overheating is said within seconds.
pub const RED_FOR: f64 = 5.0;

/// The longest gap between two readings of a gauge that still counts as its value staying red: a value not read for
/// longer may have been anything meanwhile (ICA-183).
pub const RED_GAP_MOST: f64 = 30.0;

/// Which gauges are red and since when, and which were said (ICA-183). A gauge is said once when its value has stayed
/// red for `RED_FOR`, read red at least twice, every reading since the first red one red as well and none longer after
/// the one before than three times that gauge's usual time between readings (no less than `RED_FOR`, no more than
/// `RED_GAP_MOST`): a recording reads the slower values in turn, seconds apart, and a longer gap than usual leaves the
/// value unknown, so its red time starts again. Said again only after a reading back in its normal band: amber is not
/// enough, so a value going back and forth at the red line says nothing more.
#[derive(Default)]
pub struct RedWatch {
    /// The gauges whose readings are red: since when, and how many red readings.
    since: std::collections::BTreeMap<u8, (f64, u32)>,
    /// When each gauge was last read, and its usual time between readings (an average of the gaps up to
    /// `RED_GAP_MOST`).
    last: std::collections::BTreeMap<u8, f64>,
    every: std::collections::BTreeMap<u8, f64>,
    /// The gauges said and not back in their normal band since.
    said: std::collections::BTreeSet<u8>,
}

impl RedWatch {
    /// `pid` read `v` (the vehicle's units) at `t` (seconds on any clock the caller keeps): true when it is to be said
    /// now.
    pub fn see(&mut self, pid: u8, v: f64, t: f64) -> bool {
        if let Some(before) = self.last.insert(pid, t) {
            let gap = t - before;
            let most = self
                .every
                .get(&pid)
                .map_or(RED_GAP_MOST, |e| (3.0 * e).clamp(RED_FOR, RED_GAP_MOST));
            if gap > most {
                self.since.remove(&pid);
            }
            if gap <= RED_GAP_MOST {
                let e = self.every.entry(pid).or_insert(gap);
                *e = 0.75 * *e + 0.25 * gap;
            }
        }
        match level(pid, v) {
            Level::Fine => {
                self.since.remove(&pid);
                self.said.remove(&pid);
                false
            }
            Level::Watch => {
                self.since.remove(&pid);
                false
            }
            Level::Act => {
                if self.said.contains(&pid) {
                    return false;
                }
                let red = self.since.entry(pid).or_insert((t, 0));
                red.1 += 1;
                if red.1 >= 2 && t - red.0 >= RED_FOR {
                    self.since.remove(&pid);
                    self.said.insert(pid);
                    true
                } else {
                    false
                }
            }
        }
    }

    /// The timing forgotten, what was said kept: the same vehicle read again after a pause (parked, or the adapter
    /// opened again), so a gauge still red is not said again until it has been back in its normal band.
    pub fn restart(&mut self) {
        self.since.clear();
        self.last.clear();
    }

    /// Everything forgotten: another connection.
    pub fn clear(&mut self) {
        *self = RedWatch::default();
    }
}

/// What the notification says of `pid` held red at `v` (the vehicle's units): its title and text, the value in the
/// units chosen in the window's settings.
pub fn red_words(pid: u8, v: f64) -> (String, String) {
    let name = icarus_obd::j1979::pid(pid).map_or("A trail value", |d| d.name);
    let unit = icarus_obd::j1979::pid(pid).map_or("", |d| d.unit);
    let dec = if matches!(pid, 0x42 | 0x33) { 1 } else { 0 };
    let about = GAUGES.iter().find(|g| g.pid == pid).map_or("", |g| g.about);
    (
        format!("{name} in the red"),
        format!(
            "{} for {RED_FOR:.0} s: {about}.",
            crate::logs::pid_value_text(pid, unit, v, dec)
        ),
    )
}

/// The lowest and highest of the readings kept (None when there are none).
pub fn range(h: &std::collections::VecDeque<(f64, f64)>) -> Option<(f64, f64)> {
    h.iter().map(|x| x.1).fold(None, |acc, v| match acc {
        None => Some((v, v)),
        Some((lo, hi)) => Some((lo.min(v), hi.max(v))),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gauges_a_vehicle_feeds_in_the_pages_order() {
        assert_eq!(
            gauge_pids(&[0x0D, 0x05, 0x01, 0x42, 0x0C]),
            [0x05, 0x42, 0x0C, 0x0D]
        );
        assert!(gauge_pids(&[0x01, 0x03]).is_empty());
        // every gauge is a value Icarus decodes
        assert!(GAUGES
            .iter()
            .all(|g| icarus_obd::j1979::pid(g.pid).is_some()));
    }

    #[test]
    fn the_bands() {
        assert_eq!(
            [level(0x05, 90.0), level(0x05, 110.0), level(0x05, 119.0)],
            [Level::Fine, Level::Watch, Level::Act]
        );
        assert_eq!(
            [
                level(0x42, 14.1),
                level(0x42, 11.9),
                level(0x42, 11.0),
                level(0x42, 15.2),
                level(0x42, 16.0)
            ],
            [
                Level::Fine,
                Level::Watch,
                Level::Act,
                Level::Watch,
                Level::Act
            ]
        );
        assert_eq!(
            [level(0x2F, 50.0), level(0x2F, 15.0), level(0x2F, 5.0)],
            [Level::Fine, Level::Watch, Level::Act]
        );
        assert_eq!(level(0x0C, 6500.0), Level::Fine);
        assert_eq!(level(0x99, 1.0), Level::Fine);
    }

    /// ICA-183's done, on a counted clock: coolant red for a moment says nothing; red for `RED_FOR` says it once, and
    /// again not while it stays red or only falls to amber; back in its normal band and red again for as long, a second
    /// time. Each gauge on its own.
    #[test]
    fn a_red_value_is_said_once_it_stays_and_again_after_it_recovers() {
        let mut w = RedWatch::default();
        let mut said = Vec::new();
        let mut feed = |w: &mut RedWatch, pid: u8, series: &[(f64, f64)]| {
            for &(t, v) in series {
                if w.see(pid, v, t) {
                    said.push((pid, t));
                }
            }
        };
        // touches red (120 °C) for 3 s, back to normal: nothing
        feed(
            &mut w,
            0x05,
            &[(0.0, 95.0), (1.0, 120.0), (2.5, 121.0), (4.0, 96.0)],
        );
        // red again, for long enough: once, at 5 s from its first red reading
        feed(
            &mut w,
            0x05,
            &[
                (10.0, 119.0),
                (12.0, 122.0),
                (14.9, 123.0),
                (15.0, 123.0),
                (16.0, 124.0),
                (20.0, 125.0),
            ],
        );
        // amber, then red again for long: not said, as it never came back to its normal band
        feed(
            &mut w,
            0x05,
            &[(21.0, 112.0), (22.0, 119.0), (24.0, 119.0), (28.0, 119.0)],
        );
        // back to normal: said again once red for long enough, its time starting again after the amber reading
        feed(
            &mut w,
            0x05,
            &[
                (30.0, 90.0),
                (31.0, 118.0),
                (34.0, 111.0),
                (35.0, 118.0),
                (38.0, 119.0),
                (40.0, 119.0),
            ],
        );
        // another gauge on its own: the battery under 11.5 V
        feed(&mut w, 0x42, &[(70.0, 11.2), (73.0, 11.1), (75.0, 11.0)]);
        assert_eq!(said, [(0x05, 15.0), (0x05, 40.0), (0x42, 75.0)]);
        // forgotten (another connection): a value red already starts its time again
        w.clear();
        assert!(!w.see(0x05, 125.0, 100.0) && w.see(0x05, 125.0, 105.0));
        // the same vehicle read again (parked, opened again): what was said stays said
        w.restart();
        assert!(!w.see(0x05, 125.0, 200.0) && !w.see(0x05, 125.0, 210.0));
    }

    /// ICA-183 (second review): a recording reads the slower values in turn, about 5.5 s apart: oil red at that spacing
    /// is said at its second red reading; read once red and next 40 s later (longer than three times its usual spacing,
    /// and than `RED_GAP_MOST`), its red time starts again and nothing is said then. One red reading alone says nothing.
    #[test]
    fn red_read_in_turn_is_said_and_red_after_a_long_gap_is_not() {
        let mut w = RedWatch::default();
        let fine = [(0.0, 100.0), (5.5, 101.0), (11.0, 102.0), (16.5, 103.0)];
        for (t, v) in fine {
            assert!(!w.see(0x5C, v, t));
        }
        assert!(!w.see(0x5C, 140.0, 22.0));
        assert!(
            w.see(0x5C, 141.0, 27.5),
            "said at the second red reading, 5.5 s on"
        );
        // intake air read every second, red once, then not read for 40 s
        let mut w = RedWatch::default();
        for k in 0..4 {
            assert!(!w.see(0x0F, 30.0, f64::from(k)));
        }
        assert!(!w.see(0x0F, 80.0, 4.0));
        assert!(
            !w.see(0x0F, 80.0, 44.0),
            "40 s unread: its red time starts again"
        );
        assert!(!w.see(0x0F, 80.0, 45.0));
        assert!(w.see(0x0F, 80.0, 49.0));
        // nothing known of its spacing: two red readings 40 s apart are no stretch of red either
        let mut w = RedWatch::default();
        assert!(!w.see(0x05, 125.0, 0.0) && !w.see(0x05, 125.0, 40.0));
    }

    #[test]
    fn the_red_words_name_the_value_and_its_band() {
        let (title, text) = red_words(0x05, 120.0);
        assert_eq!(title, "Coolant temperature in the red");
        assert!(text.contains("for 5 s: amber from 110 °C"), "{text}");
    }

    #[test]
    fn lowest_and_highest() {
        let h: std::collections::VecDeque<(f64, f64)> =
            [(0.0, 13.9), (1.0, 14.4), (2.0, 12.1)].into();
        assert_eq!(range(&h), Some((12.1, 14.4)));
        assert_eq!(range(&Default::default()), None);
    }
}
