//! A cranking test (ICA-182): how far the battery's voltage falls while the starter turns the engine.
//!
//! With the engine seen off for `OFF_FOR` (engine speed under `drive::RUNNING_RPM`, or no answer: the key off), the
//! resting voltage is the median of the readings taken meanwhile. Then the person starts the engine, and Icarus reads
//! only the voltage (`Link::voltage`: an ELM327's ATRV, a J2534 device's READ_VBATT), as fast as the adapter answers,
//! until the voltage reaches the charging level for the battery (`charging::charging_level`, twice in a row: the engine
//! started) or `Setup::timeout` passes. Icarus sends nothing to start the engine, and nothing but voltage reads during
//! the test.
//!
//! The lowest reading is judged against the battery maker's lowest cranking voltage when it is given, else against two
//! rules of thumb for a 12 V battery near 70 °F: under 9.6 V weak, 10 V or more healthy, between them borderline. A
//! starter draws hundreds of amps, so even a strong battery dips more than `SHALLOW` under it: a smaller dip with the
//! engine started means the reads missed the bottom (the adapter answers too slowly), and the result says "not
//! caught" rather than healthy; so does a dip read at fewer than `MIN_RATE` reads a second (the rate through the dip,
//! from the first read under resting to the start), or one with a read unanswered in it (an adapter browning out under
//! the starter's load, itself a sign of a deep dip), unless it is weak anyway.
//! The engine counts as started only on two readings in a row at the charging level and `CLEARLY_ABOVE` resting. The
//! sample rate is said with every result. A resting voltage at the charging level with the key on (the engine computer
//! answering, under 400 rpm) is the battery's surface charge: the test asks to wait, or to switch the headlights on
//! for a minute.
//!
//! A result is kept in the vehicle's folder (`FILE`, beside its other histories), under the per-vehicle rules: a real,
//! storable VIN only (`garage::storable`), never for the simulated vehicle or a replayed capture (`Link::stand_in`),
//! never in a guest session; written whole under the folder's lock.

use crate::charging::{self, Battery};
use crate::elm::ObdError;
use crate::j1979;
use crate::link::{Link, StandIn};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long the engine must be seen off before the test starts, seconds.
pub const OFF_FOR: f64 = 2.0;
/// How long the test waits for a start, seconds, unless told otherwise.
pub const TIMEOUT: f64 = 30.0;
/// The rules of thumb without the battery maker's figure: under this while cranking, weak.
pub const WEAK_UNDER: f64 = 9.6;
/// And at or over this, healthy.
pub const HEALTHY_FROM: f64 = 10.0;
/// A dip smaller than this (volts under resting) with the engine started was not caught: the reads missed the bottom.
pub const SHALLOW: f64 = 1.0;
/// How far above resting a reading must be, besides at the charging level, for the engine to count as started: more
/// than ATRV's 0.1 V step, so a resting reading near the level is not taken for a start.
pub const CLEARLY_ABOVE: f64 = 0.2;
/// The fewest reads a second that can judge a start healthy or borderline: a starter's dip lasts about a second, and
/// fewer reads can miss its bottom. A weak reading is weak at any rate (the bottom was at least that low).
pub const MIN_RATE: f64 = 4.0;
/// The least time between two voltage reads, so a stand-in that answers at once does not spin: 200 reads a second at
/// most, far more than any adapter answers.
pub const MIN_GAP: Duration = Duration::from_millis(5);
/// Between two looks at the engine while it is seen off.
const LOOK_GAP: Duration = Duration::from_millis(100);

/// The history file in the vehicle's folder.
pub const FILE: &str = "cranking.toml";

const HEAD: &str = "# Icarus: this vehicle's cranking tests (icarus obd charging --crank, or the Battery and charging card):\n\
# the resting voltage, the lowest reading while cranking, the drop, how many reads a second the adapter gave, and the\n\
# verdict. Keys of your own are kept when Icarus saves, comments other than these lines are not. On this computer only.\n";

/// What the test is judged by.
#[derive(Clone, Debug, PartialEq)]
pub struct Setup {
    pub battery: Battery,
    /// The battery maker's lowest voltage while cranking, when known: it comes before the rules of thumb.
    pub maker_min: Option<f64>,
    /// Seconds to wait for a start.
    pub timeout: f64,
}

impl Setup {
    pub fn new(battery: Battery) -> Setup {
        Setup {
            battery,
            maker_min: None,
            timeout: TIMEOUT,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Healthy,
    Borderline,
    Weak,
    /// The engine started but the dip was too shallow to have been seen whole: nothing said of the battery.
    NotCaught,
    /// No start came before the timeout (no dip, no charging voltage): nothing judged.
    NoStart,
}

impl Verdict {
    pub fn word(self) -> &'static str {
        match self {
            Verdict::Healthy => "healthy",
            Verdict::Borderline => "borderline",
            Verdict::Weak => "weak",
            Verdict::NotCaught => "not caught",
            Verdict::NoStart => "no start",
        }
    }
}

/// A cranking test's result.
#[derive(Clone, Debug, PartialEq)]
pub struct Crank {
    /// The median of the readings with the engine seen off.
    pub resting: f64,
    /// The lowest reading during the test, and how far under resting it is.
    pub lowest: Option<f64>,
    pub drop: Option<f64>,
    /// Voltage reads that answered during the test, those that did not, and over how long (seconds).
    pub samples: usize,
    pub missed: usize,
    pub seconds: f64,
    /// Reads a second through the dip (from the first read under resting to the start), what a verdict rests on; None
    /// when no dip was judged.
    pub dip: Option<f64>,
    /// The voltage reached the charging level: the engine started.
    pub started: bool,
    pub verdict: Verdict,
    /// What it means, in words, with the rule it was judged by and the sample rate.
    pub words: String,
    pub setup: Setup,
}

impl Crank {
    /// Reads a second during the test.
    pub fn per_second(&self) -> f64 {
        if self.seconds > 0.0 {
            self.samples as f64 / self.seconds
        } else {
            0.0
        }
    }

    /// One line of numbers: resting, lowest, drop, the rate.
    pub fn numbers(&self) -> String {
        let v = |x: Option<f64>| x.map(|x| format!("{x:.2} V")).unwrap_or_else(|| "-".into());
        format!(
            "resting {:.2} V, lowest {}, drop {}; {} reads in {:.1} s ({:.1} a second{}){}",
            self.resting,
            v(self.lowest),
            v(self.drop),
            self.samples,
            self.seconds,
            self.per_second(),
            self.dip
                .map(|d| format!(", {d:.1} through the dip"))
                .unwrap_or_default(),
            if self.missed > 0 {
                format!(", {} unanswered", self.missed)
            } else {
                String::new()
            }
        )
    }
}

/// The median of `v` (not empty).
fn median(v: &[f64]) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    let n = s.len();
    if n % 2 == 1 {
        s[n / 2]
    } else {
        (s[n / 2 - 1] + s[n / 2]) / 2.0
    }
}

/// Judges a test: `resting` before it, `readings` during it (None: the adapter gave none that time) over `seconds`,
/// and whether the voltage reached the charging level (`started`).
pub fn judge(resting: f64, readings: &[(f64, Option<f64>)], started: bool, setup: &Setup) -> Crank {
    let seconds = readings.last().map_or(0.0, |r| r.0);
    let got: Vec<f64> = readings.iter().filter_map(|r| r.1).collect();
    let lowest = got.iter().copied().reduce(f64::min);
    let drop = lowest.map(|l| resting - l);
    let dipped = drop.is_some_and(|d| d >= SHALLOW);
    let mut c = Crank {
        resting,
        lowest,
        drop,
        samples: got.len(),
        missed: readings.len() - got.len(),
        seconds,
        dip: None,
        started,
        verdict: Verdict::NoStart,
        words: String::new(),
        setup: setup.clone(),
    };
    let rate = format!(
        "{} reads in {:.1} s, {:.1} a second",
        c.samples,
        seconds,
        c.per_second()
    );
    let source = "Read by the adapter at the OBD port (ATRV, or a J2534 device's battery reading): an adapter's own \
                  reading can be off (a clone's by about 1.5 V), so the drop says more than the number.";
    let (Some(low), Some(drop)) = (lowest, drop) else {
        c.words = format!(
            "No start: the adapter gave no voltage during the test ({rate}), so nothing is judged."
        );
        return c;
    };
    if !dipped && !started {
        c.words = format!(
            "No start came within {:.0} s (the voltage never dipped {SHALLOW:.1} V under resting, nor reached the \
             charging level): nothing judged. Run it again and start the engine once it says to.",
            setup.timeout
        );
        return c;
    }
    if !dipped {
        c.verdict = Verdict::NotCaught;
        c.words = format!(
            "Not caught: the engine started, but the lowest reading ({low:.2} V) is only {drop:.2} V under resting \
             ({resting:.2} V). A starter pulls any battery down more than {SHALLOW:.1} V, so the adapter ({rate}) was \
             too slow to see the bottom of the dip: this says nothing about the battery either way. A faster adapter \
             (an OBDLink or a J2534 cable) or a multimeter with a minimum hold sees it."
        );
        return c;
    }
    let (verdict, rule) = match setup.maker_min {
        Some(m) => (
            if low < m {
                Verdict::Weak
            } else {
                Verdict::Healthy
            },
            format!("judged against the battery maker's lowest cranking voltage, {m:.1} V"),
        ),
        None => (
            if low < WEAK_UNDER {
                Verdict::Weak
            } else if low < HEALTHY_FROM {
                Verdict::Borderline
            } else {
                Verdict::Healthy
            },
            format!(
                "judged by rules of thumb for a 12 V battery near 70 °F (under {WEAK_UNDER} V weak, \
                 {HEALTHY_FROM:.1} V or more healthy; a cold engine and cold battery pull lower, and the battery \
                 maker's figure comes first when known)"
            ),
        ),
    };
    // the dip: from the first read under resting (or unanswered) to the start, or to the end without one
    let start_from = charging::charging_level(setup.battery).max(resting + CLEARLY_ABOVE);
    let high = |i: usize| {
        readings
            .get(i)
            .and_then(|r| r.1)
            .is_some_and(|v| v >= start_from)
    };
    let end = (0..readings.len())
        .find(|&i| high(i) && high(i + 1))
        .unwrap_or(readings.len());
    // the dip begins at the first low reading, with the unanswered reads just before it; a read unanswered counts only
    // when the next reading that answered is still low (one followed by a reading at resting is no brown-out)
    let is_low = |v: f64| v < resting - CLEARLY_ABOVE;
    let begin = match readings[..end].iter().position(|r| r.1.is_some_and(is_low)) {
        Some(mut b) => {
            while b > 0 && readings[b - 1].1.is_none() {
                b -= 1;
            }
            b
        }
        None => end,
    };
    let dip = &readings[begin..end];
    let unanswered = (begin..end)
        .filter(|&i| {
            readings[i].1.is_none()
                && readings[i + 1..]
                    .iter()
                    .find_map(|r| r.1)
                    .is_none_or(is_low)
        })
        .count();
    let lasted = readings.get(end).or(readings.last()).map_or(0.0, |r| r.0)
        - readings.get(begin).map_or(0.0, |r| r.0);
    let dip_rate = if lasted > 0.0 {
        (dip.len() - unanswered) as f64 / lasted
    } else {
        c.per_second()
    };
    c.dip = Some(dip_rate);
    // a weak reading is weak whatever else happened (the bottom was at least that low)
    if verdict != Verdict::Weak && unanswered > 0 {
        c.verdict = Verdict::NotCaught;
        c.words = format!(
            "Not caught: the adapter stopped answering while cranking ({unanswered} read{} unanswered between the \
             dip's start and the engine's), so the bottom of the dip went unseen; the lowest reading seen was \
             {low:.2} V. An adapter that browns out under the starter's load itself suggests the voltage fell low: \
             have the battery load-tested, or watch it with a multimeter with a minimum hold ({rate}).",
            if unanswered == 1 { "" } else { "s" }
        );
        return c;
    }
    if verdict != Verdict::Weak && dip_rate < MIN_RATE {
        c.verdict = Verdict::NotCaught;
        c.words = format!(
            "Too slow to judge: the voltage fell to {low:.2} V, {drop:.2} V under resting ({resting:.2} V), but the \
             adapter read only {dip_rate:.1} times a second through the dip ({rate}; at least {MIN_RATE:.0} are \
             needed), so its bottom may have been missed: this does not say the battery is healthy. A faster adapter \
             (an OBDLink or a J2534 cable) or a multimeter with a minimum hold sees it."
        );
        return c;
    }
    c.verdict = verdict;
    let what = match verdict {
        Verdict::Weak => "Weak",
        Verdict::Borderline => "Borderline",
        _ => "Healthy",
    };
    let advice = match verdict {
        Verdict::Weak => {
            " Have the battery load-tested (and its terminals and the ground strap checked) before it leaves you stranded."
        }
        Verdict::Borderline => " Worth watching: test it again, and load-test it before winter.",
        _ => "",
    };
    let no_charge = if started {
        String::new()
    } else {
        format!(
            " The voltage did not reach the charging level ({:.1} V for {}) within {:.0} s: the engine may not have \
             started, or the alternator is not charging.",
            charging::charging_level(setup.battery),
            setup.battery.name(),
            setup.timeout
        )
    };
    c.words = format!(
        "{what}: the voltage fell to {low:.2} V while cranking, {drop:.2} V under its resting {resting:.2} V ({rule}; \
         {rate}).{advice}{no_charge} {source}"
    );
    c
}

/// Engine speed now, when the engine computer answers. None for no answer: NO DATA, UNABLE TO CONNECT, or a CAN error
/// (the key off: nothing on the bus acknowledges the request).
fn rpm(link: &mut dyn Link) -> Result<Option<f64>, ObdError> {
    match j1979::read(link, 0x0C) {
        Ok(r) => Ok(r
            .iter()
            .find(|x| x.from == "7E8")
            .or(r.first())
            .map(|x| x.value)),
        Err(ObdError::NoData | ObdError::NoConnection(_)) => Ok(None),
        Err(ObdError::Adapter(m)) if m.contains("CAN ERROR") => Ok(None),
        Err(e) => Err(e),
    }
}

/// The test on `link`: the engine seen off for `OFF_FOR` (engine speed and the voltage read in turn, `wait` between
/// looks), the resting voltage, then `say` tells the person to start the engine and only the voltage is read until the
/// engine started or `setup.timeout` passed. `clock` gives seconds from anywhere (a test's counts); `wait` pauses
/// (`MIN_GAP` between voltage reads at least). Refused, with nothing more sent, when the engine runs or the adapter gives
/// no voltage.
pub fn run(
    link: &mut dyn Link,
    setup: &Setup,
    clock: &mut dyn FnMut() -> f64,
    wait: &mut dyn FnMut(Duration),
    say: &mut dyn FnMut(&str),
) -> Result<Crank, String> {
    let level = charging::charging_level(setup.battery);
    let mut resting = Vec::new();
    // the engine computer answered (the key on): a high reading then is the battery's surface charge or a charger
    let mut key_on = false;
    let from = clock();
    loop {
        if let Some(r) = rpm(link).map_err(|e| e.to_string())? {
            key_on = true;
            if r >= crate::drive::RUNNING_RPM {
                return Err(format!(
                    "the engine is running ({r:.0} rpm): turn it off, then start the test"
                ));
            }
        }
        match link.voltage() {
            Some(v) => resting.push(v),
            None if resting.is_empty() => {
                return Err(
                    "the adapter gives no voltage reading (ATRV, or a J2534 device's battery reading): the test \
                     needs one"
                        .into(),
                )
            }
            None => {}
        }
        if clock() - from >= OFF_FOR {
            break;
        }
        wait(LOOK_GAP);
    }
    let rest = median(&resting);
    if rest >= level && key_on {
        return Err(format!(
            "the voltage is at the charging level ({rest:.2} V, {level:.1} V or more for {}) with the engine off \
             (under 400 rpm): the battery's surface charge after a drive, or a charger. Wait a while, or switch the \
             headlights on for a minute to take the surface charge off (a charger off), then start the test",
            setup.battery.name()
        ));
    }
    if rest >= level {
        return Err(format!(
            "the voltage is at the charging level ({rest:.2} V, {level:.1} V or more for {}): the engine looks to be \
             running, or a charger is on. Turn the engine off (a charger off too), then start the test",
            setup.battery.name()
        ));
    }
    say(&format!(
        "Resting at {rest:.2} V with the engine off. Start the engine now (within {:.0} s): Icarus reads only the \
         voltage until it starts.",
        setup.timeout
    ));
    let mut readings = Vec::new();
    let mut high = 0;
    // started: two readings in a row at the charging level and clearly above resting (beyond ATRV's 0.1 V step)
    let started_from = level.max(rest + CLEARLY_ABOVE);
    let start = clock();
    let started = loop {
        let v = link.voltage();
        let at = clock();
        readings.push((at - start, v));
        high = if v.is_some_and(|v| v >= started_from) {
            high + 1
        } else {
            0
        };
        if high >= 2 {
            break true;
        }
        if at - start >= setup.timeout {
            break false;
        }
        wait(MIN_GAP);
    };
    Ok(judge(rest, &readings, started, setup))
}

/// One test as the history keeps it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// "YYYY-MM-DD HH:MM:SS", local time.
    pub when: String,
    pub verdict: String,
    pub resting: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lowest: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drop: Option<f64>,
    pub per_second: f64,
    pub samples: usize,
    pub started: bool,
    pub battery: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maker_min: Option<f64>,
    #[serde(flatten)]
    pub extra: toml::Table,
}

impl Entry {
    fn of(c: &Crank, when: &str) -> Entry {
        let r2 = |x: f64| (x * 100.0).round() / 100.0;
        Entry {
            when: when.to_string(),
            verdict: c.verdict.word().to_string(),
            resting: r2(c.resting),
            lowest: c.lowest.map(r2),
            drop: c.drop.map(r2),
            per_second: (c.per_second() * 10.0).round() / 10.0,
            samples: c.samples,
            started: c.started,
            battery: c.setup.battery.name().to_string(),
            maker_min: c.setup.maker_min,
            extra: toml::Table::new(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct History {
    #[serde(default, rename = "test")]
    pub tests: Vec<Entry>,
    #[serde(flatten)]
    pub extra: toml::Table,
}

/// The history in `dir` (none when there is no file); a file that does not read is an error, never taken for empty.
pub fn load(dir: &Path) -> Result<History, String> {
    let p = dir.join(FILE);
    match std::fs::read_to_string(&p) {
        Ok(t) => toml::from_str(&t).map_err(|e| format!("{}: {e}", p.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(History::default()),
        Err(e) => Err(format!("{}: {e}", p.display())),
    }
}

/// Adds `c`, tested at `when`, to the history in the vehicle folder `dir`: the folder locked (flock) from reading the
/// file to writing it, the file written whole or not at all; a file that does not read is refused, never replaced.
pub fn keep_in(dir: &Path, c: &Crank, when: &str) -> Result<PathBuf, String> {
    use std::os::unix::io::AsRawFd;
    crate::guest::writes("the cranking history")?;
    if c.verdict == Verdict::NoStart {
        return Err("no start came, so there is nothing to keep".into());
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let held = std::fs::File::open(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    if unsafe { libc::flock(held.as_raw_fd(), libc::LOCK_EX) } != 0 {
        return Err(format!(
            "{}: {}",
            dir.display(),
            std::io::Error::last_os_error()
        ));
    }
    let mut h = load(dir)?;
    h.tests.push(Entry::of(c, when));
    let body = toml::to_string(&h).map_err(|e| e.to_string())?;
    let path = dir.join(FILE);
    crate::vehicles::write_replacing(&path, &format!("{HEAD}\n{body}"))?;
    drop(held);
    Ok(path)
}

/// Keeps `c` in the history of the vehicle with this VIN (its garage folder, made if needed), now; or why it is not
/// kept: a guest session, a stand-in (the simulated vehicle, a replayed capture), no VIN, or one that names no
/// vehicle (blank, not a VIN, the simulated vehicle's).
pub fn keep(vin: Option<&str>, stand_in: Option<StandIn>, c: &Crank) -> Result<PathBuf, String> {
    crate::guest::writes("the cranking history")?;
    if let Some(s) = stand_in {
        return Err(format!(
            "this is {}, not a vehicle: nothing is kept",
            s.words()
        ));
    }
    let vin = vin
        .map(str::trim)
        .ok_or("the VIN could not be read, so the test was not kept (it could be any vehicle's)")?;
    if crate::garage::no_vehicle(vin) {
        return Err(
            "this VIN names no vehicle (blank, not a VIN, or the simulated vehicle's): nothing is kept".into(),
        );
    }
    let dir = crate::garage::ensure(vin)
        .map_err(|e| format!("the vehicle's folder could not be made: {e}"))?;
    keep_in(&dir, c, &crate::fuel::now(true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::{Answer, Protocol};
    use std::cell::Cell;
    use std::rc::Rc;

    /// A stand-in adapter: engine speed from `rpm`, the voltage from a scripted series (its last value held), each read
    /// moving a counted clock on by `pace` seconds; every request kept, and when it came (before or after the first
    /// voltage read of the test).
    struct Scripted {
        rpm: Option<f64>,
        volts: Vec<Option<f64>>,
        at: usize,
        pace: f64,
        clock: Rc<Cell<f64>>,
        requests: Vec<Vec<u8>>,
        /// Requests sent since the test's own reads began (`testing` set by the test once `say` is called).
        testing: Rc<Cell<bool>>,
        during: usize,
        /// With no engine speed: what the adapter says (NO DATA unless set: a key off's CAN ERROR or UNABLE TO CONNECT).
        off: Option<ObdError>,
    }

    impl Scripted {
        fn new(rpm: Option<f64>, volts: &[Option<f64>], pace: f64) -> Scripted {
            Scripted {
                rpm,
                volts: volts.to_vec(),
                at: 0,
                pace,
                clock: Rc::new(Cell::new(0.0)),
                requests: Vec::new(),
                testing: Rc::new(Cell::new(false)),
                during: 0,
                off: None,
            }
        }
    }

    impl Link for Scripted {
        fn request(&mut self, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
            self.requests.push(data.to_vec());
            if self.testing.get() {
                self.during += 1;
            }
            self.clock.set(self.clock.get() + self.pace);
            match (data, self.rpm) {
                ([0x01, 0x0C], Some(r)) => {
                    let raw = (r * 4.0) as u16;
                    Ok(vec![Answer {
                        from: "7E8".into(),
                        data: vec![0x41, 0x0C, (raw >> 8) as u8, raw as u8],
                    }])
                }
                _ => Err(match &self.off {
                    Some(ObdError::Adapter(m)) => ObdError::Adapter(m.clone()),
                    Some(ObdError::NoConnection(m)) => ObdError::NoConnection(m.clone()),
                    _ => ObdError::NoData,
                }),
            }
        }
        fn request_to(&mut self, _: u32, _: u32, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
            self.request(data)
        }
        fn protocol(&self) -> Protocol {
            Protocol::Can11At500
        }
        fn adapter(&self) -> String {
            "scripted".into()
        }
        fn voltage(&mut self) -> Option<f64> {
            self.clock.set(self.clock.get() + self.pace);
            let v = self.volts[self.at.min(self.volts.len() - 1)];
            self.at += 1;
            v
        }
    }

    /// The test on a scripted adapter: the clock moves only by the adapter's reads and the waits asked for.
    fn crank(link: &mut Scripted, setup: &Setup) -> (Result<Crank, String>, Vec<String>) {
        let clock = link.clock.clone();
        let testing = link.testing.clone();
        let mut said = Vec::new();
        let r = run(
            link,
            setup,
            &mut || clock.get(),
            &mut |d| clock.set(clock.get() + d.as_secs_f64()),
            &mut |l| {
                testing.set(true);
                said.push(l.to_string());
            },
        );
        (r, said)
    }

    /// Resting at 12.6 V for the off check (2 s at 0.1 s a look and 0.05 s a read: about 11 reads), then `during`.
    fn series(during: &[f64]) -> Vec<Option<f64>> {
        let mut v = vec![Some(12.6); 11];
        v.extend(during.iter().map(|x| Some(*x)));
        v
    }

    /// ICA-182's acceptance: a healthy start, read at 20 a second, dips to 10.4 V and comes up to charging; judged
    /// healthy by the rules of thumb, with the rate said, and nothing but voltage reads during the test.
    #[test]
    fn a_healthy_start() {
        let mut link = Scripted::new(
            Some(0.0),
            &series(&[12.5, 10.4, 10.6, 10.9, 11.6, 12.2, 13.9, 14.1, 14.2]),
            0.05,
        );
        let (r, said) = crank(&mut link, &Setup::new(Battery::Agm));
        let c = r.unwrap();
        assert!(said[0].contains("Start the engine now"), "{said:?}");
        assert_eq!(c.verdict, Verdict::Healthy, "{}", c.words);
        assert!(c.started && (c.resting - 12.6).abs() < 1e-9);
        assert!((c.lowest.unwrap() - 10.4).abs() < 1e-9);
        assert!((c.drop.unwrap() - 2.2).abs() < 1e-9);
        assert!(
            c.words.contains("rules of thumb") && c.words.contains("a second"),
            "{}",
            c.words
        );
        assert!(c.per_second() > 10.0, "{}", c.numbers());
        assert_eq!(link.during, 0, "only voltage reads during the test");
        assert!(
            link.requests.iter().all(|r| r == &[0x01, 0x0C]),
            "{:?}",
            link.requests
        );
    }

    /// A weak start: the voltage falls under 9.6 V; and, with the battery maker's figure given, that figure decides.
    #[test]
    fn a_weak_start() {
        let during = [12.4, 9.1, 9.3, 9.8, 11.0, 13.6, 13.8];
        let mut link = Scripted::new(Some(0.0), &series(&during), 0.05);
        let c = crank(&mut link, &Setup::new(Battery::Flooded)).0.unwrap();
        assert_eq!(c.verdict, Verdict::Weak, "{}", c.words);
        assert!(
            c.words.starts_with("Weak: the voltage fell to 9.10 V"),
            "{}",
            c.words
        );
        assert!(c.words.contains("load-tested"));
        // the maker says 9.0 V is still fine for this battery: healthy by its figure, said so
        let mut link = Scripted::new(Some(0.0), &series(&during), 0.05);
        let setup = Setup {
            maker_min: Some(9.0),
            ..Setup::new(Battery::Flooded)
        };
        let c = crank(&mut link, &setup).0.unwrap();
        assert_eq!(c.verdict, Verdict::Healthy, "{}", c.words);
        assert!(c
            .words
            .contains("battery maker's lowest cranking voltage, 9.0 V"));
        // between the two rules of thumb: borderline
        let c = judge(
            12.6,
            &[(0.0, Some(9.8)), (0.1, Some(13.5)), (0.2, Some(13.6))],
            true,
            &Setup::new(Battery::Agm),
        );
        assert_eq!(c.verdict, Verdict::Borderline);
    }

    /// A slow adapter (2 reads a second) that misses the crank: the engine starts, the lowest reading is 0.4 V under
    /// resting, and the result is "not caught", never healthy.
    #[test]
    fn a_start_not_caught() {
        let mut link = Scripted::new(Some(0.0), &series(&[12.2, 13.9, 14.0]), 0.5);
        let c = crank(&mut link, &Setup::new(Battery::Agm)).0.unwrap();
        assert_eq!(c.verdict, Verdict::NotCaught, "{}", c.words);
        assert!(c.started);
        assert!(
            c.words.contains("too slow to see the bottom"),
            "{}",
            c.words
        );
        assert!(c.per_second() < 3.0, "{}", c.numbers());
        assert_eq!(link.during, 0);
    }

    /// No start within the time: the test ends by itself, judges nothing, and keeps nothing.
    #[test]
    fn no_start_times_out() {
        let mut link = Scripted::new(None, &[Some(12.5)], 0.05);
        let setup = Setup {
            timeout: 3.0,
            ..Setup::new(Battery::Agm)
        };
        let c = crank(&mut link, &setup).0.unwrap();
        assert_eq!(c.verdict, Verdict::NoStart, "{}", c.words);
        assert!(!c.started && c.seconds >= 3.0);
        assert_eq!(link.during, 0);
        let dir = crate::test_home().join("crank-nostart");
        assert!(keep_in(&dir, &c, "2026-12-01 08:00:00").is_err());
        assert!(!dir.join(FILE).exists());
    }

    /// Refused before the test: an engine running, an adapter that gives no voltage, a voltage at the charging level.
    #[test]
    fn refused_before_it_starts() {
        let setup = Setup::new(Battery::Agm);
        let mut link = Scripted::new(Some(700.0), &[Some(14.1)], 0.05);
        assert!(crank(&mut link, &setup)
            .0
            .unwrap_err()
            .contains("engine is running"));
        let mut link = Scripted::new(Some(0.0), &[None], 0.05);
        assert!(crank(&mut link, &setup)
            .0
            .unwrap_err()
            .contains("no voltage"));
        let mut link = Scripted::new(None, &[Some(13.6)], 0.05);
        let (r, said) = crank(&mut link, &setup);
        assert!(r.unwrap_err().contains("charging level") && said.is_empty());
        assert!((charging::charging_level(Battery::Flooded) - 13.0).abs() < 1e-9);
        // the key on and the engine off (0 rpm) at the charging level: the battery's surface charge, said so
        let mut link = Scripted::new(Some(0.0), &[Some(13.6)], 0.05);
        let why = crank(&mut link, &setup).0.unwrap_err();
        assert!(
            why.contains("surface charge") && why.contains("headlights"),
            "{why}"
        );
    }

    /// The key off answers CAN ERROR or UNABLE TO CONNECT through some adapters: no answer, the engine off, and the
    /// test goes on (here to a healthy start).
    #[test]
    fn a_key_off_error_is_no_answer() {
        for off in [
            ObdError::Adapter("CAN ERROR".into()),
            ObdError::NoConnection("UNABLE TO CONNECT".into()),
        ] {
            let mut link = Scripted::new(None, &series(&[12.5, 10.4, 10.9, 13.9, 14.1]), 0.05);
            link.off = Some(off);
            let c = crank(&mut link, &Setup::new(Battery::Agm)).0.unwrap();
            assert_eq!(c.verdict, Verdict::Healthy, "{}", c.words);
        }
    }

    /// A start is two readings at the charging level clearly above resting: a resting 13.1 V that reads 13.2 V (one
    /// ATRV step, at the AGM's level) is no start, and the test times out with nothing judged.
    #[test]
    fn a_step_above_resting_is_no_start() {
        let mut volts = vec![Some(13.1); 11];
        volts.push(Some(13.2));
        let mut link = Scripted::new(None, &volts, 0.05);
        let setup = Setup {
            timeout: 3.0,
            ..Setup::new(Battery::Agm)
        };
        let c = crank(&mut link, &setup).0.unwrap();
        assert!(!c.started && c.verdict == Verdict::NoStart, "{}", c.words);
    }

    /// Review of ICA-182: an adapter that browns out at the bottom of the dip (two reads unanswered between the dip's
    /// start and the engine's) is never judged by the reads it did give: "not caught", saying it stopped answering.
    #[test]
    fn a_brown_out_in_the_dip_is_not_caught() {
        let mut volts = vec![Some(12.6); 11];
        volts.extend([
            Some(12.4),
            Some(12.3),
            None,
            None,
            Some(10.4),
            Some(13.9),
            Some(14.0),
        ]);
        let mut link = Scripted::new(Some(0.0), &volts, 0.05);
        let c = crank(&mut link, &Setup::new(Battery::Agm)).0.unwrap();
        assert_eq!(c.verdict, Verdict::NotCaught, "{}", c.words);
        assert!(
            c.words.contains("stopped answering while cranking"),
            "{}",
            c.words
        );
        assert!(c.started && c.missed == 2);
    }

    /// Third review of ICA-182: a read unanswered before cranking starts (followed by a reading at resting) is no
    /// brown-out: the start is judged as it was read.
    #[test]
    fn a_miss_before_the_crank_is_no_brown_out() {
        let mut volts = vec![Some(12.6); 11];
        volts.extend([
            None,
            Some(12.6),
            Some(12.5),
            Some(10.4),
            Some(10.6),
            Some(10.9),
        ]);
        volts.extend([Some(13.9), Some(14.0)]);
        let mut link = Scripted::new(Some(0.0), &volts, 0.05);
        let c = crank(&mut link, &Setup::new(Battery::Agm)).0.unwrap();
        assert_eq!(c.verdict, Verdict::Healthy, "{}", c.words);
        assert_eq!(c.missed, 1);
    }

    /// A dip read at fewer than MIN_RATE reads a second is never healthy: "too slow to judge", with the rate; a weak
    /// reading stays weak at any rate.
    #[test]
    fn too_slow_to_judge_healthy() {
        let mut link = Scripted::new(Some(0.0), &series(&[12.5, 10.5, 12.0, 13.9, 14.1]), 0.5);
        let c = crank(&mut link, &Setup::new(Battery::Agm)).0.unwrap();
        assert_eq!(c.verdict, Verdict::NotCaught, "{}", c.words);
        assert!(
            c.words.starts_with("Too slow to judge") && c.words.contains("a second"),
            "{}",
            c.words
        );
        let mut link = Scripted::new(Some(0.0), &series(&[12.5, 9.0, 12.0, 13.9, 14.1]), 0.5);
        let c = crank(&mut link, &Setup::new(Battery::Agm)).0.unwrap();
        assert_eq!(c.verdict, Verdict::Weak, "{}", c.words);
    }

    /// The history: kept in the folder given, added to, a file that does not read refused and left as it is; and
    /// nothing kept for a stand-in, a VIN that names no vehicle, the simulated vehicle or a guest session.
    #[test]
    fn the_history_keeps_by_the_vehicle_rules() {
        let dir = crate::test_home().join("crank-history");
        let _ = std::fs::remove_dir_all(&dir);
        let c = judge(
            12.6,
            &[(0.0, Some(10.2)), (0.15, Some(13.9)), (0.3, Some(14.0))],
            true,
            &Setup::new(Battery::Agm),
        );
        let p = keep_in(&dir, &c, "2026-12-01 08:00:00").unwrap();
        keep_in(&dir, &c, "2026-12-02 08:00:00").unwrap();
        let h = load(&dir).unwrap();
        assert_eq!(h.tests.len(), 2);
        assert_eq!(h.tests[0].verdict, "healthy");
        assert_eq!(h.tests[1].when, "2026-12-02 08:00:00");
        assert!(std::fs::read_to_string(&p).unwrap().starts_with("# Icarus"));
        std::fs::write(&p, "not = [toml").unwrap();
        assert!(keep_in(&dir, &c, "2026-12-03 08:00:00").is_err());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "not = [toml");
        assert!(keep(Some("1FTEX1EP5JKA00001"), Some(StandIn::Sim), &c)
            .unwrap_err()
            .contains("simulated vehicle"));
        assert!(keep(Some(crate::sim::VIN), None, &c).is_err());
        assert!(keep(Some("00000000000000000"), None, &c).is_err());
        assert!(keep(None, None, &c).is_err());
        crate::guest::switch(true);
        let guest = keep_in(&dir.join("guest"), &c, "2026-12-01 08:00:00");
        crate::guest::switch(false);
        assert!(guest.is_err() && !dir.join("guest").exists());
    }
}
