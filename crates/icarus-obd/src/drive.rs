//! Recording a drive: one recorder for the window's Record drive and for `icarus record` (ICA-208), so both write the same
//! files the same way.
//!
//! A recording is a CSV in ~/Documents/Icarus/logs (drivelog reads it): a `# adapter:` line, a `# stand-in:` line when
//! no vehicle was behind the adapter (the simulated vehicle, a capture played back: `Link::stand_in`; such a recording
//! is never counted as a vehicle's drive, `drivelog::made_on_stand_in`), a `# vehicle:` line naming the
//! vehicle's garage folder when it has a name (never the VIN), a `# module data:` line when module values are in it, a
//! `# calibration:` line when the vehicle gave its calibration IDs and verification numbers at connect (`calibration::line`,
//! ICA-113), a `# began:` line (local time, in every part), a `# fuel:` line when the vehicle has a fuel log (the tank it
//! runs on and its estimated blend, `fuel::line_for`, ICA-211), a `# gps:` line (ICA-234: the GPS followed and whether it
//! had a fix as the part began, that it did not open, that the recording settings did not read, or that none was
//! chosen, so a recording without positions says so), in a second part and later a `# part N of the drive that began in
//! ...` line, the header, then one row per sweep. (A `# fuel:` line worked out when the file is read,
//! `fuel::with_line_at_read`, goes where this writes it: before `# gps:`.) A sweep reads the fast standard
//! values (`FAST`: what fuel
//! trims, timing, air flow, the throttle and the mixture are read from) every time, two of the other values the vehicle
//! offers in turn, and, no more often than `MODULE_STEP`, one request of the vehicle's module data (ICA-44: transmission
//! fluid temperature, knock correction... from the set `icarus obd data` would choose), through module data's gates and
//! pacer (`moddata::fetch_request`: services 21 and 22 only, never an airbag or key module, refusals dropped for the
//! session). Each module request has its decoded values in columns named `"knock correction (700 22 1F01) [°]"` and its
//! raw answer beside them (`"700 22 1F01 answer [hex]"`), so a set improved later decodes old drives again
//! (`redecode`). Values stay in the vehicle's own metric units in the file; screens convert them.
//!
//! In turn, each module value comes only every half minute or so on a set of a hundred values, too seldom to tie knock or
//! a shift to a moment. So the requests carrying a watched value (ICA-218: a watch list, `recsettings::WatchSettings`,
//! the one for every recording or `--watch-list NAME`; `--watch NAME`) are read every sweep besides the one in turn, at most `PRIORITY_PER_SWEEP` of them a sweep,
//! through the same gates and pacer; what is watched is said at the start, and the rows a second after `RATE_AFTER_S`.
//!
//! When the engine stops and starts again during one recording (a stop for fuel), the next rows go into a new part file
//! (`drive-...-part2.csv`): one file per ignition cycle. A row is flushed as it is written, and a part is closed (flushed
//! and synced) when it ends, so a recording cut off by a crash keeps every row before it. A recorder made by
//! `Recorder::start_closing` (the window's, ICA-180) instead begins its first part with its first row, closes the part
//! being written once nothing has answered, the adapter has been gone, or the engine has been stopped with the vehicle
//! standing, for `STOPPED_CLOSE`, so a parked vehicle's file is not left open, and begins the next when that ends.
//!
//! `run` is the recording loop of `icarus record`: it waits for the adapter (trying again while the vehicle sleeps), with
//! `--auto` waits for the engine to run and ends the drive once the engine has been off or the adapter gone for a while,
//! and goes on through adapter glitches (ICA-112: a failed sweep is tried again; several in a row, the adapter is opened
//! again and the same recording goes on).

use crate::derived::BARO_HOLD_S;
use crate::elm::ObdError;
use crate::link::Link;
use crate::moddata::{self, Loaded, Outcome, Pacer, Place, Scope, State};
use crate::notify::Notifier;
use crate::{drivelog, gps, j1979, prune};
use icarus_core::moddata::{ModuleDef, RequestDef, Shown};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The values read every sweep while recording a drive, when the vehicle offers them. Engine speed comes first.
pub const FAST: &[u8] = &[
    0x0C, 0x0D, 0x04, 0x06, 0x07, 0x08, 0x09, 0x0E, 0x10, 0x11, 0x49, 0x15, 0x19, 0x44, 0x24, 0x28,
    0x34, 0x38,
];

/// A drive's values from what the vehicle offers: (read every sweep, the rest read in turn).
pub fn drive_set(offered: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let fast: Vec<u8> = FAST
        .iter()
        .copied()
        .filter(|p| offered.contains(p))
        .collect();
    let rest = offered
        .iter()
        .copied()
        .filter(|p| !fast.contains(p))
        .collect();
    (fast, rest)
}

/// Barometric pressure (PID 33) feeds the estimated elevation column. It is not read in turn with the other values: it is
/// asked on a slow, fixed schedule of its own (ICA-252), at least this often (seconds), one more request in that sweep and
/// no change to how often the others come. It is kept out of the pruning of values that never answered.
pub const BARO_PID: u8 = 0x33;
pub const BARO_EVERY_S: f64 = 60.0;
/// Until the first answer to PID 33 comes, it is asked again this often (seconds), so a sweep that failed does not hold
/// the first elevation back a whole minute.
pub const BARO_RETRY_S: f64 = 10.0;

/// The reading to take from a value's answers: the engine computer's (7E8) when it answered, else the first.
fn preferred(r: &[j1979::Reading]) -> Option<&j1979::Reading> {
    r.iter().find(|x| x.from == "7E8").or(r.first())
}

/// Engine speed from a sweep's answers, taken from the engine computer's answer as `preferred` does.
fn rpm_of(v: &[(u8, Vec<j1979::Reading>)]) -> Option<f64> {
    v.iter()
        .find(|x| x.0 == 0x0C)
        .and_then(|x| preferred(&x.1))
        .map(|r| r.value)
}

/// Engine speed at or above this is the engine running (a cranking engine turns at 150-300 rpm).
pub const RUNNING_RPM: f64 = 400.0;

/// How long a stop lasts (nothing answering, the adapter gone, or the engine under `RUNNING_RPM` with the vehicle
/// standing) before the window's recording closes its file (ICA-180: `Recorder::start_closing`); the next file begins
/// when the stop ends.
pub const STOPPED_CLOSE: Duration = Duration::from_secs(30);

/// The least time between two module-data requests of a recording: a sweep of the standard values keeps its pace, and
/// module values (which change slowly: temperatures, learned corrections) come every few seconds each.
pub const MODULE_STEP: Duration = Duration::from_millis(250);

/// The least time between two sweeps of `run`, as the window's worker paces its own: at most 50 rows a second.
pub const MIN_SWEEP: Duration = Duration::from_millis(20);

/// Now, local time, for a file's name: 2026-11-27_183005.
pub fn stamp() -> String {
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        format!(
            "{:04}-{:02}-{:02}_{:02}{:02}{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        )
    }
}

/// Today, local time: 2026-11-27.
pub fn today() -> String {
    stamp().chars().take(10).collect()
}

/// Requests in words by module: "7E0 21 03, 21 04; 7B1 22 1001" of ("7E0 21 03", ..), ("7E0 21 04", ..), ("7B1 22 1001", ..).
fn by_module(of: &[(String, Vec<String>)]) -> String {
    let mut out: Vec<(&str, Vec<&str>)> = Vec::new();
    for (at, _) in of {
        let (module, request) = at.split_once(' ').unwrap_or((at, ""));
        match out.iter_mut().find(|o| o.0 == module) {
            Some(o) => o.1.push(request),
            None => out.push((module, vec![request])),
        }
    }
    out.iter()
        .map(|(m, rs)| format!("{m} {}", rs.join(", ")))
        .collect::<Vec<_>>()
        .join("; ")
}

/// Now, local time, for a part's `# began:` line: 2026-11-27 18:30:05.
pub fn began_now() -> String {
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        )
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Module data in the rotation (ICA-44)

/// The module values a recording reads every sweep unless told otherwise (ICA-218), and what every built-in watch list
/// starts from (`recsettings::built_in`): knock feedback, the gear, lock-up, the shift lever's switches (on a Toyota they
/// carry neutral and sport mode too) and sport mode, what has to be tied to a moment of the drive. A learned value (knock correction, learned) changes slowly and stays in turn. Each name is
/// matched against a value's name as whole words (`watched`).
pub const WATCH_DEFAULT: &[&str] = &[
    "knock feedback",
    "gear",
    "lock up",
    "shift sw status",
    "sports mode",
    "sports shift",
];

/// The most watched requests one sweep reads (ICA-218), one of the bounds on what watching costs a row (`MODULE_BUDGET`
/// is the other). Each is one more module request in the sweep: its round trip, the switch of the adapter's header when
/// it is another module's (five commands there, three back), and the pacer's least gap (`moddata::MIN_GAP`, from the end
/// of one answer to the next request), so on a Bluetooth adapter each adds roughly a tenth of a second to the row. With
/// more watched requests than this they take turns: a long `--watch` list slows its own values, not the whole recording.
/// The pacer is not bypassed: a watched request goes through the same gates and is never asked more often than the
/// pacer's floor (`moddata::MIN_EVERY`, four times a second), and never waits for a busy module (`Pacer::would_wait`).
pub const PRIORITY_PER_SWEEP: usize = 2;

/// The time budget of a sweep's module requests (ICA-218 review: the standard values keep their pace): the request in
/// turn (when due) and the first watched one always go, a second watched one only while they have taken less than this.
/// A request that fails (the link lost or timing out) ends them for the sweep.
pub const MODULE_BUDGET: Duration = Duration::from_millis(150);

/// How long a recording leaves a module alone after it answered busy (7F xx 21), doubling with each busy answer in a row
/// up to `BUSY_REST_MOST` (ICA-218 review). One busy read takes `uds::WINDOW_SENDS` sends 300 ms apart, near a second of
/// the sweep, so it is tried again only now and then; the pacer's own slowdown is never waited out.
pub const BUSY_REST: Duration = Duration::from_secs(5);
pub const BUSY_REST_MOST: Duration = Duration::from_secs(60);

/// A request whose `every` is this many seconds or more (the source says its values change over minutes) is never
/// watched; it stays in turn.
pub const WATCH_SLOWEST_EVERY: f64 = 60.0;

/// How long a recording's start waits for a GPS that opened to give a fix (ICA-234): a receiver with one gives it every
/// second, and the start says whether there is one. Never longer: a missing fix never holds a drive up.
pub const GPS_FIX_WAIT: Duration = Duration::from_secs(2);

/// How often `run` looks again whether another program still records the vehicle (the recording lock is held).
pub const LOCK_LOOK: Duration = Duration::from_secs(1);

/// About how often one of the slower watched requests is read (`Modules::watching_slow`), in the place of the request
/// read in turn: they take turns, so each comes about this often times their number.
pub const SLOW_EVERY: Duration = Duration::from_secs(2);

/// The rows-per-second line comes once the recording has run this long (seconds).
pub const RATE_AFTER_S: f64 = 10.0;

/// The share of its rows a second a recording keeps with the default watch, against one that watches nothing (ICA-218's
/// done, tested on the simulated vehicle at an adapter's pace, 15 ms an AT command and 53 ms a request, where a
/// recording that watches nothing makes about 3.7 rows a second with a request in turn every other row, as the truck's
/// did at 3). Most of a watched request's cost is the switch of the adapter's header to its module (five commands); the
/// first build, which also put a request in turn in every row, kept under half. Here: about 0.6, the watched values in
/// every row.
pub const RATE_KEPT: f64 = 0.55;

/// A name's words as they are matched: lower case, letters and digits, punctuation as a space, and "lock up" as one
/// word ("lock-up", "lockup").
fn words(s: &str) -> Vec<String> {
    let raw: Vec<String> = s
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect();
    let mut out = Vec::new();
    let mut k = 0;
    while k < raw.len() {
        if raw[k] == "lock" && raw.get(k + 1).is_some_and(|w| w == "up") {
            out.push("lockup".to_string());
            k += 2;
        } else {
            out.push(raw[k].clone());
            k += 1;
        }
    }
    out
}

/// Whether a value's name holds a watched name as whole words, in order ("lock up" finds "Lock up state" and "torque
/// converter lock-up", not "Clock update"; "gear" finds "Current gear" and "Gear ratio", not "Gearbox oil").
pub fn watched(name: &str, watch: &str) -> bool {
    let w = words(watch);
    let n = words(name);
    !w.is_empty() && n.windows(w.len()).any(|x| x == w.as_slice())
}

/// Whether a watched name is `none` (nothing watched, when it is the only one).
fn is_none(name: &str) -> bool {
    words(name) == ["none"]
}

/// Watched names as given (`--watch`, the file): `none` alone, or only `none`, is nothing watched; among other names it
/// is kept, and `Modules::watching` says it was ignored.
pub fn watch_names(names: Vec<String>) -> Vec<String> {
    if !names.is_empty() && names.iter().all(|n| is_none(n)) {
        Vec::new()
    } else {
        names
    }
}

/// Watched names as `Modules::watching` takes them: trimmed, each once (by its words), empty ones left out; and how many
/// were `none`.
fn names_of<S: AsRef<str>>(watch: &[S]) -> (Vec<String>, usize) {
    let mut names: Vec<String> = Vec::new();
    let mut nones = 0;
    for n in watch.iter().map(|n| n.as_ref().trim()) {
        if words(n).is_empty() {
            continue;
        }
        if is_none(n) {
            nones += 1;
        } else if !names.iter().any(|x| words(x) == words(n)) {
            names.push(n.to_string());
        }
    }
    (names, nones)
}

/// A watched request as chosen: where its module is asked, its index into `Modules::items`, and the watched names it
/// carries.
type Watched = (Place, usize, Vec<String>);

/// The module requests a recording reads: those of the chosen set that its gates let through for this vehicle. Those
/// carrying a watched value are read every sweep (`watching`, ICA-218), the rest in turn.
pub struct Modules {
    set: Loaded,
    scope: Scope,
    /// (module, request) by index into the set.
    items: Vec<(usize, usize)>,
    /// Still asked (a refusal, silence or repeated failures drop one for the recording).
    asked: Vec<bool>,
    at: usize,
    pacer: Pacer,
    last: Option<Instant>,
    /// The watched requests (indices into `items`, by module so the adapter switches header as little as possible), and
    /// where the next sweep's turn starts.
    priority: Vec<usize>,
    prio_at: usize,
    /// Each item's answers so far (for the rows-per-second line).
    answers: Vec<u32>,
    /// What is watched, in words; why each watched name that found no request did not (in words); whether a `none`
    /// among other names was ignored.
    watching: Vec<String>,
    /// The slower watched requests (`watching_slow`): indices into `items`, where the next one starts, when one was last
    /// read, and what they are in words.
    slow: Vec<usize>,
    slow_at: usize,
    slow_last: Option<Instant>,
    slow_watching: Vec<String>,
    unmatched: Vec<String>,
    none_ignored: bool,
    /// Modules that answered busy (7F xx 21), by where they are asked, left alone until then: (until, busy answers in a
    /// row).
    resting: std::collections::HashMap<Place, (Instant, u32)>,
    /// The last sweep sent a request in turn.
    turn_last: bool,
    /// The requests the gates kept out: (where, its values' names), so a watched name only they carry is said as such.
    gated: Vec<(String, Vec<String>)>,
    /// Those left out since the vehicle never answered them (`silent`), in the same way.
    unheard: Vec<(String, Vec<String>)>,
    /// Requests that got no usable answer when asked (silence, a refusal, an answer too short), or whose module was silent
    /// altogether.
    empty: Vec<bool>,
    /// What the gates kept out, in words (said once when the recording starts).
    pub left_out: Vec<String>,
    /// This vehicle's state, for the values marked as checked on it (`checked_on`).
    checked: State,
}

impl Modules {
    /// The set as used on the vehicle (`vehicledata::choose_for`, or `Loaded::on_vehicle`), what the vehicle may be asked
    /// (`scope`), and the pacer every request goes through. The default values are watched (`WATCH_DEFAULT`).
    pub fn new(set: Loaded, scope: Scope, pacer: Pacer) -> Modules {
        let (mut items, mut left_out, mut gated) = (Vec::new(), Vec::new(), Vec::new());
        let mut unheard: Vec<(String, Vec<String>)> = Vec::new();
        let silent = scope.silent.left_out(&today(), &set.set.source.imported);
        for (mi, m) in set.modules.iter().enumerate() {
            for (ri, r) in m.requests.iter().enumerate() {
                // a request with nothing but hidden values has nothing to show (ICA-268)
                if r.values.iter().all(|v| v.hidden) {
                    continue;
                }
                match moddata::may_send(&set.gates, m, r, &scope) {
                    // not answered on the last drives: not asked, no column (ICA-269)
                    Ok(()) if silent.contains(&moddata::key(m, r)) => unheard.push((
                        format!("{} {}", m.module.label(), r.label()),
                        r.values.iter().map(|v| v.name.clone()).collect(),
                    )),
                    Ok(()) => items.push((mi, ri)),
                    Err(o) => {
                        let at = format!("{} {}", m.module.label(), r.label());
                        left_out.push(format!("{at}: {}", o.describe()));
                        gated.push((at, r.values.iter().map(|v| v.name.clone()).collect()));
                    }
                }
            }
        }
        if !unheard.is_empty() {
            left_out.push(format!(
                "{} request(s) not answered on the last {} drives or more ({}): asked again after {} days without, or \
                 when the set is imported again",
                unheard.len(),
                crate::silent::DRIVES,
                by_module(&unheard),
                crate::silent::AGAIN_DAYS
            ));
        }
        Modules {
            empty: vec![false; items.len()],
            unheard,
            asked: vec![true; items.len()],
            answers: vec![0; items.len()],
            set,
            scope,
            items,
            at: 0,
            pacer,
            last: None,
            priority: Vec::new(),
            prio_at: 0,
            watching: Vec::new(),
            slow: Vec::new(),
            slow_at: 0,
            slow_last: None,
            slow_watching: Vec::new(),
            unmatched: Vec::new(),
            none_ignored: false,
            resting: Default::default(),
            turn_last: false,
            gated,
            left_out,
            checked: Default::default(),
        }
        .watching(WATCH_DEFAULT)
    }

    /// Takes the values marked as checked on this vehicle from its state: the file's `# unverified:` line does not name
    /// them (ICA-277).
    pub fn checked_on(mut self, state: &State) -> Modules {
        self.checked = state.clone();
        self
    }

    /// Reads requests carrying a value named by one of `watch` (`watched`) every sweep (ICA-218), the others in turn; an
    /// empty list reads everything in turn, as before ICA-218. For each name, one request a module: the one asked most
    /// often by its definition (`every`), then the shortest answer, so a long record carrying the name among twenty other
    /// values is not read every sweep; a request whose `every` is `WATCH_SLOWEST_EVERY` or more is never watched.
    pub fn watching<S: AsRef<str>>(mut self, watch: &[S]) -> Modules {
        let (names, nones) = names_of(watch);
        // `none` turns watching off only as the only name (`watch_names` makes that an empty list)
        self.none_ignored = nones > 0 && !names.is_empty();
        let (chosen, unmatched) = self.find_watched(&names);
        self.watching = self.words_of(&chosen);
        self.priority = chosen.iter().map(|c| c.1).collect();
        self.prio_at = 0;
        self.unmatched = unmatched;
        self.slow.retain(|i| !self.priority.contains(i));
        self
    }

    /// Reads requests carrying a value named by one of `slow` about every `SLOW_EVERY`, each in turn among them, in the
    /// place of the request read in turn when one is due (a watch list's slower entries): no request more in a sweep,
    /// so the rows a second and the values read every sweep keep their pace; the values read in turn come a little less
    /// often. The same choice of request as `watching`; a name only in a request read every sweep already is said so.
    pub fn watching_slow<S: AsRef<str>>(mut self, slow: &[S]) -> Modules {
        let (names, _) = names_of(slow);
        let (chosen, unmatched) = self.find_watched(&names);
        let (with_fast, own): (Vec<_>, Vec<_>) = chosen
            .into_iter()
            .partition(|c| self.priority.contains(&c.1));
        for (_, i, ws) in &with_fast {
            let (m, r) = self.item(*i);
            self.unmatched.push(format!(
                "{} come(s) with a value read every sweep ({} {}), so every sweep",
                ws.iter()
                    .map(|w| format!("\"{w}\""))
                    .collect::<Vec<_>>()
                    .join(", "),
                m.module.label(),
                r.label()
            ));
        }
        self.slow_watching = self.words_of(&own);
        self.slow = own.iter().map(|c| c.1).collect();
        self.slow_at = 0;
        self.unmatched.extend(unmatched);
        self
    }

    /// For each of `names`, one request a module: the one asked most often by its definition (`every`), then the
    /// shortest answer; never one whose `every` is `WATCH_SLOWEST_EVERY` or more. (where, item, the names it carries),
    /// by module; and why each name that found nothing did not, in words.
    fn find_watched(&self, names: &[String]) -> (Vec<Watched>, Vec<String>) {
        let set = self.set_name().to_string();
        let mut chosen: Vec<Watched> = Vec::new();
        let mut unmatched = Vec::new();
        for w in names {
            // the best request carrying it on each module: (module, item, (every, answer length))
            let mut best: Vec<(Place, usize, (f64, usize))> = Vec::new();
            let mut slow: Vec<String> = Vec::new();
            for i in 0..self.items.len() {
                let (m, r) = self.item(i);
                if !r.values.iter().any(|v| watched(&v.name, w)) {
                    continue;
                }
                if r.every.is_some_and(|e| e >= WATCH_SLOWEST_EVERY) {
                    slow.push(format!("{} {}", m.module.label(), r.label()));
                    continue;
                }
                let rank = (r.every.unwrap_or(f64::MAX), r.min_len.unwrap_or(usize::MAX));
                let at = moddata::place(m);
                match best.iter_mut().find(|b| b.0 == at) {
                    Some(b) if rank < b.2 => (b.1, b.2) = (i, rank),
                    Some(_) => {}
                    None => best.push((at, i, rank)),
                }
            }
            if best.is_empty() {
                let gated: Vec<&str> = self
                    .gated
                    .iter()
                    .filter(|g| g.1.iter().any(|v| watched(v, w)))
                    .map(|g| g.0.as_str())
                    .collect();
                let unheard: Vec<&str> = self
                    .unheard
                    .iter()
                    .filter(|g| g.1.iter().any(|v| watched(v, w)))
                    .map(|g| g.0.as_str())
                    .collect();
                unmatched.push(if !slow.is_empty() {
                    format!(
                        "\"{w}\" is only in request(s) read every {WATCH_SLOWEST_EVERY:.0} s or less often ({}), left in turn",
                        slow.join(", ")
                    )
                } else if !gated.is_empty() {
                    format!(
                        "\"{w}\" is only in request(s) the gates leave out ({}), not read",
                        gated.join(", ")
                    )
                } else if !unheard.is_empty() {
                    format!(
                        "\"{w}\" is only in request(s) this vehicle has not answered on its last drives ({})",
                        unheard.join(", ")
                    )
                } else {
                    format!("no value of the set {set} is named \"{w}\"")
                });
            }
            // one value two modules answer to the same request (a truck's lock-up state at its engine and its transmission)
            // is watched at the first; the other stays in turn (ICA-269)
            let same = |a: usize, b: usize| {
                let ((_, ra), (_, rb)) = (self.item(a), self.item(b));
                let named = |r: &RequestDef| {
                    r.values
                        .iter()
                        .filter(|v| watched(&v.name, w))
                        .map(|v| v.name.to_lowercase())
                        .collect::<Vec<_>>()
                };
                (ra.service, ra.ident) == (rb.service, rb.ident) && named(ra) == named(rb)
            };
            best.sort_by_key(|b| b.0);
            let mut once: Vec<(Place, usize, (f64, usize))> = Vec::new();
            for b in best {
                if !once.iter().any(|o| same(o.1, b.1)) {
                    once.push(b);
                }
            }
            for (at, i, _) in once {
                match chosen.iter_mut().find(|c| c.1 == i) {
                    Some(c) => c.2.push(w.clone()),
                    None => chosen.push((at, i, vec![w.clone()])),
                }
            }
        }
        // by module (a set may name one module in more than one file): the header switched once for its requests
        chosen.sort_by_key(|c| (c.0, c.1));
        (chosen, unmatched)
    }

    /// The chosen requests in words: `"Knock correction (700 22 1F01)"` (the watched values of each, and where).
    fn words_of(&self, chosen: &[Watched]) -> Vec<String> {
        chosen
            .iter()
            .map(|(_, i, ws)| {
                let (m, r) = self.item(*i);
                let hits: Vec<&str> = r
                    .values
                    .iter()
                    .filter(|v| ws.iter().any(|w| watched(&v.name, w)))
                    .map(|v| v.name.as_str())
                    .collect();
                format!("{} ({} {})", hits.join(", "), m.module.label(), r.label())
            })
            .collect()
    }

    pub fn set_name(&self) -> &str {
        &self.set.set.name
    }

    /// The watched requests, in words: `"Knock correction (700 22 1F01)"` (the watched values of each, and where).
    pub fn watched_requests(&self) -> &[String] {
        &self.watching
    }

    /// What the recording says about the watched values when it starts: which are read every sweep and how, and the
    /// names that found nothing.
    pub fn watch_lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        let rest = self.items.len() - self.priority.len() - self.slow.len();
        let n = self.priority.len();
        if n == 0 {
            out.push(format!(
                "Module data: nothing watched; all {rest} request(s) read in turn."
            ));
        } else {
            let pace = if n <= PRIORITY_PER_SWEEP {
                "every sweep".to_string()
            } else {
                format!(
                    "{PRIORITY_PER_SWEEP} a sweep in turn, each about every {} sweeps",
                    n.div_ceil(PRIORITY_PER_SWEEP)
                )
            };
            out.push(format!(
                "Module data watched, read {pace} ({n} request(s); the other {rest} in turn): {}.",
                self.watching.join("; ")
            ));
        }
        if !self.slow.is_empty() {
            let n = self.slow.len();
            out.push(format!(
                "Module data watched more slowly, in the place of the request read in turn: one every {} s or so, in \
                 turn among these {n}, so each about every {} s: {}.",
                SLOW_EVERY.as_secs(),
                SLOW_EVERY.as_secs() * n as u64,
                self.slow_watching.join("; ")
            ));
        }
        for u in &self.unmatched {
            out.push(format!("Module data: {u}: not watched."));
        }
        if self.none_ignored {
            out.push(
                "Module data: \"none\" was ignored: it turns watching off only as the only name."
                    .into(),
            );
        }
        out
    }

    fn item(&self, i: usize) -> (&ModuleDef, &RequestDef) {
        let (mi, ri) = self.items[i];
        let m = &self.set.modules[mi];
        (m, &m.requests[ri])
    }

    /// Item `i` asked, the same way in turn and watched: None when it was not due (its `every`, or for a watched one the
    /// pacer's floor), when its module is slowed for being busy (left for a later sweep: the sweep never waits it out), or
    /// when the gates or the pacer dropped it (said in `notes`; not asked again).
    fn ask(
        &mut self,
        i: usize,
        link: &mut dyn Link,
        notes: &mut Vec<String>,
    ) -> Option<Result<Vec<u8>, Outcome>> {
        let (mi, ri) = self.items[i];
        let m = &self.set.modules[mi];
        let def = &m.requests[ri];
        // a watched request every sweep: its definition's `every` (OBDb's polling hint, often 1 s) gives way to the
        // pacer's own floor, which still holds
        let paced;
        let r = if self.priority.contains(&i) || self.slow.contains(&i) {
            let mut w = def.clone();
            // (a slower one is spaced by `slow_step`, one every SLOW_EVERY among them: the pacer only keeps its floor)
            w.every = Some(moddata::MIN_EVERY.as_secs_f64());
            paced = w;
            &paced
        } else {
            def
        };
        // a busy module's slowdown (up to `moddata::MAX_SLOW`) is not waited out here, only the least gap is; and a module
        // that answered busy is left alone for a while (`BUSY_REST`): one busy read costs the sweep its retries. A module
        // is its place: behind a gateway, one busy module does not rest the others
        let at = moddata::place(m);
        if self.pacer.would_wait(moddata::key(m, r)) > self.pacer.gap()
            || self.resting.get(&at).is_some_and(|r| Instant::now() < r.0)
        {
            return None;
        }
        let out = moddata::fetch_request(link, &mut self.pacer, &self.set.gates, m, r, &self.scope);
        match out {
            Err(Outcome::NotDue) => None,
            // the recording is ending (Ctrl+C, SIGTERM): not a request that stopped being read
            Err(Outcome::Skipped(_)) if self.pacer.stopped().is_some() => None,
            // the module went silent (three reads in a row unanswered): all its requests go with it, said once
            Err(Outcome::Skipped(why)) if self.pacer.gone(at).is_some() => {
                self.drop_module(at, &why, notes);
                None
            }
            Err(Outcome::Skipped(why)) => {
                self.asked[i] = false;
                notes.push(format!(
                    "Module data {} {} is no longer read: {why}",
                    m.module.label(),
                    r.label()
                ));
                None
            }
            other => {
                if matches!(other, Err(Outcome::Refused(0x21))) {
                    // each busy answer in a row rests the module twice as long, up to BUSY_REST_MOST
                    let n = self.resting.get(&at).map_or(0, |r| r.1) + 1;
                    let rest = (BUSY_REST * 2u32.pow((n - 1).min(8))).min(BUSY_REST_MOST);
                    self.resting.insert(at, (Instant::now() + rest, n));
                } else {
                    self.resting.remove(&at);
                }
                match &other {
                    Ok(_) => self.answers[i] += 1,
                    // busy, or a link that failed, says nothing of the request
                    Err(Outcome::Refused(0x21) | Outcome::Failed(_)) => {}
                    Err(_) => self.empty[i] = true,
                }
                Some(other)
            }
        }
    }

    /// Every request still asked of the module at `at`, which went silent, dropped at once (ICA-265), in at most two
    /// lines. One for those that never answered: module requests are sent only in a sweep whose standard values
    /// answered, so the vehicle was awake and these are not answered on this vehicle (the Tacoma's engine and
    /// transmission computers to service 21). One for those that answered before, with the pacer's `why` (stopped
    /// answering: the ignition off?).
    fn drop_module(&mut self, at: Place, why: &str, notes: &mut Vec<String>) {
        let mine: Vec<usize> = (0..self.items.len())
            .filter(|i| self.asked[*i] && moddata::place(self.item(*i).0) == at)
            .collect();
        let Some(first) = mine.first() else {
            return;
        };
        let module = self.item(*first).0.module.label();
        let (never, stopped): (Vec<usize>, Vec<usize>) =
            mine.iter().partition(|i| self.answers[**i] == 0);
        let labels = |of: &[usize]| {
            of.iter()
                .map(|i| self.item(*i).1.label())
                .collect::<Vec<_>>()
                .join(", ")
        };
        if !never.is_empty() {
            let values: usize = never.iter().map(|i| self.item(*i).1.values.len()).sum();
            let (is, its) = if never.len() == 1 {
                ("is", "its column stays")
            } else {
                ("are", "their columns stay")
            };
            notes.push(format!(
                "Module data {module} not answered on this vehicle: {} ({values} value{}) {is} no longer read, and \
                 {its} empty",
                labels(&never),
                if values == 1 { "" } else { "s" },
            ));
        }
        if !stopped.is_empty() {
            let is = if stopped.len() == 1 { "is" } else { "are" };
            notes.push(format!(
                "Module data {module} {} {is} no longer read: {why}",
                labels(&stopped)
            ));
        }
        let all_silent = stopped.is_empty()
            && (0..self.items.len())
                .all(|i| self.answers[i] == 0 || moddata::place(self.item(i).0) != at);
        for i in mine {
            self.asked[i] = false;
            self.empty[i] |= all_silent;
        }
    }

    /// Keeps, for the vehicle's next recordings, which requests answered on this drive and which never did (`silent`).
    fn keep_silent(&mut self) -> Result<(), String> {
        let keys = |of: &dyn Fn(usize) -> bool| {
            (0..self.items.len())
                .filter(|i| of(*i))
                .map(|i| {
                    let (m, r) = self.item(i);
                    moddata::key(m, r)
                })
                .collect::<std::collections::BTreeSet<_>>()
        };
        let answered = keys(&|i| self.answers[i] > 0);
        let silent = keys(&|i| self.answers[i] == 0 && self.empty[i]);
        self.scope.silent.keep(&answered, &silent, &today())
    }

    /// The module requests of one sweep, sent: the one in turn when one is due, then the watched ones in turn (at most
    /// `PRIORITY_PER_SWEEP`): the first due always, each after it only while the sweep's module requests have taken less
    /// than `MODULE_BUDGET`.
    /// A request that failed (the link lost or timing out, a garbled answer) ends them for this sweep, so the recording
    /// learns of a lost adapter from its next standard read at once. (index, its answer's data or what it did) for each.
    fn phase(
        &mut self,
        link: &mut dyn Link,
        notes: &mut Vec<String>,
    ) -> Vec<(usize, Result<Vec<u8>, Outcome>)> {
        let start = Instant::now();
        let failed = |o: &Result<Vec<u8>, Outcome>| matches!(o, Err(Outcome::Failed(_)));
        let mut out: Vec<(usize, Result<Vec<u8>, Outcome>)> = Vec::new();
        // while values are watched, a request in turn every other sweep at most: as often a row as before watching (on a
        // Bluetooth adapter at about 3 rows a second the request in turn went every second sweep), so the watched request
        // is what a row gains, not a request in turn in every row besides
        let turn = self.priority.is_empty() || !self.turn_last;
        if turn {
            // a slower watched request takes the turn's place when one is due
            match self.slow_step(link, notes) {
                Some(x) => out.push(x),
                None => out.extend(self.step(link, notes)),
            }
        }
        self.turn_last = turn && !out.is_empty();
        if out.iter().any(|x| failed(&x.1)) {
            return out;
        }
        let n = self.priority.len();
        let mut sent = 0;
        for _ in 0..n {
            if sent >= PRIORITY_PER_SWEEP || (sent > 0 && start.elapsed() >= MODULE_BUDGET) {
                break;
            }
            let i = self.priority[self.prio_at % n];
            self.prio_at += 1;
            if !self.asked[i] {
                continue;
            }
            if let Some(o) = self.ask(i, link, notes) {
                let stop = failed(&o);
                out.push((i, o));
                sent += 1;
                if stop {
                    break;
                }
            }
        }
        out
    }

    /// The next request in turn due, sent: (its index, its answer's data or what it did); None when none was due (one no
    /// more often than `MODULE_STEP`). The watched requests are not in the turn.
    fn step(
        &mut self,
        link: &mut dyn Link,
        notes: &mut Vec<String>,
    ) -> Option<(usize, Result<Vec<u8>, Outcome>)> {
        if self.items.is_empty() || self.last.is_some_and(|t| t.elapsed() < MODULE_STEP) {
            return None;
        }
        for _ in 0..self.items.len() {
            let i = self.at % self.items.len();
            self.at += 1;
            if !self.asked[i] || self.priority.contains(&i) || self.slow.contains(&i) {
                continue;
            }
            if let Some(o) = self.ask(i, link, notes) {
                self.last = Some(Instant::now());
                return Some((i, o));
            }
        }
        None
    }

    /// The next slower watched request, when one is due (one about every `SLOW_EVERY`): (its index, what it did).
    fn slow_step(
        &mut self,
        link: &mut dyn Link,
        notes: &mut Vec<String>,
    ) -> Option<(usize, Result<Vec<u8>, Outcome>)> {
        if self.slow.is_empty() || self.slow_last.is_some_and(|t| t.elapsed() < SLOW_EVERY) {
            return None;
        }
        for _ in 0..self.slow.len() {
            let i = self.slow[self.slow_at % self.slow.len()];
            self.slow_at += 1;
            if !self.asked[i] {
                continue;
            }
            if let Some(o) = self.ask(i, link, notes) {
                self.slow_last = Some(Instant::now());
                return Some((i, o));
            }
        }
        None
    }

    /// Seconds between answers of the watched requests still asked over `secs` of recording: (most often, least often);
    /// None when nothing is watched, and `f64::INFINITY` as the least often when one never answered.
    fn watched_every(&self, secs: f64) -> Option<(f64, f64)> {
        let mut out: Option<(f64, f64)> = None;
        for i in self.priority.iter().filter(|i| self.asked[**i]) {
            let n = self.answers[*i];
            let every = if n == 0 {
                f64::INFINITY
            } else {
                secs / n as f64
            };
            out = Some(out.map_or((every, every), |(a, b)| (a.min(every), b.max(every))));
        }
        out
    }
}

/// A module request's raw-answer column: `"700 22 1F01 answer [hex]"`.
fn raw_name(m: &ModuleDef, r: &RequestDef) -> String {
    format!("{} {} answer [hex]", m.module.label(), r.label())
}

/// A module value's column: `"knock correction (700 22 1F01) [°]"` (no brackets for a value with no unit).
fn value_name(m: &ModuleDef, r: &RequestDef, name: &str, unit: &str) -> String {
    let base = format!("{name} ({} {})", m.module.label(), r.label());
    if unit.is_empty() {
        base
    } else {
        format!("{base} [{unit}]")
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// The file

/// One cell of a row.
#[derive(Clone, Debug, PartialEq)]
enum Cell {
    Empty,
    Num(f64),
    Text(String),
}

fn cell_text(c: &Cell) -> String {
    match c {
        Cell::Empty => String::new(),
        Cell::Num(x) => format!("{x:.2}"),
        // a text cell is quoted when it holds a comma; quotes inside are dropped
        Cell::Text(t) => {
            let t = t.replace(['"', '\r', '\n'], "");
            if t.contains(',') {
                format!("\"{t}\"")
            } else {
                t
            }
        }
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect()
}

/// Where a part's rows go: written and flushed row by row, synced to the disk when the part ends.
trait PartOut: Write + Send {
    fn sync(&mut self) -> std::io::Result<()>;
}

impl PartOut for std::io::BufWriter<std::fs::File> {
    fn sync(&mut self) -> std::io::Result<()> {
        self.flush()?;
        self.get_ref().sync_all()
    }
}

/// A part being written.
struct Part {
    path: PathBuf,
    out: Box<dyn PartOut>,
    t0: Option<f64>,
}

impl Part {
    /// Flushed and synced: what is written is on the disk. The part stays as it is when this fails.
    fn finish(&mut self) -> Result<(), String> {
        self.out
            .sync()
            .map_err(|e| format!("{}: {e}", self.path.display()))
    }

    fn close(mut self) -> Result<PathBuf, String> {
        self.finish()?;
        Ok(self.path)
    }
}

/// Why a sweep failed: the link (the caller tries again, or opens the adapter again), no answer while the engine is
/// shown running (the same), or the recording's own file (a part that could not be made, written or closed: never the
/// adapter's fault, ICA-180).
#[derive(Debug)]
pub enum SweepError {
    Link(ObdError),
    /// CAN ERROR or UNABLE TO CONNECT to every request while the engine is shown running: the vehicle answered the
    /// sweep before, or the battery is at the charging level (`volts`, as read now). An adapter whose CAN side is stuck
    /// answers so; opening it again is the way back, as for any link error.
    Running {
        volts: Option<f64>,
        error: ObdError,
    },
    File(String),
}

impl From<ObdError> for SweepError {
    fn from(e: ObdError) -> Self {
        SweepError::Link(e)
    }
}

impl std::fmt::Display for SweepError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            SweepError::Link(e) => write!(f, "{e}"),
            SweepError::Running {
                volts: Some(v),
                error,
            } => write!(
                f,
                "the engine runs ({v:.1} V) but nothing answers ({})",
                said_by_adapter(error)
            ),
            SweepError::Running { volts: None, error } => write!(
                f,
                "the vehicle answered a moment ago but nothing answers now ({})",
                said_by_adapter(error)
            ),
            SweepError::File(e) => write!(f, "the recording's file: {e}"),
        }
    }
}

/// `s` with its first letter a capital.
pub fn capitalized(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// What the adapter said in place of an answer, in its own words: "CAN ERROR", "UNABLE TO CONNECT", "NO DATA".
pub fn said_by_adapter(e: &ObdError) -> String {
    match e {
        ObdError::NoData => "NO DATA".into(),
        ObdError::NoConnection(_) => "UNABLE TO CONNECT".into(),
        ObdError::Adapter(m) => m.trim().to_string(),
        other => other.to_string(),
    }
}

/// The battery at or over this shows the engine running whatever the battery is (`charging::charging_level` of the
/// lower of the two, a flooded battery's): no answer then is the adapter's trouble, not a sleeping vehicle (ICA-180).
pub fn running_volts() -> f64 {
    crate::charging::charging_level(crate::charging::Battery::Flooded)
}

/// Openings of the adapter after it was let go for "the engine runs but nothing answers" (`SweepError::Running` on the
/// battery's word alone, ICA-237) with nothing answered since, after which the battery's voltage no longer counts as the
/// engine running: a battery charger or maintainer holds it at the charging level with the key off, and opening the
/// adapter again cures only an adapter's stuck CAN side, which the first opening would have.
pub const CHARGER_REOPENS: u32 = 3;

/// While the adapter is held for a charger (ICA-237), it is opened again as a connection after this wait, the wait
/// doubled each time to `HELD_MOST`: an adapter whose CAN side is stuck with the engine running is still reset within
/// minutes, and a charger's night costs a few openings an hour.
pub const HELD_FIRST: Duration = Duration::from_secs(30);
pub const HELD_MOST: Duration = Duration::from_secs(300);

/// The battery this far over its reading when a charger was taken (volts): the engine's charge, not a charger's, so
/// the charger is no longer taken (ICA-237). A charger's float barely moves; an alternator starting lifts it more.
pub const CHARGER_RISE: f64 = 0.3;

/// The adapter opened again for `SweepError::Running`, counted until the vehicle answers or a connection is made
/// (ICA-237); and once a charger is taken, when the adapter held for it is opened again.
#[derive(Clone, Debug, PartialEq)]
pub struct Reopens {
    /// The adapter was let go for `SweepError::Running`, and nothing has answered since.
    pending: bool,
    tries: u32,
    charger: bool,
    /// The battery when the adapter was first held for the charger.
    volts: Option<f64>,
    /// When the adapter held is next opened again as a connection, and the wait before it (seconds).
    next: Option<f64>,
    wait: f64,
    /// The first wait and the longest (`HELD_FIRST`, `HELD_MOST`; shorter in tests).
    held_first: f64,
    held_most: f64,
}

impl Default for Reopens {
    fn default() -> Self {
        Reopens::new(HELD_FIRST, HELD_MOST)
    }
}

impl Reopens {
    /// Nothing counted, the adapter held for a charger opened again after `first`, then twice as long each time up to
    /// `most`.
    pub fn new(first: Duration, most: Duration) -> Reopens {
        Reopens {
            pending: false,
            tries: 0,
            charger: false,
            volts: None,
            next: None,
            wait: 0.0,
            held_first: first.as_secs_f64(),
            held_most: most.as_secs_f64(),
        }
    }

    /// The adapter is let go for `SweepError::Running`.
    pub fn let_go(&mut self) {
        self.pending = true;
    }

    /// An opening of the adapter is tried: true when this is the `CHARGER_REOPENS`th since it was let go with nothing
    /// answered, so from now on it is taken for a charger.
    pub fn tried(&mut self) -> bool {
        if !self.pending || self.charger {
            return false;
        }
        self.tries += 1;
        self.charger = self.tries >= CHARGER_REOPENS;
        self.charger
    }

    /// Whether the battery's voltage is taken for a charger's rather than the engine's: no answer with it at the
    /// charging level is the vehicle asleep.
    pub fn charger(&self) -> bool {
        self.charger
    }

    /// The vehicle answered a read, or a connection was made: all forgotten.
    pub fn answered(&mut self) {
        *self = Reopens::new(
            Duration::from_secs_f64(self.held_first),
            Duration::from_secs_f64(self.held_most),
        );
    }

    /// The adapter is held for the charger from `now` (opened with nothing sent, after an opening as a connection
    /// failed), the battery at `volts`: the next opening as a connection is due after the wait, doubled from the last.
    /// True the first time (what is said once).
    pub fn held(&mut self, now: f64, volts: Option<f64>) -> bool {
        let first = self.wait == 0.0;
        self.wait = if first {
            self.held_first
        } else {
            (self.wait * 2.0).min(self.held_most)
        };
        self.next = Some(now + self.wait);
        if let Some(v) = volts.filter(|v| self.volts.is_none_or(|c| *v > c)) {
            self.volts = Some(v);
        }
        first
    }

    /// Whether the adapter was let go for `SweepError::Running` since the vehicle last answered (taken for a charger
    /// or not yet): what the battery shows is then said by the openings, not as a charger on its own (ICA-237).
    pub fn after_let_go(&self) -> bool {
        self.pending || self.charger
    }

    /// Whether the adapter held is due to be opened again as a connection at `now`.
    pub fn due(&self, now: f64) -> bool {
        self.next.is_some_and(|t| now >= t)
    }

    /// The battery reads `v` while the adapter is held: true when it has risen `CHARGER_RISE` over the highest reading
    /// while held (the engine's charge, maybe), for the adapter to be opened again as a connection at once. The charger
    /// stays taken and the wait goes on doubling until a connection is made: a maintainer stepping from its float to
    /// its absorption charge, and back, costs one opening at its first step, not the wait started again. The highest
    /// reading is kept.
    pub fn rose(&mut self, v: f64) -> bool {
        let Some(high) = self.volts.filter(|_| self.charger) else {
            return false;
        };
        if v > high {
            self.volts = Some(v);
        }
        v >= high + CHARGER_RISE
    }
}

/// What is said once the adapter has been opened `CHARGER_REOPENS` times with nothing answering (`said`, what the adapter
/// said in place of an answer) and the battery at `volts` (ICA-237).
pub fn charger_words(volts: Option<f64>, said: Option<&str>) -> String {
    format!(
        "Nothing has answered{} through {CHARGER_REOPENS} openings of the adapter{}: a battery charger or maintainer \
         is the likely cause, not the engine running, so this is taken as the vehicle asleep",
        said.map(|s| format!(" ({s})")).unwrap_or_default(),
        volts
            .map(|v| format!(" with the battery at {v:.1} V"))
            .unwrap_or_default()
    )
}

/// What a recording is made from.
pub struct Plan {
    /// The standard values the vehicle offers (`j1979::supported`): the fast ones every sweep, the rest in turn.
    pub offered: Vec<u8>,
    /// The adapter as it names itself (`Link::adapter`), for the file's first line.
    pub adapter: String,
    /// What the link reaches in place of a vehicle, when it reaches none (`Link::stand_in`), for the file's
    /// `# stand-in:` line: a drive of the simulated vehicle or of a replayed capture is no vehicle's drive.
    pub stand_in: Option<crate::link::StandIn>,
    /// The vehicle's module data in the rotation, when a set was chosen for it.
    pub modules: Option<Modules>,
    /// A GPS receiver followed, its columns after the values (only in the file). One that does not open is gone without
    /// (said in `gps_missing` and the file's `# gps:` line) rather than stopping the recording: a missing GPS never holds
    /// a drive up (ICA-234).
    pub gps: Option<String>,
    /// A phone's accelerometer followed (`accel`), and how it is mounted: a file of its own beside each part's.
    pub accel: Option<(String, Option<crate::accel::Mount>)>,
    /// Why the recording settings (`recsettings`, where the GPS is chosen) did not read, when no GPS was named for this
    /// recording and they did not: said at the start and in the `# gps:` line, never taken for "none chosen".
    pub settings_error: Option<String>,
    /// Where the files go (~/Documents/Icarus/logs: `drivelog::folders`).
    pub dir: PathBuf,
    /// Keep the computer from sleeping (the lid closed included) while recording (false in tests).
    pub keep_awake: bool,
    /// The VIN read when it started: connecting again to another vehicle ends the recording.
    pub vin: Option<String>,
    /// The name of the vehicle's garage folder (`garage::folder_label`: "2017 Toyota Tacoma 3.5L V6", never the VIN), for
    /// the file's `# vehicle:` line, so the shared logs folder's drives can be told apart by vehicle.
    pub vehicle: Option<String>,
    /// Gives the `# fuel:` line (`fuel::source`: the tank the drive runs on, from the vehicle's fuel log), asked again as
    /// each part file begins, so a fill-up logged during a stop for fuel names the tank the next part runs on.
    pub fuel: Option<crate::fuel::FuelSource>,
    /// The file's `# calibration:` line, in every part (ICA-113): the calibration IDs and verification numbers the
    /// vehicle's modules reported when it was connected to, what was not read said (`calibration::read_and_keep`'s
    /// line: read once at connect, not again here); None: no line.
    pub calibration: Option<String>,
}

/// What one sweep did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sweep {
    /// Every standard value read, for the live view: (PID, value).
    pub values: Vec<(u8, f64)>,
    /// The other values in the same answers (ICA-300): (PID, them).
    pub others: Vec<(u8, Vec<crate::j1979_parts::Value>)>,
    /// A row was written.
    pub row: bool,
    /// Engine speed, when it was read.
    pub rpm: Option<f64>,
    /// A new part file began with this sweep (the engine started again).
    pub new_part: Option<PathBuf>,
    /// The part being written was closed with this sweep, and why: a stop that lasted the recorder's close time
    /// (ICA-180, `Recorder::start_closing`).
    pub closed: Option<(PathBuf, Stop)>,
    /// The new part (`new_part`) begins after a part closed for this stop, ended this way (ICA-180).
    pub resumed: Option<(Stop, Ended)>,
    /// What to say: a value no longer read, a module request dropped.
    pub notes: Vec<String>,
    /// How fast it records, said once after the first `RATE_AFTER_S` (ICA-218): the rows a second and how often the watched
    /// module values came.
    pub rate: Option<String>,
}

impl Sweep {
    /// Whether the engine runs, when engine speed was read.
    pub fn running(&self) -> Option<bool> {
        self.rpm.map(|r| r >= RUNNING_RPM)
    }
}

/// Why a recording that closes its file through a stop (`Recorder::start_closing`, ICA-180) closed one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// The engine under `RUNNING_RPM` with the vehicle standing (under 1 km/h).
    Engine,
    /// Nothing answering: the vehicle or the adapter asleep (the window parked).
    Silent,
    /// The adapter gone (dropped, unplugged, out of range).
    NoAdapter,
}

impl Stop {
    /// What lasted, in words: "the engine has been stopped (the vehicle standing)".
    pub fn words(self) -> &'static str {
        match self {
            Stop::Engine => "the engine has been stopped (the vehicle standing)",
            Stop::Silent => "nothing has answered (the vehicle or the adapter asleep)",
            Stop::NoAdapter => "the adapter has been gone",
        }
    }

    /// What ended it, in words, for the next part's header and what is said: "the engine started after a stop", "the
    /// adapter came back, the vehicle moving".
    pub fn ended_by(self, by: Ended) -> String {
        let now = match by {
            Ended::Engine => "the engine running",
            Ended::Moved => "the vehicle moving",
        };
        match (self, by) {
            (Stop::Engine, Ended::Engine) => "the engine started after a stop".into(),
            (Stop::Engine, Ended::Moved) => "the vehicle moved after a stop".into(),
            (Stop::Silent, _) => format!("the vehicle answered again after a silence, {now}"),
            (Stop::NoAdapter, _) => format!("the adapter came back, {now}"),
        }
    }
}

/// What ended a stop (ICA-180): the engine running, or the vehicle moving with it under running speed (a hybrid on its
/// battery).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ended {
    Engine,
    Moved,
}

/// A listening GPS source's state is said in a recording's notes only once a change has held `GPS_NOTE_HOLD`, and at
/// most once each `GPS_NOTE_GAP` (ICA-242 review: a peer connecting and dropping over and over would fill the notes).
pub const GPS_NOTE_HOLD: Duration = Duration::from_secs(2);
pub const GPS_NOTE_GAP: Duration = Duration::from_secs(10);

/// What a recording last said about a listening GPS source (connected, with a fix), the change waiting to hold, and
/// when the last note went out.
#[derive(Debug, Default)]
struct GpsNews {
    said: Option<(bool, bool)>,
    pending: Option<((bool, bool), Instant)>,
    noted: Option<Instant>,
}

impl GpsNews {
    /// The state is `now` at `at`: whether to say it now. The first state seen is the one the start already said.
    fn see(&mut self, now: (bool, bool), at: Instant) -> bool {
        let Some(said) = self.said else {
            self.said = Some(now);
            return false;
        };
        if now == said {
            self.pending = None;
            return false;
        }
        let since = match self.pending {
            Some((p, t)) if p == now => t,
            _ => {
                self.pending = Some((now, at));
                at
            }
        };
        if at.duration_since(since) < GPS_NOTE_HOLD
            || self
                .noted
                .is_some_and(|n| at.duration_since(n) < GPS_NOTE_GAP)
        {
            return false;
        }
        self.said = Some(now);
        self.pending = None;
        self.noted = Some(at);
        true
    }
}

/// A drive being recorded.
pub struct Recorder {
    /// Read every sweep, and the rest two at a time in turn.
    pub fast: Vec<u8>,
    pub rest: Vec<u8>,
    rest_at: usize,
    /// Whether the vehicle offers barometric pressure (read on its own schedule, `BARO_EVERY_S`), and when it was last asked.
    baro_offered: bool,
    baro_asked: Option<f64>,
    /// Whether PID 33 has answered yet: until it has, it is asked every `BARO_RETRY_S`, after that every `BARO_EVERY_S`.
    baro_heard: bool,
    unanswered: prune::Unanswered,
    modules: Option<Modules>,
    gps: Option<gps::Follower>,
    /// The accelerometer followed, or why the one asked for is not; what to say of the file of a part just closed.
    accel: Option<Result<crate::accel::Follower, String>>,
    accel_said: Vec<String>,
    /// The standard columns, in order.
    pids: Vec<u8>,
    /// The module columns: (item, value id), then the raw answers (one per item).
    value_cols: Vec<(usize, String)>,
    names: Vec<String>,
    /// The columns of the other values in the standard answers (ICA-300): (PID, name), and where they begin.
    other_cols: Vec<(u8, &'static str)>,
    others_at: usize,
    /// The column of the elevation estimated from barometric pressure (ICA-243), when the vehicle offers PID 33, and the
    /// latest reading (kPa, when): PID 33 is read every `BARO_EVERY_S`, so a row uses the last one within `BARO_HOLD_S`.
    baro_col: Option<usize>,
    baro: Option<(f64, f64)>,
    head: Vec<String>,
    dir: PathBuf,
    stamp: String,
    part_no: u32,
    part: Option<Part>,
    /// Rows written, every part.
    pub rows: usize,
    /// The parts closed so far.
    pub closed: Vec<PathBuf>,
    /// The engine ran in this part, and stopped since.
    ran: bool,
    stopped: bool,
    pub vin: Option<String>,
    /// Kept while recording, a part closed for a stop included: the computer does not sleep (a lid closed at a stop
    /// for fuel would suspend it, and the rest of the trip would be lost).
    _awake: Option<crate::power_guard::Inhibit>,
    /// Why the computer could not be kept awake, when it could not (said once, when the recording starts).
    pub awake_missing: Option<String>,
    /// Why the GPS asked for is not followed, when it is not (it did not open), or why none could be chosen (the
    /// recording settings did not read, `Plan::settings_error`).
    pub gps_missing: Option<String>,
    /// A listening GPS source's changes, said sparingly (ICA-242).
    gps_heard: GpsNews,
    /// The first row's time and the rows before it, and whether the rows-per-second line was said (ICA-218).
    rate_from: Option<(f64, usize)>,
    rate_said: bool,
    /// After how long (`RATE_AFTER_S`; shorter in tests).
    rate_after: f64,
    /// The `# fuel:` line's source, asked as each part begins (ICA-211).
    fuel: Option<crate::fuel::FuelSource>,
    /// Close the part being written once a stop has lasted this long (seconds), and begin the next when it ends
    /// (ICA-180: `start_closing`); None: a part stays open through a stop, as `icarus record`'s does (its `--auto` ends
    /// the drive at `Config::off_after` instead).
    close_after: Option<f64>,
    /// The stop going on: since when, and what it is now.
    stop: Option<(f64, Stop)>,
    /// The part was closed for this stop, and the next begins when it ends.
    resting: Option<Stop>,
    /// Seconds with the engine running so far, and the last sweep's time (`silent::MIN_RUNNING_S`).
    running_s: f64,
    swept: Option<f64>,
    /// The last sweep had values: no answer right after it is not taken for the vehicle asleep.
    answering: bool,
    /// What the adapter said in place of an answer, since the vehicle last answered ("CAN ERROR", "NO DATA").
    silence: Option<String>,
    /// The battery at the charging level is a charger's (`Reopens::charger`, ICA-237): no answer then is the vehicle
    /// asleep, not `SweepError::Running`.
    charger: bool,
}

impl Recorder {
    /// Starts a recording: its first part is created at once (`dir` made if needed). A GPS source that does not open is
    /// gone without, and said (`gps_start`, the `# gps:` line); one that opens is given up to `GPS_FIX_WAIT` for a fix.
    pub fn start(plan: Plan) -> Result<Recorder, String> {
        Recorder::start_pruning(plan, prune::WATCH_S)
    }

    /// `start`, with a value read in turn that never answers in its first `prune_after` seconds no longer asked (ICA-87).
    pub fn start_pruning(plan: Plan, prune_after: f64) -> Result<Recorder, String> {
        let mut r = Recorder::made(plan, prune_after)?;
        r.next_part(None)?;
        Ok(r)
    }

    /// A recording that closes its file through a stop (ICA-180: the window's Record drive): `start_pruning`, but its
    /// first part is made with the first row the vehicle answers (no file of a header alone for a vehicle that never
    /// answered), and a part is closed once a stop has lasted `after`: nothing answering (`Stop::Silent`), the adapter
    /// gone (`idle` with `Stop::NoAdapter`), or the engine under `RUNNING_RPM` with the vehicle standing
    /// (`Stop::Engine`; a hybrid moving on its battery is no stop). The next part begins when the stop ends: something
    /// answers again, and the engine runs or the vehicle moves. The computer is kept awake for the whole recording, a
    /// part closed for a stop included.
    pub fn start_closing(
        plan: Plan,
        prune_after: f64,
        after: Duration,
    ) -> Result<Recorder, String> {
        let mut r = Recorder::made(plan, prune_after)?;
        r.close_after = Some(after.as_secs_f64());
        Ok(r)
    }

    /// The recorder `plan` makes, with no part yet (the computer kept awake from now on, when the plan says so).
    fn made(plan: Plan, prune_after: f64) -> Result<Recorder, String> {
        let (awake, awake_missing) = if plan.keep_awake {
            match crate::power_guard::Inhibit::recording("Recording a drive") {
                Ok(i) => (Some(i), None),
                Err(e) => (
                    None,
                    Some(format!(
                        "{e}: recording anyway, but the computer may sleep (the lid closed) and stop it"
                    )),
                ),
            }
        } else {
            (None, None)
        };
        let mut gps_missing = plan
            .settings_error
            .as_ref()
            .filter(|_| plan.gps.is_none())
            .map(|e| {
                format!("the recording settings did not read ({e}), so no GPS is followed: recording without positions")
                    .replace(['\r', '\n'], " ")
            });
        let gps = match plan.gps.as_deref().map(gps::Follower::start).transpose() {
            Ok(g) => g,
            Err(e) => {
                gps_missing = Some(
                    format!(
                        "the GPS ({}) did not open ({e}): recording without positions",
                        plan.gps.as_deref().unwrap_or("")
                    )
                    .replace(['\r', '\n'], " "),
                );
                None
            }
        };
        // a receiver with a fix gives one a second: a moment for the first, so the start says whether there is one
        if let Some(g) = &gps {
            g.fix_within(GPS_FIX_WAIT);
        }
        let (fast, mut rest) = drive_set(&plan.offered);
        let pids: Vec<u8> = fast
            .iter()
            .chain(&rest)
            .copied()
            .filter(|p| j1979::pid(*p).is_some())
            .collect();
        // barometric pressure has its own schedule: out of the turn (and so out of the pruning)
        let baro_offered = rest.contains(&BARO_PID);
        rest.retain(|p| *p != BARO_PID);
        let mut names: Vec<String> = pids
            .iter()
            .filter_map(|p| j1979::pid(*p))
            .map(|d| format!("{} [{}]", d.name, d.unit))
            .collect();
        let mut head = vec![drivelog::adapter_line(&plan.adapter)];
        head.extend(plan.stand_in.map(drivelog::stand_in_line));
        if let Some(v) = plan
            .vehicle
            .as_deref()
            .map(str::trim)
            .filter(|v| !v.is_empty())
        {
            head.push(format!("# vehicle: {}", v.replace(['\r', '\n'], " ")));
        }
        let mut value_cols = Vec::new();
        if let Some(md) = &plan.modules {
            let mut unsure = Vec::new();
            for i in 0..md.items.len() {
                let (m, r) = md.item(i);
                for v in r.values.iter().filter(|v| !v.hidden) {
                    value_cols.push((i, v.id.clone()));
                    names.push(value_name(m, r, &v.name, &v.unit));
                    if not_known_right(m, r, &v.id, md.scope.year, &md.checked) {
                        unsure.extend(names.last().cloned());
                    }
                }
            }
            head.push(module_line(md.set_name(), md.scope.year));
            head.extend(drivelog::unverified_line(&unsure));
        }
        // the tune this drive ran on (ICA-113): the calibration IDs and verification numbers, never the VIN
        head.extend(
            plan.calibration
                .as_deref()
                .map(|l| l.replace(['\r', '\n'], " ")),
        );
        if gps.is_some() {
            names.extend(gps::COLUMNS.iter().map(|c| c.to_string()));
        }
        // the elevation estimated from the vehicle's barometric pressure: its own column beside the GPS ones
        let baro_col = pids.contains(&0x33).then(|| {
            names.push(gps::BARO_ELEVATION_COLUMN.to_string());
            names.len() - 1
        });
        // the other values the answers hold (ICA-300), a column each, fitted or not: which are there is only known once
        // the vehicle answers, and the header is written before
        let others_at = names.len();
        let mut other_cols = Vec::new();
        for p in &pids {
            for (name, unit) in crate::j1979_parts::columns(*p) {
                other_cols.push((*p, name));
                names.push(format!("{name} [{unit}]"));
            }
        }
        if let Some(md) = &plan.modules {
            for i in 0..md.items.len() {
                let (m, r) = md.item(i);
                names.push(raw_name(m, r));
            }
        }
        Ok(Recorder {
            fast,
            rest,
            rest_at: 0,
            unanswered: prune::Unanswered::new(prune_after),
            modules: plan.modules,
            gps,
            accel: plan
                .accel
                .map(|(spec, mount)| crate::accel::Follower::start(&spec, mount)),
            accel_said: Vec::new(),
            pids,
            value_cols,
            names,
            other_cols,
            others_at,
            baro_col,
            baro: None,
            baro_offered,
            baro_asked: None,
            baro_heard: false,
            head,
            dir: plan.dir,
            stamp: stamp(),
            part_no: 0,
            part: None,
            rows: 0,
            closed: Vec::new(),
            ran: false,
            stopped: false,
            vin: plan.vin,
            _awake: awake,
            awake_missing,
            gps_missing,
            gps_heard: GpsNews::default(),
            rate_from: None,
            rate_said: false,
            rate_after: RATE_AFTER_S,
            fuel: plan.fuel,
            close_after: None,
            stop: None,
            resting: None,
            running_s: 0.0,
            swept: None,
            answering: false,
            silence: None,
            charger: false,
        })
    }

    /// What the recording says about its GPS as it starts (ICA-234): the line, and a notice's title when it is worth one
    /// (no GPS where one was chosen, or no fix yet).
    pub fn gps_start(&self) -> (String, Option<&'static str>) {
        match (&self.gps, &self.gps_missing) {
            (_, Some(w)) => (format!("Note: {w}."), Some("Recording without GPS")),
            (Some(g), None) if g.fixed() => (
                format!(
                    "GPS: {}, with a fix: positions, elevation and GPS speed are recorded.",
                    g.said_now()
                ),
                None,
            ),
            (Some(g), None) => (
                format!(
                    "Note: the GPS ({}) has no fix yet: its columns stay empty until it has one (it needs a view of \
                     the sky).",
                    g.said_now()
                ),
                Some("GPS without a fix"),
            ),
            (None, None) => (
                "GPS: none chosen, so this recording has no positions (the window's GPS setting, or --gps SOURCE, \
                 chooses one)."
                    .into(),
                None,
            ),
        }
    }

    /// What the recording says about measured acceleration as it starts, when it was asked for.
    pub fn accel_start(&self) -> Option<String> {
        Some(match self.accel.as_ref()? {
            Ok(a) => format!(
                "Acceleration: {}, mounted {}: every sample goes into the {} folder beside the drive.",
                a.said,
                a.mount_words(),
                crate::accel::FOLDER
            ),
            Err(e) => format!("Note: no acceleration is recorded: {e}."),
        })
    }

    /// Closes the acceleration file of the part being written, if any.
    fn end_accel(&mut self) {
        if let Some(Ok(a)) = &self.accel {
            self.accel_said.extend(a.end());
        }
    }

    /// What to say of the acceleration files closed since the last call.
    pub fn take_accel_said(&mut self) -> Vec<String> {
        std::mem::take(&mut self.accel_said)
    }

    /// ICA-242: a listening GPS source (`listen`) that connects, drops, or gains or loses its fix while recording, said
    /// once each time it changes; nothing for any other source.
    fn gps_news(&mut self) -> Option<String> {
        let g = self.gps.as_ref()?;
        let now = (g.listen_connected()?, g.fixed());
        self.gps_heard.see(now, Instant::now()).then(|| {
            format!(
                "GPS: {}, {}.",
                g.said_now(),
                if now.1 { "with a fix" } else { "no fix" }
            )
        })
    }

    /// A part's `# gps:` line (ICA-234): the GPS followed and whether it has a fix as the part begins, that it did not
    /// open, or that none was chosen.
    fn gps_line(&self) -> String {
        let line = match (&self.gps, &self.gps_missing) {
            (_, Some(w)) => format!("# gps: {w}"),
            (Some(g), None) if g.fixed() => format!(
                "# gps: {}: positions, elevation and GPS speed in its columns",
                g.said_now()
            ),
            (Some(g), None) => format!(
                "# gps: {}: no fix as this part began, its columns empty until one comes",
                g.said_now()
            ),
            (None, None) => "# gps: none chosen: no positions in this recording".into(),
        };
        line.replace(['\r', '\n'], " ")
    }

    /// What to say about the watched module values when the recording starts (`Modules::watch_lines`); nothing without
    /// module data.
    pub fn watch_lines(&self) -> Vec<String> {
        self.modules
            .as_ref()
            .map(Modules::watch_lines)
            .unwrap_or_default()
    }

    /// How many values each row holds (standard and module values).
    pub fn values(&self) -> usize {
        self.pids.len() + self.value_cols.len()
    }

    /// What the gates kept out of the module data, in words.
    pub fn left_out(&self) -> &[String] {
        self.modules.as_ref().map_or(&[][..], |m| &m.left_out)
    }

    /// Whether each part's `# fuel:` line comes from the vehicle's fuel log (the plan gave it a source).
    pub fn follows_fuel_log(&self) -> bool {
        self.fuel.is_some()
    }

    /// The part being written.
    pub fn path(&self) -> Option<&Path> {
        self.part.as_ref().map(|p| p.path.as_path())
    }

    /// The file's name, for messages.
    pub fn name(&self) -> String {
        self.path()
            .or(self.closed.last().map(|p| p.as_path()))
            .and_then(|p| p.file_name())
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    /// Ends the part being written (if any) and begins the next; `after`: the stop a part was closed for before it, and
    /// what ended it. Nothing changes until the new file is made: a part that cannot be closed stays the one written, a
    /// file that cannot be made is tried again at the next row.
    fn next_part(&mut self, after: Option<(Stop, Ended)>) -> Result<PathBuf, String> {
        if let Some(p) = self.part.as_mut() {
            p.finish()?;
        }
        self.end_accel();
        // a pressure read in the last part says nothing about this one
        self.baro = None;
        self.baro_asked = None;
        self.baro_heard = false;
        let no = self.part_no + 1;
        // the file's name says when its rows begin (a recording that waits for its first row: when that came)
        let stamp = if no == 1 { stamp() } else { self.stamp.clone() };
        // a guest's drive is not recorded (ICA-172): asked before each part's file is made
        crate::guest::writes("a recording")?;
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("{}: {e}", self.dir.display()))?;
        let base = if no == 1 {
            format!("drive-{stamp}")
        } else {
            format!("drive-{stamp}-part{no}")
        };
        // never over another file: a second recording in the same second gets a number (up to 100 names)
        let mut n = 1;
        let (path, file) = loop {
            let name = if n == 1 {
                format!("{base}.csv")
            } else {
                format!("{base}-{n}.csv")
            };
            let path = self.dir.join(name);
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(f) => break (path, f),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 100 => n += 1,
                Err(e) => return Err(format!("{}: {e}", path.display())),
            }
        };
        let mut out = std::io::BufWriter::new(file);
        let mut head = self.head.clone();
        // when this part began, in every part: a later part's name carries the first part's stamp
        head.push(format!("# began: {}", began_now()));
        if let Some(line) = self.fuel.as_ref().and_then(|f| f()) {
            head.push(line.replace(['\r', '\n'], " "));
        }
        head.push(self.gps_line());
        match &self.accel {
            None => {}
            Some(Ok(a)) => head.push(format!(
                "# accel: {}, mounted {}: its samples, if any came, in {}/{}",
                a.said,
                a.mount_words(),
                crate::accel::FOLDER,
                crate::accel::file_for(&path)
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
            )),
            Some(Err(e)) => head
                .push(format!("# accel: none in this recording: {e}").replace(['\r', '\n'], " ")),
        }
        if no > 1 {
            head.push(format!(
                "# part {no} of the drive that began in drive-{stamp}.csv ({})",
                after.map_or("the engine started again".into(), |(was, by)| was
                    .ended_by(by))
            ));
        }
        writeln!(
            out,
            "{}\n{}",
            head.join("\n"),
            drivelog::csv_header(&self.names)
        )
        .and_then(|_| out.flush())
        .map_err(|e| format!("{}: {e}", path.display()))?;
        // the new file made: the part before it (finished above) is closed, and this one begins
        if let Some(p) = self.part.take() {
            self.closed.push(p.path);
        }
        self.part = Some(Part {
            path: path.clone(),
            out: Box::new(out),
            t0: None,
        });
        self.part_no = no;
        self.stamp = stamp;
        self.ran = false;
        self.stopped = false;
        Ok(path)
    }

    /// What the adapter said in place of an answer since the vehicle last answered ("CAN ERROR", "NO DATA"), for what
    /// is said of a silence.
    pub fn silence(&self) -> Option<&str> {
        self.silence.as_deref()
    }

    /// Whether the battery at the charging level is a charger's (`Reopens::charger`, ICA-237), for the sweeps from now.
    pub fn set_charger(&mut self, charger: bool) {
        self.charger = charger;
    }

    /// At `t`, a stop of this kind: one a sweep saw, or with no sweep made (`Stop::Silent` while the window is parked,
    /// `Stop::NoAdapter` while the adapter is gone). The stop is noted when it was not already (its kind now the latest),
    /// and with `start_closing` the part being written is closed once it has lasted the close time (the computer still
    /// kept awake). The part's path and why, when it was closed now; a part that cannot be closed (synced) stays the one
    /// written, and the error says why.
    pub fn idle(&mut self, t: f64, why: Stop) -> Result<Option<(PathBuf, Stop)>, String> {
        let since = match &mut self.stop {
            Some((since, was)) => {
                *was = why;
                *since
            }
            None => {
                self.stop = Some((t, why));
                t
            }
        };
        match (self.close_after, self.part.is_some()) {
            (Some(after), true) if t - since >= after => {
                self.part.as_mut().expect("a part").finish()?;
                let p = self.part.take().expect("a part").path;
                self.closed.push(p.clone());
                self.end_accel();
                self.resting = Some(why);
                Ok(Some((p, why)))
            }
            _ => Ok(None),
        }
    }

    /// Closes the recording: the part being written flushed and synced. Every part's path, oldest first.
    pub fn close(mut self) -> Result<Vec<PathBuf>, String> {
        if let Some(p) = self.part.take() {
            self.closed.push(p.close()?);
        }
        if self.running_s >= crate::silent::MIN_RUNNING_S {
            if let Some(m) = &mut self.modules {
                // a file that cannot be written costs only that the next drive asks again: never the drive just recorded
                if let Err(e) = m.keep_silent() {
                    crate::audit::log(&format!("unanswered module data not kept: {e}"));
                }
            }
        }
        Ok(std::mem::take(&mut self.closed))
    }

    /// Seconds between two asks of PID 33 now.
    fn baro_gap(&self) -> f64 {
        if self.baro_heard {
            BARO_EVERY_S
        } else {
            BARO_RETRY_S
        }
    }

    /// One sweep at `t` seconds (any clock that goes on through the recording): the fast values and `extra` (values the
    /// live view wants besides), two of the rest in turn, a module request when one is due; a row written when anything
    /// answered. An adapter error is returned as it is (the caller tries again, or opens the adapter again): nothing is
    /// written for that sweep. No answer at all (NO DATA, UNABLE TO CONNECT, a CAN error: the vehicle asleep,
    /// `ObdError::is_silence`) is a sweep with nothing in it, not an error. A file that cannot be made or written is
    /// `SweepError::File`.
    pub fn sweep(
        &mut self,
        link: &mut dyn Link,
        extra: &[u8],
        t: f64,
    ) -> Result<Sweep, SweepError> {
        let mut ask = self.fast.clone();
        for p in extra {
            if !ask.contains(p) {
                ask.push(*p);
            }
        }
        // barometric pressure: on its own slow schedule, one request more in the sweep it falls due
        if self.baro_offered
            && !ask.contains(&BARO_PID)
            && self
                .baro_asked
                .is_none_or(|a| !(0.0..self.baro_gap()).contains(&(t - a)))
        {
            ask.push(BARO_PID);
        }
        let baro_sent = ask.contains(&BARO_PID);
        let mut turn = Vec::new();
        for _ in 0..self.rest.len().min(2) {
            let p = self.rest[self.rest_at % self.rest.len()];
            self.rest_at += 1;
            if !ask.contains(&p) {
                ask.push(p);
                turn.push(p);
            }
        }
        let mut s = Sweep::default();
        let mut others = Vec::new();
        match j1979::read_many_with(link, &ask, &mut others) {
            Ok(all) => {
                for (pid, r) in all {
                    if let Some(x) = preferred(&r) {
                        s.values.push((pid, x.value));
                    }
                    let o = crate::j1979_parts::preferred(&others, pid);
                    if !o.is_empty() {
                        s.others.push((pid, o.to_vec()));
                    }
                }
            }
            // NO DATA is the vehicle asleep; CAN ERROR or UNABLE TO CONNECT is too, unless the engine is shown running
            // (it answered the sweep before, or the battery is at the charging level and not taken for a charger's):
            // then the adapter is in trouble
            Err(e) if e.is_silence() => {
                self.silence = Some(said_by_adapter(&e));
                if !matches!(e, ObdError::NoData) {
                    let volts = link.voltage();
                    let was = std::mem::take(&mut self.answering);
                    if was || (!self.charger && volts.is_some_and(|v| v >= running_volts())) {
                        return Err(SweepError::Running { volts, error: e });
                    }
                }
            }
            Err(e) => return Err(e.into()),
        }
        // asked once the sweep went through (an adapter error returned above leaves it due again at the next sweep)
        if baro_sent {
            self.baro_asked = Some(t);
            self.baro_heard |= s.values.iter().any(|v| v.0 == BARO_PID);
        }
        if !s.values.is_empty() {
            self.answering = true;
            self.silence = None;
        } else {
            self.answering = false;
        }
        s.rpm = s.values.iter().find(|v| v.0 == 0x0C).map(|v| v.1);
        // (a gap of more than a few seconds is a stop or a lost link, not driving)
        if let Some(last) = self.swept.replace(t) {
            if s.running() == Some(true) && (0.0..5.0).contains(&(t - last)) {
                self.running_s += t - last;
            }
        }
        s.notes.extend(self.gps_news());
        s.notes.append(&mut self.accel_said);
        // a value read in turn that never answered in the first minute is no longer asked (ICA-87)
        if !turn.is_empty() {
            let answered: Vec<u8> = (s.values.iter().map(|v| v.0))
                .chain(s.others.iter().map(|o| o.0))
                .collect();
            self.unanswered.see(t, &turn, &answered);
            if let Some(gone) = self.unanswered.decide(t).filter(|g| !g.is_empty()) {
                self.rest.retain(|p| !gone.contains(p));
                let names: Vec<String> = gone
                    .iter()
                    .map(|p| match j1979::pid(*p) {
                        Some(d) => format!("PID {p:02X} ({})", d.name),
                        None => format!("PID {p:02X}"),
                    })
                    .collect();
                s.notes.push(format!(
                    "Recording: {} never answered in the first minute and is no longer read (its column stays empty)",
                    names.join(", ")
                ));
            }
        }
        if self.close_after.is_some() {
            // ICA-180: a stop that lasts closes the part; one that ends begins the next. A stop ends only on the engine
            // running or the vehicle moving as read: a sweep that did not read the speed ends none (no chain of tiny
            // parts from a missed reading)
            let kmh = s.values.iter().find(|v| v.0 == 0x0D).map(|v| v.1);
            let by = if s.running() == Some(true) {
                Some(Ended::Engine)
            } else if kmh.is_some_and(|k| k >= 1.0) {
                Some(Ended::Moved)
            } else {
                None
            };
            let engine_stop =
                matches!(self.stop, Some((_, Stop::Engine))) || self.resting == Some(Stop::Engine);
            let stop = if s.values.is_empty() {
                Some(Stop::Silent)
            } else if by.is_some() {
                None
            } else if s.running() == Some(false) || engine_stop || self.resting.is_some() {
                Some(Stop::Engine)
            } else {
                None
            };
            match (stop, by) {
                (Some(why), _) => s.closed = self.idle(t, why).map_err(SweepError::File)?,
                (None, by) => {
                    self.stop = None;
                    if let (Some(was), Some(by)) = (self.resting, by) {
                        s.new_part =
                            Some(self.next_part(Some((was, by))).map_err(SweepError::File)?);
                        self.resting = None;
                        s.resumed = Some((was, by));
                    }
                }
            }
        } else {
            // the engine started again after it stopped in this part: a new part, one per ignition cycle
            match s.running() {
                Some(true) if self.ran && self.stopped => {
                    let p = self.next_part(None).map_err(SweepError::File)?;
                    s.new_part = Some(p);
                    self.ran = true;
                }
                Some(true) => self.ran = true,
                Some(false) if self.ran => self.stopped = true,
                _ => {}
            }
        }
        // the module requests: one in turn when due, then the watched ones (ICA-218), within the sweep's budget (only while
        // the vehicle answers)
        let module = match self.modules.as_mut() {
            Some(m) if !s.values.is_empty() => m.phase(link, &mut s.notes),
            _ => Vec::new(),
        };
        let mut cells = vec![Cell::Empty; self.names.len()];
        for (pid, v) in &s.values {
            if let Some(i) = self.pids.iter().position(|p| p == pid) {
                cells[i] = Cell::Num(*v);
            }
        }
        for (pid, vs) in &s.others {
            for v in vs {
                if let Some(i) = (self.other_cols.iter()).position(|c| *c == (*pid, v.name)) {
                    cells[self.others_at + i] = Cell::Num(v.value);
                }
            }
        }
        if let Some(c) = self.baro_col {
            if let Some((_, kpa)) = s.values.iter().find(|v| v.0 == 0x33) {
                self.baro = Some((*kpa, t));
            }
            if let Some(h) = self
                .baro
                .filter(|(_, at)| t - at <= BARO_HOLD_S)
                .and_then(|(kpa, _)| gps::elevation_from_pressure_m(kpa))
            {
                // no "-0.0": a height that rounds to zero is zero
                let h = if h.abs() < 0.05 { 0.0 } else { h };
                cells[c] = Cell::Text(format!("{h:.1}"));
            }
        }
        let mut wrote_module = false;
        for (item, data) in module
            .iter()
            .filter_map(|(i, o)| Some((i, o.as_ref().ok()?)))
        {
            let Some(md) = &self.modules else { break };
            let (_, r) = md.item(*item);
            if let Outcome::Values(vs) = moddata::decode_all(r, data, md.scope.year) {
                for (c, (it, id)) in self.value_cols.iter().enumerate() {
                    if it != item {
                        continue;
                    }
                    if let Some(v) = vs.iter().find(|v| &v.id == id) {
                        cells[self.pids.len() + c] = match &v.shown {
                            Shown::Number(x) => Cell::Num(*x),
                            Shown::State(t) | Shown::Text(t) | Shown::Hex(t) => {
                                Cell::Text(t.clone())
                            }
                            Shown::NoReading => Cell::Empty,
                        };
                    }
                }
            }
            // the answer as it came, whether or not it decodes: a set improved later reads it again
            let raw_at = self.names.len() - md.items.len() + item;
            cells[raw_at] = Cell::Text(hex(data));
            wrote_module = true;
        }
        if s.values.is_empty() && !wrote_module {
            return Ok(s);
        }
        if let Some(g) = &self.gps {
            let at = self.pids.len() + self.value_cols.len();
            for (k, v) in g.cells().iter().enumerate() {
                if let Some(v) = v {
                    cells[at + k] = Cell::Text(gps::cell_text(k, *v));
                }
            }
        }
        // a recording that waits for its first row (`start_closing`) makes its first part now, and a stop going on counts
        // from it
        if self.part_no == 0 {
            s.new_part = Some(self.next_part(None).map_err(SweepError::File)?);
            if let Some((since, _)) = &mut self.stop {
                *since = t;
            }
        }
        let Some(part) = self.part.as_mut() else {
            return Ok(s);
        };
        if let (None, Some(Ok(a))) = (part.t0, &self.accel) {
            a.begin(&part.path, Instant::now());
        }
        let t0 = *part.t0.get_or_insert(t);
        let line: Vec<String> = cells.iter().map(cell_text).collect();
        writeln!(part.out, "{:.2},{}", t - t0, line.join(","))
            .and_then(|_| part.out.flush())
            .map_err(|e| SweepError::File(format!("{}: {e}", part.path.display())))?;
        self.rows += 1;
        s.row = true;
        // once, after the first RATE_AFTER_S: how fast it records, and how often the watched values came (ICA-218)
        let from = *self.rate_from.get_or_insert((t, self.rows - 1));
        if !self.rate_said && t - from.0 >= self.rate_after {
            self.rate_said = true;
            s.rate = Some(self.rate_line(t - from.0, self.rows - from.1));
        }
        Ok(s)
    }

    /// The rows-per-second line: `rows` in `secs`, and how often the watched module values answered.
    fn rate_line(&self, secs: f64, rows: usize) -> String {
        let rate = rows as f64 / secs;
        let watched = match self.modules.as_ref().and_then(|m| m.watched_every(secs)) {
            None => String::new(),
            Some((_, b)) if b.is_infinite() => {
                "; a watched module value has not answered yet".to_string()
            }
            Some((a, b)) if b - a < 0.05 => format!("; the watched module values every {a:.1} s"),
            Some((a, b)) => format!("; the watched module values every {a:.1} to {b:.1} s"),
        };
        format!("Recording at {rate:.1} rows a second (the first {secs:.0} s){watched}.")
    }
}

/// Whether the value `id` of request `r` is not known to be right on the vehicle (ICA-277): its set marks it unverified for
/// the model year, and it is not among those `checked` there.
fn not_known_right(
    m: &ModuleDef,
    r: &RequestDef,
    id: &str,
    year: Option<u16>,
    checked: &State,
) -> bool {
    moddata::unverified(r, year) && checked.checked(moddata::place(m), r, id).is_none()
}

/// The `# module data:` line: the set and the model year its answers were decoded for.
fn module_line(set: &str, year: Option<u16>) -> String {
    format!(
        "# module data: set {set}{}; each request's answer is kept in its \"answer [hex]\" column (icarus record redecode)",
        year.map(|y| format!(", model year {y}")).unwrap_or_default()
    )
}

/// The set and model year a recording's `# module data:` line names.
pub fn module_data_of(text: &str) -> Option<(String, Option<u16>)> {
    let l = text
        .lines()
        .take_while(|l| l.starts_with('#'))
        .find_map(|l| l.strip_prefix("# module data: set "))?;
    let head = l.split(';').next()?;
    let (set, year) = match head.split_once(", model year ") {
        Some((s, y)) => (s, y.trim().parse().ok()),
        None => (head, None),
    };
    Some((set.trim().to_string(), year))
}

/// Splits a CSV line on commas outside double quotes (quotes dropped), as drivelog reads it.
fn split(line: &str) -> Vec<String> {
    let mut out = vec![];
    let (mut cur, mut quoted) = (String::new(), false);
    for c in line.chars() {
        match c {
            '"' => quoted = !quoted,
            ',' if !quoted => out.push(std::mem::take(&mut cur)),
            _ => cur.push(c),
        }
    }
    out.push(cur);
    out
}

/// A recording decoded again with `modules` (an improved set) for model year `year` (None: the year its `# module data:`
/// line names): each module request's columns rebuilt from its raw answers, everything else kept as it was. A request
/// the new set no longer has keeps its old columns. The `# unverified:` line is made anew: a rebuilt column is in it when
/// the new set marks its value so and it is not among those `checked` on the vehicle, a kept one when it was before
/// (ICA-277). The new file's text; the old file is not touched.
pub fn redecode(
    text: &str,
    modules: &[ModuleDef],
    year: Option<u16>,
    checked: &State,
) -> Result<String, String> {
    let year = year.or_else(|| module_data_of(text).and_then(|m| m.1));
    let mut lines = text.lines();
    let mut head: Vec<String> = Vec::new();
    let header = loop {
        let l = lines.next().ok_or("the file has no header")?;
        if l.starts_with('#') {
            head.push(l.to_string());
        } else {
            break split(l);
        }
    };
    if header.first().map(|h| h.trim()) != Some("time_s") {
        return Err("not a drive recording (no time_s column)".into());
    }
    // each raw column, and the request of the new set it belongs to
    struct Raw<'a> {
        col: usize,
        key: String,
        req: Option<(&'a ModuleDef, &'a RequestDef)>,
    }
    let mut raws: Vec<Raw> = Vec::new();
    for (i, h) in header.iter().enumerate() {
        let Some(key) = h.trim().strip_suffix(" answer [hex]") else {
            continue;
        };
        let req = modules.iter().find_map(|m| {
            let label = m.module.label();
            let rest = key.strip_prefix(&label)?.strip_prefix(' ')?;
            m.requests
                .iter()
                .find(|r| {
                    r.label() == rest
                        && match year {
                            Some(y) if !r.years.is_empty() => {
                                icarus_core::moddata::year_in(&r.years, y)
                            }
                            _ => true,
                        }
                })
                .map(|r| (m, r))
        });
        raws.push(Raw {
            col: i,
            key: key.to_string(),
            req,
        });
    }
    if raws.is_empty() {
        return Err("this recording kept no module answers (it was made without module data, or before ICA-44)".into());
    }
    let label_of = |key: &str| -> Option<(String, String)> {
        let (m, r) = key.split_once(' ')?;
        Some((m.to_string(), r.to_string()))
    };
    // the old value columns of each request the new set decodes are left out; the new ones go where the first was
    let decoded: Vec<&Raw> = raws.iter().filter(|r| r.req.is_some()).collect();
    let is_old_value = |h: &str| decoded.iter().any(|r| h.contains(&format!("({})", r.key)));
    let mut keep: Vec<usize> = Vec::new();
    for (i, h) in header.iter().enumerate() {
        if i == 0 || raws.iter().any(|r| r.col == i) || is_old_value(h.trim()) {
            continue;
        }
        keep.push(i);
    }
    let mut names: Vec<String> = keep.iter().map(|i| header[*i].trim().to_string()).collect();
    let mut unsure = drivelog::unverified_in(text);
    unsure.retain(|n| names.contains(n));
    for r in &decoded {
        let (label, _) = label_of(&r.key).unwrap_or_default();
        let (m, req) = r.req.unwrap();
        for v in req.values.iter().filter(|v| !v.hidden) {
            let base = format!("{} ({label} {})", v.name, req.label());
            names.push(if v.unit.is_empty() {
                base
            } else {
                format!("{base} [{}]", v.unit)
            });
            if not_known_right(m, req, &v.id, year, checked) {
                unsure.extend(names.last().cloned());
            }
        }
    }
    names.extend(raws.iter().map(|r| header[r.col].trim().to_string()));
    let mut out = head;
    out.retain(|l| !l.starts_with(drivelog::UNVERIFIED_HEAD));
    let at = out
        .iter()
        .position(|l| l.starts_with("# module data:"))
        .map_or(out.len(), |i| i + 1);
    out.splice(at..at, drivelog::unverified_line(&unsure));
    out.push("# decoded again from its answers with an updated module-data set".into());
    out.push(drivelog::csv_header(&names));
    for l in lines {
        if l.trim().is_empty() {
            continue;
        }
        let f = split(l);
        let get = |i: usize| f.get(i).map(|x| x.trim()).unwrap_or("");
        let mut cells: Vec<String> = vec![get(0).to_string()];
        cells.extend(keep.iter().map(|i| cell_text(&Cell::Text(get(*i).into()))));
        for r in &decoded {
            let (_, req) = r.req.unwrap();
            let data = icarus_core::moddata::parse_hex(get(r.col))
                .ok()
                .filter(|d| !d.is_empty());
            let vs = match data.map(|d| moddata::decode_all(req, &d, year)) {
                Some(Outcome::Values(vs)) => vs,
                _ => Vec::new(),
            };
            for v in req.values.iter().filter(|v| !v.hidden) {
                let c = match vs.iter().find(|x| x.id == v.id).map(|x| &x.shown) {
                    Some(Shown::Number(x)) => Cell::Num(*x),
                    Some(Shown::State(t) | Shown::Text(t) | Shown::Hex(t)) => Cell::Text(t.clone()),
                    _ => Cell::Empty,
                };
                cells.push(cell_text(&c));
            }
        }
        cells.extend(raws.iter().map(|r| get(r.col).to_string()));
        out.push(cells.join(","));
    }
    Ok(out.join("\n") + "\n")
}

// ---------------------------------------------------------------------------------------------------------------------
// The recording loop (`icarus record`)

/// How `run` records.
#[derive(Clone, Debug)]
pub struct Config {
    /// Wait for the engine to run before recording, and end the drive once the engine has been off (or the adapter gone)
    /// for `off_after`; otherwise record from now until stopped.
    pub auto: bool,
    pub off_after: Duration,
    /// Between tries to reach the adapter.
    pub retry: Duration,
    /// Between looks at the engine while waiting for it to start.
    pub idle_every: Duration,
    /// Failed sweeps in a row before the adapter is opened again.
    pub glitches: u32,
    /// The value-pruning watch (`prune::WATCH_S`; shorter in tests).
    pub prune_after: f64,
    /// The adapter held for a charger is opened again as a connection after `held_first`, the wait doubled each time to
    /// `held_most` (`HELD_FIRST`, `HELD_MOST`; shorter in tests). ICA-237.
    pub held_first: Duration,
    pub held_most: Duration,
    /// Waiting for the engine, CAN ERROR going on `waiting_first` has the adapter opened again (a latched CAN side
    /// reset), held when that fails, and again every `waiting_reopen` while it goes on. ICA-237.
    pub waiting_first: Duration,
    pub waiting_reopen: Duration,
    /// The recording lock to hold while a drive is recorded (`reclock::path()` for `icarus record` on a real adapter; a
    /// test's own; None: none, the simulated vehicle's). While another program holds it the run sends nothing onto the
    /// bus and waits for it.
    pub lock: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            auto: false,
            off_after: Duration::from_secs(120),
            retry: Duration::from_secs(5),
            idle_every: Duration::from_secs(1),
            glitches: 3,
            prune_after: prune::WATCH_S,
            held_first: HELD_FIRST,
            held_most: HELD_MOST,
            waiting_first: WAITING_FIRST,
            waiting_reopen: WAITING_REOPEN,
            lock: None,
        }
    }
}

/// `Config::waiting_first` and `waiting_reopen`'s defaults: CAN ERROR for 15 s while waiting for the engine has the
/// adapter opened again, and then every 90 s while it goes on (a drive is not missed for long at its start, a sleeping
/// vehicle costs an opening every minute and a half).
pub const WAITING_FIRST: Duration = Duration::from_secs(15);
pub const WAITING_REOPEN: Duration = Duration::from_secs(90);

/// The battery this far over its reading when CAN ERROR began, waiting for the engine (volts): the engine started, so
/// the adapter is opened again at once. ICA-237.
pub const WAKE_RISE: f64 = 0.5;

/// What the loop needs from outside: the command line gives the real adapter, set and messages; a test its own.
pub trait Driver {
    /// Opens the adapter and sets it up (the vehicle answering).
    fn open(&mut self) -> Result<Box<dyn Link>, String>;
    /// Opens the adapter set up on `protocol` (its number) with nothing sent onto the bus, for a vehicle that answers
    /// nothing even to `open` (ICA-237: `elm::open_quiet`); an adapter that cannot be opened so says why.
    fn open_quiet(&mut self, _protocol: u8) -> Result<Box<dyn Link>, String> {
        Err("this adapter is opened only with the vehicle answering".into())
    }
    /// What a recording on this connection is made from.
    fn plan(&mut self, link: &mut dyn Link) -> Result<Plan, String>;
    /// Why recording must end now (Ctrl+C, SIGTERM), if it must.
    fn stop(&self) -> Option<String>;
    /// A line for the person (the terminal, or the journal for the service).
    fn say(&mut self, line: &str);
    /// What the modules did with each request since the last call (the vehicle's record, ICA-70).
    fn outcomes(&mut self, _vin: Option<&str>, _link: &dyn Link, _o: Vec<crate::record::Outcome>) {}
    /// The wait before the next look at the recording lock another program holds (`LOCK_LOOK`).
    fn lock_wait(&mut self) {
        std::thread::sleep(LOCK_LOOK);
    }
}

/// Records until `d.stop()` says to end (and, with `auto`, drive after drive); every file written, oldest first. The
/// recording in progress is closed however the loop ends.
pub fn run(cfg: &Config, d: &mut dyn Driver, n: &mut Notifier) -> Result<Vec<PathBuf>, String> {
    let clock = Instant::now();
    let secs = || clock.elapsed().as_secs_f64();
    let mut link: Option<Box<dyn Link>> = None;
    let mut rec: Option<Recorder> = None;
    // the recording lock (`reclock`), held from a recording's start to the drive's end, through adapter drops
    let mut lock: Option<crate::reclock::Held> = None;
    // that another program records this vehicle was said (once, until this run records)
    let mut elsewhere_said = false;
    // that the lock could not be taken at all was said (once a run)
    let mut lock_error_said = false;
    let mut written: Vec<PathBuf> = Vec::new();
    let mut last_try: Option<Instant> = None;
    let mut last_err: Option<String> = None;
    let mut last_look: Option<Instant> = None;
    let mut glitches = 0u32;
    let mut last_sweep: Option<Instant> = None;
    // a file error said once, then again only when it changes or clears (a full disk would say it every sweep)
    let mut file_said: Option<String> = None;
    // when the engine was last seen running (or the drive began)
    let mut alive = 0.0f64;
    // ICA-237: the openings of the adapter after it was let go for the engine shown running with nothing answering, the
    // protocol it was on, and whether the link open now is one opened with the vehicle not answering (`open_quiet`)
    let mut reopens = Reopens::new(cfg.held_first, cfg.held_most);
    let mut protocol: Option<u8> = None;
    let mut quiet = false;
    // ICA-237 review: the held adapter's last look at the battery; and, waiting for the engine, since when CAN ERROR has
    // gone on (a latched CAN side is reset by opening the adapter again every `waiting_reopen`), and that a failed
    // opening then holds the adapter as a charger's does
    let mut quiet_look: Option<Instant> = None;
    let mut latched: Option<(Instant, Option<f64>)> = None;
    let mut latched_tries = 0u32;
    let mut hold = false;
    fn finish(
        rec: Option<Recorder>,
        d: &mut dyn Driver,
        n: &mut Notifier,
        written: &mut Vec<PathBuf>,
    ) -> Result<(), String> {
        let Some(mut r) = rec else { return Ok(()) };
        let (rows, name) = (r.rows, r.name());
        r.end_accel();
        for l in r.take_accel_said() {
            d.say(&l);
        }
        let paths = r.close()?;
        n.stopped(rows, &name);
        d.say(&format!(
            "Recording stopped: {rows} rows in {}.",
            paths
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        ));
        written.extend(paths);
        Ok(())
    }
    loop {
        if let Some(why) = d.stop() {
            d.say(&format!("Ending: {why}."));
            break;
        }
        let now = secs();
        if rec.is_some() {
            n.tick(now);
            if cfg.auto && now - alive >= cfg.off_after.as_secs_f64() {
                d.say(&format!(
                    "The engine has not run for {} s (or the adapter is gone): the drive is over.",
                    cfg.off_after.as_secs()
                ));
                finish(rec.take(), d, n, &mut written)?;
                drop(lock.take());
            }
        }
        let Some(l) = link.as_mut() else {
            if last_try.is_none_or(|t| t.elapsed() >= cfg.retry) {
                last_try = Some(Instant::now());
                reopens.tried();
                match d.open() {
                    Ok(mut l) => {
                        d.say(&format!("Connected: {}.", l.adapter()));
                        // a connection made: the vehicle answered it (ICA-237: nothing counted toward a charger)
                        reopens.answered();
                        hold = false;
                        // the same recording goes on only with the same vehicle: another VIN ends it (a new one starts)
                        if let Some(r) = rec.as_ref() {
                            if let Ok(now_vin) = j1979::vin(&mut *l) {
                                if now_vin != r.vin {
                                    d.say(&format!(
                                        "The adapter came back on another vehicle ({}): this recording ends here.",
                                        now_vin.as_deref().unwrap_or("no VIN")
                                    ));
                                    finish(rec.take(), d, n, &mut written)?;
                                    drop(lock.take());
                                }
                            }
                        }
                        link = Some(l);
                        glitches = 0;
                        last_err = None;
                        last_look = None;
                    }
                    // ICA-237: the adapter opened again and again with nothing answering, the battery at the charging
                    // level: a charger's, so the adapter is opened without the vehicle and held, the vehicle taken as
                    // asleep, rather than opened again every few seconds all night
                    Err(e) if (reopens.charger() || hold) && protocol.is_some() => {
                        match protocol.map(|p| d.open_quiet(p)) {
                            Some(Ok(mut l)) => {
                                let volts = l.voltage();
                                if reopens.charger() && reopens.held(secs(), volts) {
                                    d.say(&format!(
                                        "{}: the adapter is held, and the recording goes on when the vehicle answers.",
                                        charger_words(volts, rec.as_ref().and_then(Recorder::silence))
                                    ));
                                }
                                link = Some(l);
                                quiet = true;
                                quiet_look = None;
                                latched = Some((Instant::now(), volts));
                                glitches = 0;
                                last_err = None;
                                last_look = None;
                            }
                            _ => {
                                if last_err.as_ref() != Some(&e) {
                                    d.say(&format!(
                                        "Waiting for the adapter ({e}); trying again every {} s.",
                                        cfg.retry.as_secs()
                                    ));
                                    last_err = Some(e);
                                }
                            }
                        }
                    }
                    Err(e) => {
                        if last_err.as_ref() != Some(&e) {
                            d.say(&format!(
                                "Waiting for the adapter ({e}); trying again every {} s.",
                                cfg.retry.as_secs()
                            ));
                            last_err = Some(e);
                        }
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        // ICA-237 review: the adapter held for a charger is opened again as a connection when the battery rises over the
        // charger's (the engine's charge) or the backed-off wait is over, so an adapter stuck with the engine running is
        // still reset; the battery looked at every `idle_every`
        if quiet
            && reopens.charger()
            && quiet_look.is_none_or(|t: Instant| t.elapsed() >= cfg.idle_every)
        {
            quiet_look = Some(Instant::now());
            let rose = l.voltage().filter(|v| reopens.rose(*v));
            if let Some(v) = rose {
                d.say(&format!(
                    "The battery rose to {v:.1} V, the engine's charge rather than a charger's: opening the adapter \
                     again."
                ));
            }
            if rose.is_some() || reopens.due(secs()) {
                link = None;
                quiet = false;
                last_try = None;
                continue;
            }
        }
        if rec.is_none() {
            // another program records this vehicle (the recording lock is held, ICA-233's fourth review): no request
            // onto the bus at all, a look at the lock each second, and the recording starts once it is free
            // (asked only while this run holds none: its own would answer held)
            if let Some(p) = cfg
                .lock
                .as_deref()
                .filter(|p| lock.is_none() && crate::reclock::held_in(p))
            {
                if !elsewhere_said {
                    elsewhere_said = true;
                    d.say(&format!(
                        "Another program is recording this vehicle (the recording lock, {}, is held): waiting until it \
                         ends.",
                        p.display()
                    ));
                }
                d.lock_wait();
                continue;
            }
            if cfg.auto {
                // waiting for the engine: a look now and then
                if last_look.is_some_and(|t| t.elapsed() < cfg.idle_every) {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
                last_look = Some(Instant::now());
                match j1979::read_many(&mut **l, &[0x0C]) {
                    Ok(v) => {
                        glitches = 0;
                        latched = None;
                        latched_tries = 0;
                        if v.iter().any(|x| !x.1.is_empty()) {
                            reopens.answered();
                            // the vehicle answered the adapter held without it (ICA-237): opened again to read it
                            if std::mem::take(&mut quiet) {
                                d.say(
                                    "The vehicle answered: opening the adapter again to read it.",
                                );
                                link = None;
                                last_try = None;
                                continue;
                            }
                        }
                        let rpm = rpm_of(&v);
                        if rpm.is_none_or(|r| r < RUNNING_RPM) {
                            continue;
                        }
                        d.say(&format!(
                            "The engine runs ({:.0} rpm): recording.",
                            rpm.unwrap_or(0.0)
                        ));
                    }
                    Err(ObdError::NoData) => {
                        latched = None;
                        latched_tries = 0;
                        continue;
                    }
                    // ICA-237: CAN ERROR or UNABLE TO CONNECT is the vehicle asleep too (with the key off nothing
                    // acknowledges a request), unless the battery shows the engine running and is not taken for a
                    // charger's: then it is the adapter's trouble, and it is opened again. A CAN side latched in its
                    // error with the engine running (a clone reading the battery low, a smart alternator keeping it
                    // low) says the same, so while it goes on the adapter is opened again: after `waiting_first`, then
                    // every `waiting_reopen`, and at once when the battery rises `WAKE_RISE` over its reading when it
                    // began; held when the opening fails
                    Err(e) => {
                        let volts = e.is_silence().then(|| l.voltage()).flatten();
                        if e.is_silence()
                            && (reopens.charger() || !volts.is_some_and(|v| v >= running_volts()))
                        {
                            let (since, was) = *latched.get_or_insert((Instant::now(), volts));
                            let wait = if latched_tries == 0 {
                                cfg.waiting_first
                            } else {
                                cfg.waiting_reopen
                            };
                            let woke = volts.zip(was).is_some_and(|(v, w)| v >= w + WAKE_RISE);
                            if !reopens.charger() && (woke || since.elapsed() >= wait) {
                                if let Some(v) = volts.filter(|_| woke) {
                                    d.say(&format!(
                                        "The battery rose to {v:.1} V with nothing answering: opening the adapter \
                                         again."
                                    ));
                                }
                                protocol = Some(l.protocol().number());
                                hold = true;
                                latched_tries += 1;
                                latched = None;
                                link = None;
                                quiet = false;
                                last_try = None;
                            }
                            continue;
                        }
                        glitches += 1;
                        if glitches >= cfg.glitches {
                            d.say(&format!("The adapter stopped answering ({e})."));
                            if e.is_silence() {
                                reopens.let_go();
                                protocol = Some(l.protocol().number());
                            }
                            link = None;
                            quiet = false;
                            latched = None;
                        }
                        continue;
                    }
                }
            }
            // a recording starts with the lock (held by another, it waits above); a lock that cannot be had at all (a
            // state folder that cannot be written) never loses the drive: recorded without it, said once
            if let Some(p) = &cfg.lock {
                match crate::reclock::take_in(p) {
                    Ok(h) => {
                        lock = Some(h);
                        elsewhere_said = false;
                    }
                    Err(e) if e == crate::reclock::BUSY => continue,
                    Err(e) => {
                        if !lock_error_said {
                            lock_error_said = true;
                            d.say(&format!(
                                "Note: the recording lock could not be taken ({e}): recording without it, so the \
                                 window is not kept off the vehicle meanwhile."
                            ));
                        }
                    }
                }
            }
            match d
                .plan(&mut **l)
                .and_then(|p| Recorder::start_pruning(p, cfg.prune_after))
            {
                Ok(r) => {
                    alive = secs();
                    n.started(alive, &r.name());
                    d.say(&format!(
                        "Recording {} values to {}.",
                        r.values(),
                        r.path()
                            .map(|p| p.display().to_string())
                            .unwrap_or_default()
                    ));
                    for w in r.left_out() {
                        d.say(&format!("Module data left out: {w}"));
                    }
                    for w in r.watch_lines() {
                        d.say(&w);
                    }
                    if let Some(w) = &r.awake_missing {
                        d.say(&format!("Note: {w}."));
                    }
                    // ICA-234: whether this drive has positions, said as it starts
                    let (line, notice) = r.gps_start();
                    d.say(&line);
                    if let Some(title) = notice {
                        n.notice(title, &line);
                    }
                    if let Some(l) = r.accel_start() {
                        d.say(&l);
                    }
                    rec = Some(r);
                }
                Err(e) => {
                    d.say(&format!("Could not start recording: {e}"));
                    // no recording, no lock: taken again when the next one starts
                    drop(lock.take());
                    if !cfg.auto {
                        return Err(e);
                    }
                    link = None;
                    last_try = Some(Instant::now());
                }
            }
            continue;
        }
        // no faster than a sweep each MIN_SWEEP (a real adapter is slower anyway; the simulated one is not)
        if let Some(w) = last_sweep.and_then(|t: Instant| MIN_SWEEP.checked_sub(t.elapsed())) {
            std::thread::sleep(w);
        }
        last_sweep = Some(Instant::now());
        let r = rec.as_mut().expect("recording");
        let now = secs();
        r.set_charger(reopens.charger());
        let on = l.protocol().number();
        match r.sweep(&mut **l, &[], now) {
            Ok(s) => {
                glitches = 0;
                if !s.values.is_empty() {
                    reopens.answered();
                    // the vehicle answered the adapter held without it (ICA-237): opened again to read it, the same
                    // recording going on
                    if std::mem::take(&mut quiet) {
                        d.say("The vehicle answered: opening the adapter again to read it.");
                        link = None;
                        last_try = None;
                        continue;
                    }
                }
                if s.row && file_said.take().is_some() {
                    d.say("The recording's file is written again.");
                }
                for note in &s.notes {
                    d.say(note);
                }
                if let Some(rate) = &s.rate {
                    d.say(rate);
                }
                if let Some(p) = &s.new_part {
                    d.say(&format!(
                        "The engine started again: the next rows go to {}.",
                        p.display()
                    ));
                }
                if s.row {
                    n.row(now, s.running() == Some(false));
                }
                if s.running() == Some(true) {
                    alive = now;
                }
                if !s.row {
                    // nothing answered (the ignition is off): no need to ask at full speed
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
            // the file, not the adapter: said, and the part is tried again at the next row
            Err(SweepError::File(e)) => {
                if file_said.as_ref() != Some(&e) {
                    d.say(&format!("The recording's file: {e}"));
                    file_said = Some(e);
                }
                std::thread::sleep(Duration::from_millis(200));
            }
            Err(e @ SweepError::Running { .. }) => {
                glitches += 1;
                if glitches >= cfg.glitches {
                    d.say(&format!(
                        "{}: opening the adapter again; the recording goes on when it answers.",
                        capitalized(&e.to_string())
                    ));
                    reopens.let_go();
                    protocol = Some(on);
                    link = None;
                    quiet = false;
                } else {
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
            Err(SweepError::Link(e)) => {
                glitches += 1;
                if matches!(e, ObdError::Io(_)) || glitches >= cfg.glitches {
                    d.say(&format!(
                        "The adapter stopped answering ({e}): the recording goes on when it is back."
                    ));
                    link = None;
                    quiet = false;
                } else {
                    std::thread::sleep(Duration::from_millis(200));
                }
            }
        }
        if let (Some(l), Some(r)) = (link.as_mut(), rec.as_ref()) {
            for note in l.take_dropped() {
                d.say(&format!("Note: {note}"));
            }
            let o = l.take_outcomes();
            if !o.is_empty() {
                d.outcomes(r.vin.as_deref(), &**l, o);
            }
        }
    }
    finish(rec.take(), d, n, &mut written)?;
    drop(lock.take());
    Ok(written)
}

/// Ctrl+C, SIGTERM (what `systemctl stop` sends) and SIGHUP (the terminal closed) only mark the process interrupted
/// (`actuator::interrupted`), so the recording ends between two sweeps and its file is closed.
pub fn catch_stop_signals() {
    crate::actuator::catch_interrupt();
    crate::actuator::catch_terminate();
    crate::actuator::catch_hangup();
}

/// The adapter remembered (`~/.config/icarus/adapter`, kept by the window), when there is one: `icarus record --auto`'s
/// known adapter when none is named.
pub fn remembered_adapter() -> Option<String> {
    let base = crate::env("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| crate::env("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    remembered_in(&base.join("icarus/adapter"))
}

/// The adapter remembered in the file at `p`: its first line, never a stand-in (ICA-233 review: a simulated vehicle or an
/// emulator found there, from an older Icarus or written by hand, is not opened by itself, so `sim:drive` never writes
/// simulated drives into my logs).
fn remembered_in(p: &Path) -> Option<String> {
    let t = std::fs::read_to_string(p).ok()?;
    let a = t.lines().next()?.trim().to_string();
    (!a.is_empty() && !crate::port::stands_in(&a)).then_some(a)
}

/// Where the window kept the module values a recording watched before watch lists (ICA-218):
/// `$XDG_CONFIG_HOME/icarus/record-watch`, else `~/.config/icarus/record-watch`. Read only, into `recsettings::MY_LIST`
/// while no watch list is kept (`RecSettings::load`).
pub fn watch_path() -> Option<PathBuf> {
    let base = crate::env("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| crate::env("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("icarus/record-watch"))
}

/// The watched names a `record-watch` file gives: one a line, a line beginning with `#` a comment (a `#` within a name is
/// part of it: "Cylinder #1 misfire count"); `none` as the only name watches nothing (`watch_names`). A file naming
/// nothing at all gives the defaults (`WATCH_DEFAULT`).
pub fn parse_watch(text: &str) -> Vec<String> {
    let names: Vec<String> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
        .collect();
    if names.is_empty() {
        return WATCH_DEFAULT.iter().map(|w| w.to_string()).collect();
    }
    watch_names(names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::Elm;
    use crate::notify::tests::StandIn;
    use crate::sim::SimCar;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};

    /// A test's own folder, removed when the test ends (ICA-240: a failing test's too).
    fn scratch(tag: &str) -> crate::TestDir {
        crate::TestDir::new(&format!("drive-{tag}"))
    }

    /// Nothing marked as checked on the vehicle.
    fn none() -> State {
        State::default()
    }

    /// The simulated vehicle's built-in set, as used on it (no user folder, no home).
    fn sim_modules() -> Modules {
        let profiles = crate::vehicles::builtin();
        let set = moddata::load_set(moddata::SIM_SET, None, &profiles)
            .unwrap()
            .on_vehicle(&profiles, Some("toyota"));
        let year = crate::garage::model_year(Some(crate::sim::VIN));
        let scope = Scope {
            year,
            ..Default::default()
        };
        fn never() -> Option<String> {
            None
        }
        Modules::new(
            set,
            scope,
            Pacer::new(Instant::now, std::thread::sleep, never),
        )
    }

    /// ICA-268: a request with nothing but hidden values is not asked while recording; one with a value to show is.
    #[test]
    fn a_request_with_only_hidden_values_is_not_recorded() {
        let all = sim_modules();
        let (mut set, scope) = (all.set.clone(), all.scope.clone());
        let (mi, ri) = *all
            .items
            .iter()
            .find(|(m, r)| set.modules[*m].requests[*r].values.len() > 1)
            .unwrap();
        fn never() -> Option<String> {
            None
        }
        let count = |set: &Loaded| {
            let pacer = Pacer::new(Instant::now, std::thread::sleep, never);
            Modules::new(set.clone(), scope.clone(), pacer).items
        };
        set.modules[mi].requests[ri].values[0].hidden = true;
        assert_eq!(count(&set), all.items);
        for v in &mut set.modules[mi].requests[ri].values {
            v.hidden = true;
        }
        let left = count(&set);
        assert_eq!(left.len(), all.items.len() - 1);
        assert!(!left.contains(&(mi, ri)));
    }

    fn offered(link: &mut dyn Link) -> Vec<u8> {
        let mut v: Vec<u8> = j1979::supported(link)
            .unwrap()
            .into_iter()
            .flat_map(|s| s.2)
            .filter(|p| j1979::pid(*p).is_some())
            .collect();
        v.sort();
        v.dedup();
        v
    }

    fn plan(link: &mut dyn Link, dir: &Path, modules: bool) -> Plan {
        Plan {
            offered: offered(link),
            adapter: link.adapter(),
            // these tests stand the simulated vehicle in for a real one, with a garage folder of its own
            stand_in: None,
            modules: modules.then(sim_modules),
            gps: None,
            accel: None,
            settings_error: None,
            dir: dir.to_path_buf(),
            keep_awake: false,
            vin: j1979::vin(link).ok().flatten(),
            vehicle: Some("Made-up Truck".into()),
            fuel: None,
            calibration: None,
        }
    }

    /// A link around the simulated vehicle for the PID 33 (ICA-252) tests: it keeps each request's PIDs, can leave PID 33
    /// out of what it asks, can fail a whole request, and can put a wrong answer from another module first.
    struct Spy<'a> {
        inner: &'a mut Elm,
        asked: Vec<Vec<u8>>,
        mute_baro: bool,
        fail_next: bool,
        decoy_first: bool,
    }

    impl<'a> Spy<'a> {
        fn new(inner: &'a mut Elm) -> Self {
            Spy {
                inner,
                asked: Vec::new(),
                mute_baro: false,
                fail_next: false,
                decoy_first: false,
            }
        }
        /// How many requests since the last call named PID 33.
        fn baro_requests(&mut self) -> usize {
            let n = self
                .asked
                .iter()
                .filter(|a| a[1..].contains(&BARO_PID))
                .count();
            self.asked.clear();
            n
        }
    }

    impl Link for Spy<'_> {
        fn request(&mut self, data: &[u8]) -> Result<Vec<crate::elm::Answer>, ObdError> {
            self.request_counted(data, 1)
        }
        fn request_counted(
            &mut self,
            data: &[u8],
            frames: usize,
        ) -> Result<Vec<crate::elm::Answer>, ObdError> {
            self.asked.push(data.to_vec());
            if std::mem::take(&mut self.fail_next) {
                return Err(ObdError::Adapter("scripted failure".into()));
            }
            let mut data = data.to_vec();
            if self.mute_baro && data[0] == 0x01 {
                data.retain(|b| *b != BARO_PID);
                if data.len() == 1 {
                    return Err(ObdError::NoData);
                }
            }
            let mut a = self.inner.request_counted(&data, frames)?;
            if self.decoy_first {
                let mut d = a.to_vec();
                for x in &mut d {
                    x.from = "7E9".into();
                    if let Some(b) = x.data.last_mut() {
                        *b ^= 0x55;
                    }
                }
                d.append(&mut a);
                a = d;
            }
            Ok(a)
        }
        fn request_to(
            &mut self,
            tx: u32,
            rx: u32,
            data: &[u8],
        ) -> Result<Vec<crate::elm::Answer>, ObdError> {
            self.inner.request_to(tx, rx, data)
        }
        fn protocol(&self) -> crate::elm::Protocol {
            self.inner.protocol()
        }
        fn adapter(&self) -> String {
            self.inner.adapter()
        }
        fn voltage(&mut self) -> Option<f64> {
            self.inner.voltage()
        }
    }

    fn baro_recorder(dir: &Path, elm: &mut Elm) -> Recorder {
        Recorder::start(plan(elm, dir, false)).unwrap()
    }

    /// ICA-300: a recording keeps the other values of an answer in columns of their own (a boost target beside the boost),
    /// the elevation and the standard values in theirs; what is not fitted stays empty.
    #[test]
    fn a_recording_keeps_the_other_values_of_an_answer() {
        struct Turbo;
        impl Link for Turbo {
            fn request(&mut self, d: &[u8]) -> Result<Vec<crate::elm::Answer>, ObdError> {
                let mut data = vec![0x41];
                for p in &d[1..] {
                    data.push(*p);
                    match p {
                        0x0C => data.extend([0x1A, 0xF8]),
                        0x33 => data.push(101),
                        // boost A: its target 150 kPa and 140 kPa measured, no turbo B
                        0x70 => data.extend([0x03, 0x12, 0xC0, 0x11, 0x80, 0, 0, 0, 0, 0]),
                        _ => return Err(ObdError::NoData),
                    }
                }
                let from = "7E8".to_string();
                Ok(vec![crate::elm::Answer { from, data }])
            }
            fn request_to(
                &mut self,
                _: u32,
                _: u32,
                _: &[u8],
            ) -> Result<Vec<crate::elm::Answer>, ObdError> {
                Err(ObdError::NoData)
            }
            fn protocol(&self) -> crate::elm::Protocol {
                crate::elm::Protocol::Can11At500
            }
            fn adapter(&self) -> String {
                "made-up".into()
            }
            fn voltage(&mut self) -> Option<f64> {
                None
            }
        }
        let dir = scratch("other-values");
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        let mut p = plan(&mut elm, &dir, false);
        p.offered = vec![0x0C, 0x33, 0x70];
        let mut r = Recorder::start(p).unwrap();
        let s = r.sweep(&mut Turbo, &[], 0.0).unwrap();
        assert!(s.row);
        assert_eq!(s.others[0].1[0].name, "Boost pressure A target");
        let files = r.close().unwrap();
        let text = std::fs::read_to_string(&files[0]).unwrap();
        let mut lines = text.lines().filter(|l| !l.starts_with('#'));
        let head: Vec<&str> = lines.next().unwrap().split(",\"").collect();
        let row: Vec<&str> = lines.next().unwrap().split(',').collect();
        assert_eq!(head.len(), row.len(), "{text}");
        let cell = |name: &str| {
            let i = head.iter().position(|h| h.contains(name));
            row[i.unwrap_or_else(|| panic!("no column {name}: {head:?}"))]
        };
        assert!(cell("Boost pressure A target [kPa]").starts_with("150"));
        assert_eq!(cell("Boost pressure B target [kPa]"), "");
        assert!(cell("Engine speed").starts_with("1726"), "{text}");
        assert!(!cell(gps::BARO_ELEVATION_COLUMN).is_empty());
    }

    /// ICA-252: barometric pressure is asked in the first sweep, then no sooner than `BARO_EVERY_S` and in the first sweep
    /// after that, and never sits in the turn of the rest (so the pruning never sees it).
    #[test]
    fn barometric_pressure_comes_on_its_own_schedule() {
        let dir = scratch("baro-schedule");
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        let mut r = baro_recorder(&dir, &mut elm);
        assert!(r.baro_offered, "the simulated vehicle offers PID 33");
        assert!(!r.rest.contains(&BARO_PID) && !r.fast.contains(&BARO_PID));
        let mut link = Spy::new(&mut elm);
        let mut asked = Vec::new();
        for t in [0.0, 30.0, 59.9, 60.0, 61.0] {
            r.sweep(&mut link, &[], t).unwrap();
            asked.push(link.baro_requests());
        }
        assert_eq!(asked, [1, 0, 0, 1, 0]);
    }

    /// A sweep that failed before any answer does not hold PID 33 back a whole minute: the next sweep asks it again, and
    /// while it stays unanswered it is asked every `BARO_RETRY_S`; once it answers, every `BARO_EVERY_S`.
    #[test]
    fn barometric_pressure_is_asked_again_when_the_sweep_failed() {
        let dir = scratch("baro-retry");
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        let mut r = baro_recorder(&dir, &mut elm);
        let mut link = Spy::new(&mut elm);
        link.fail_next = true;
        assert!(r.sweep(&mut link, &[], 0.0).is_err());
        assert_eq!(r.baro_asked, None, "a failed sweep did not ask it");
        // no answer yet: asked again at the next sweep, not after a minute
        link.mute_baro = true;
        r.sweep(&mut link, &[], 1.0).unwrap();
        assert_eq!(r.baro_asked, Some(1.0));
        r.sweep(&mut link, &[], 5.0).unwrap();
        assert_eq!(r.baro_asked, Some(1.0));
        r.sweep(&mut link, &[], 1.0 + BARO_RETRY_S + 0.5).unwrap();
        assert_eq!(r.baro_asked, Some(1.0 + BARO_RETRY_S + 0.5), "retried");
        // it answers: the slow schedule from then on
        link.mute_baro = false;
        link.baro_requests();
        r.sweep(&mut link, &[], 30.0).unwrap();
        assert_eq!(link.baro_requests(), 1);
        r.sweep(&mut link, &[], 40.0).unwrap();
        assert_eq!(link.baro_requests(), 0, "answered: not again for a minute");
        r.sweep(&mut link, &[], 90.5).unwrap();
        assert_eq!(link.baro_requests(), 1);
    }

    /// A vehicle whose PID 33 stays silent is never reported as a value that never answered, and is still asked.
    #[test]
    fn silent_barometric_pressure_is_never_pruned() {
        let dir = scratch("baro-silent");
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        let mut r = baro_recorder(&dir, &mut elm);
        let mut link = Spy::new(&mut elm);
        link.mute_baro = true;
        let mut notes = Vec::new();
        let mut asks = 0;
        for i in 0..=130 {
            let s = r.sweep(&mut link, &[], f64::from(i)).unwrap();
            notes.extend(s.notes);
            asks += link.baro_requests();
        }
        assert!(asks >= 12, "asked every 10 s while silent: {asks}");
        assert!(
            !notes.iter().any(|n| n.contains("never answered")
                && (n.contains("33") || n.to_lowercase().contains("barometric"))),
            "{notes:?}"
        );
        assert!(r.baro_offered);
    }

    /// The engine computer's answer (7E8) wins over an earlier module's, in a sweep and where the engine speed is taken.
    #[test]
    fn the_engine_computers_answer_wins() {
        let rd = |from: &str, value: f64| j1979::Reading {
            from: from.into(),
            module: "x",
            value,
        };
        let both = [rd("7E9", 1.0), rd("7E8", 2.0)];
        assert_eq!(preferred(&both).map(|r| r.value), Some(2.0));
        let other = [rd("7E9", 1.0), rd("7EA", 3.0)];
        assert_eq!(
            preferred(&other).map(|r| r.value),
            Some(1.0),
            "else the first"
        );
        assert!(preferred(&[]).is_none());
        assert_eq!(rpm_of(&[(0x0C, both.to_vec())]), Some(2.0));

        let mut a = Elm::connect(Box::new(SimCar::new())).unwrap();
        let mut b = Elm::connect(Box::new(SimCar::new())).unwrap();
        let (da, db) = (scratch("win-a"), scratch("win-b"));
        let mut ra = baro_recorder(&da, &mut a);
        let mut rb = baro_recorder(&db, &mut b);
        let mut plain = Spy::new(&mut a);
        let mut decoy = Spy::new(&mut b);
        decoy.decoy_first = true;
        let sa = ra.sweep(&mut plain, &[], 0.0).unwrap();
        let sb = rb.sweep(&mut decoy, &[], 0.0).unwrap();
        assert!(!sa.values.is_empty());
        assert_eq!(
            sa.values, sb.values,
            "the decoy module's answers are not taken"
        );
    }

    /// ICA-211's done: a recording made after two logged fill-ups names the second tank and its estimated blend at its top,
    /// and a comparison shows it beside the drive's name; a fill-up logged during a stop for fuel names the next part's
    /// tank.
    #[test]
    fn a_recording_names_the_tank_it_runs_on() {
        let dir = scratch("fuel");
        let vehicle = dir.join("vehicle");
        let mut log = crate::fuel::FuelLog::default();
        for (date, grade, ethanol, gallons) in [
            ("2026-11-01 09:00", 91.0, 0.0, 21.1),
            ("2026-11-10 17:30", 87.0, 10.0, 15.0),
        ] {
            log.add(crate::fuel::FillUp {
                date: date.into(),
                grade,
                ethanol,
                gallons,
                odometer: None,
                note: String::new(),
                before: None,
            })
            .unwrap();
        }
        log.save(&vehicle).unwrap();
        let tacoma = crate::garage::Described::parse("2017 Toyota Tacoma 3.5L V6");
        // the clock the fuel line is asked at, moved by the test
        let clock = Arc::new(Mutex::new("2026-11-12 08:15:00".to_string()));
        let (v, c, d) = (vehicle.clone(), clock.clone(), tacoma.clone());
        let engine = Arc::new(AtomicBool::new(true));
        let e = engine.clone();
        let car = SimCar::new().with_engine(Arc::new(move || e.load(Ordering::SeqCst)));
        let mut elm = Elm::connect(Box::new(car)).unwrap();
        let mut p = plan(&mut elm, &dir, false);
        p.fuel = Some(Box::new(move || {
            crate::fuel::line_in(&v, Some(&d), &c.lock().unwrap())
        }));
        let mut r = Recorder::start(p).unwrap();
        assert!(r.follows_fuel_log());
        r.sweep(&mut elm, &[], 0.0).unwrap();
        r.sweep(&mut elm, &[], 0.5).unwrap();
        // a stop for fuel: the engine off, a fill-up of 91 E0 logged, the engine on again
        engine.store(false, Ordering::SeqCst);
        r.sweep(&mut elm, &[], 1.0).unwrap();
        log.add(crate::fuel::FillUp {
            date: "2026-11-12 09:00".into(),
            grade: 91.0,
            ethanol: 0.0,
            gallons: 15.0,
            ..Default::default()
        })
        .unwrap();
        log.save(&vehicle).unwrap();
        *clock.lock().unwrap() = "2026-11-12 09:05:00".into();
        engine.store(true, Ordering::SeqCst);
        let s = r.sweep(&mut elm, &[], 1.5).unwrap();
        assert!(s.new_part.is_some(), "the engine started again: part 2");
        r.sweep(&mut elm, &[], 2.0).unwrap();
        let paths = r.close().unwrap();
        assert_eq!(paths.len(), 2);
        let part2 = std::fs::read_to_string(&paths[1]).unwrap();
        assert!(
            part2.contains("\n# fuel: tank 91 E0; filled 2026-11-12 09:00, 15 gal; blend 90 E2")
                && part2.contains("# part 2 of the drive"),
            "{part2}"
        );
        let path = paths[0].clone();
        let text = std::fs::read_to_string(&path).unwrap();
        // in a stable place: after the adapter, vehicle and began lines, before the GPS line
        let hashes: Vec<&str> = text.lines().take_while(|l| l.starts_with('#')).collect();
        assert_eq!(hashes.len(), 5, "{hashes:?}");
        assert_eq!(
            hashes[4],
            "# gps: none chosen: no positions in this recording"
        );
        assert!(hashes[0].starts_with("# adapter: ") && hashes[1] == "# vehicle: Made-up Truck");
        assert!(hashes[2].starts_with("# began: "));
        let fuel = hashes[3];
        assert!(
            fuel.starts_with("# fuel: tank 87 E10; filled 2026-11-10 17:30, 15 gal; blend 88 E7"),
            "{text}"
        );
        let tag = crate::fuel::of_recording(&text).unwrap();
        assert_eq!(
            (tag.tank.as_str(), tag.blend.as_deref()),
            ("87 E10", Some("88 E7"))
        );
        assert!(
            (tag.aki.unwrap() - 88.2).abs() < 0.05 && (tag.ethanol.unwrap() - 7.1).abs() < 0.05
        );
        // the rows still read, and compare names the fuel beside the drive
        let c = drivelog::compare::compare(
            &[("a.csv".into(), text.clone()), ("b.csv".into(), text)],
            drivelog::compare::MIN_ROWS,
        )
        .unwrap();
        assert_eq!(
            c.recordings[0].tag.as_deref(),
            Some("87 E10 tank, blend 88 E7")
        );
        assert!(c.recording_line(0).contains("87 E10 tank, blend 88 E7"));
        // before the first fill-up: said, not guessed
        assert_eq!(
            crate::fuel::line_in(&vehicle, Some(&tacoma), "2026-10-30 08:00:00").as_deref(),
            Some("# fuel: not known (no fill-up logged before this drive)")
        );
        assert_eq!(
            crate::fuel::line_in(&dir, None, "2026-11-12 08:00:00"),
            None,
            "no log, no line"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ICA-113's done: a simulated drive's recording names the simulated vehicle's calibration ID and verification number
    /// in every part, after the adapter, vehicle and module data lines and before when it began; a comparison shows it
    /// beside the drive's name, and a redecoded copy keeps it.
    #[test]
    fn a_recording_names_the_calibration_it_ran_on() {
        let dir = scratch("calibration");
        let engine = Arc::new(AtomicBool::new(true));
        let e = engine.clone();
        let car = SimCar::new().with_engine(Arc::new(move || e.load(Ordering::SeqCst)));
        let mut elm = Elm::connect(Box::new(car)).unwrap();
        let mut p = plan(&mut elm, &dir, true);
        p.calibration = crate::calibration::read(&mut elm).line();
        let mut r = Recorder::start(p).unwrap();
        r.sweep(&mut elm, &[], 0.0).unwrap();
        r.sweep(&mut elm, &[], 0.5).unwrap();
        engine.store(false, Ordering::SeqCst);
        r.sweep(&mut elm, &[], 1.0).unwrap();
        engine.store(true, Ordering::SeqCst);
        assert!(r.sweep(&mut elm, &[], 1.5).unwrap().new_part.is_some());
        r.sweep(&mut elm, &[], 2.0).unwrap();
        let paths = r.close().unwrap();
        assert_eq!(paths.len(), 2);
        const SIM: &str = "7E8 ICARUS-SIM-CAL01 (CVN 1CA50F3E); 7E9 ICARUS-SIM-TCM01";
        let line = format!("# calibration: {SIM}");
        for p in &paths {
            let text = std::fs::read_to_string(p).unwrap();
            let hashes: Vec<&str> = text.lines().take_while(|l| l.starts_with('#')).collect();
            assert!(
                hashes[0].starts_with("# adapter: ") && hashes[1] == "# vehicle: Made-up Truck"
            );
            assert!(hashes[2].starts_with("# module data: set "), "{hashes:?}");
            assert!(hashes[3].starts_with("# unverified: "), "{hashes:?}");
            assert_eq!(hashes[4], line);
            assert!(hashes[5].starts_with("# began: "), "{hashes:?}");
            assert!(!text.contains(crate::sim::VIN), "never the VIN");
            let tag = crate::calibration::of_recording(&text).unwrap();
            assert_eq!(tag.short(), SIM);
            assert_eq!(crate::calibration::of_file(p), Some(tag));
            assert!(drivelog::series(&text).is_ok(), "the rows still read");
        }
        let text = std::fs::read_to_string(&paths[0]).unwrap();
        let c = drivelog::compare::compare(
            &[
                ("a.csv".into(), text.clone()),
                ("b.csv".into(), text.clone()),
            ],
            drivelog::compare::MIN_ROWS,
        )
        .unwrap();
        assert_eq!(c.recordings[0].tag, Some(format!("calibration {SIM}")));
        assert!(c.recording_line(1).contains(&format!("calibration {SIM}")));
        let again = redecode(&text, &sim_modules().set.modules, None, &none()).unwrap();
        assert!(again.contains(&line), "decoded again, it still names it");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ICA-277: every part of a recording names the columns whose value is not known to be right on the vehicle, one I marked
    /// as checked left out; a recording decoded again says it by the set it is decoded with; and one without the line (made
    /// before it was written, or with nothing to name) marks nothing.
    #[test]
    fn a_recording_names_its_unverified_columns() {
        let dir = scratch("unverified");
        let engine = Arc::new(AtomicBool::new(true));
        let e = engine.clone();
        let car = SimCar::new().with_engine(Arc::new(move || e.load(Ordering::SeqCst)));
        let mut elm = Elm::connect(Box::new(car)).unwrap();
        let record = |elm: &mut Elm, sub: &str, checked: &State| {
            let mut p = plan(elm, &dir.join(sub), true);
            p.modules = Some(sim_modules().checked_on(checked));
            let mut r = Recorder::start(p).unwrap();
            // the engine off and on again starts the second part
            for (t, on) in [
                (0.0, true),
                (0.5, true),
                (1.0, false),
                (1.5, true),
                (2.0, true),
            ] {
                engine.store(on, Ordering::SeqCst);
                r.sweep(elm, &[], t).unwrap();
            }
            let texts: Vec<String> = r
                .close()
                .unwrap()
                .iter()
                .map(|p| std::fs::read_to_string(p).unwrap())
                .collect();
            assert_eq!(texts.len(), 2);
            texts
        };
        let all = sim_modules();
        let year = all.scope.year;
        // by the set's own marks: some of its columns, never all of them
        let (mut unsure, mut sure) = (Vec::new(), Vec::new());
        for i in 0..all.items.len() {
            let (m, r) = all.item(i);
            for v in r.values.iter().filter(|v| !v.hidden) {
                let to = if moddata::unverified(r, year) {
                    &mut unsure
                } else {
                    &mut sure
                };
                to.push((i, v.id.clone(), value_name(m, r, &v.name, &v.unit)));
            }
        }
        assert!(unsure.len() > 1 && !sure.is_empty());
        let texts = record(&mut elm, "none", &State::default());
        for text in &texts {
            let s = drivelog::series(text).unwrap();
            assert_eq!(s.unverified.len(), unsure.len());
            for (list, mark) in [(&unsure, drivelog::UNVERIFIED), (&sure, "")] {
                for (_, _, name) in list {
                    let c = s.names.iter().position(|n| n == name).unwrap();
                    assert_eq!(s.mark(c), mark, "{name}");
                }
            }
        }
        // one checked on the vehicle is not named, the others still are
        let mut state = State::default();
        let (m, r) = all.item(unsure[0].0);
        state.check(moddata::place(m), r, &unsure[0].1, None, "2026-12-23");
        let texts = record(&mut elm, "one", &state);
        let left = drivelog::unverified_in(&texts[0]);
        assert_eq!(left.len(), unsure.len() - 1);
        assert!(!left.contains(&unsure[0].2), "{left:?}");
        // decoded again: by the new set's marks and the checks given, once, whatever the file said before
        let modules = &all.set.modules;
        let lines = |t: &str| {
            t.lines()
                .filter(|l| l.starts_with(drivelog::UNVERIFIED_HEAD))
                .count()
        };
        let again = redecode(&texts[0], modules, None, &none()).unwrap();
        assert_eq!(lines(&again), 1);
        assert_eq!(drivelog::unverified_in(&again).len(), unsure.len());
        let again = redecode(&texts[0], modules, None, &state).unwrap();
        assert!(!drivelog::unverified_in(&again).contains(&unsure[0].2));
        // a recording from before the line: nothing is marked, and decoded again it is
        let old: String = texts[0]
            .lines()
            .filter(|l| !l.starts_with(drivelog::UNVERIFIED_HEAD))
            .map(|l| format!("{l}\n"))
            .collect();
        assert!(drivelog::series(&old).unwrap().unverified.is_empty());
        let again = redecode(&old, modules, None, &none()).unwrap();
        assert_eq!(drivelog::unverified_in(&again).len(), unsure.len());
        // a request the new set lost keeps its columns, and what was said about them
        let again = redecode(&texts[0], &modules[..1], None, &none()).unwrap();
        for n in &left {
            assert!(drivelog::unverified_in(&again).contains(n), "{n}");
        }
        // a set that marks nothing: no line at all
        let mut plain = modules.clone();
        for r in plain.iter_mut().flat_map(|m| &mut m.requests) {
            r.unverified.clear();
        }
        let again = redecode(&texts[0], &plain, None, &none()).unwrap();
        assert_eq!(lines(&again), 0);
    }

    /// ICA-44: standard and module columns side by side, the raw answers kept, and the file decoded again with a changed
    /// definition gives the new values from the old answers.
    #[test]
    fn a_drive_has_standard_and_module_columns_and_decodes_again() {
        let dir = scratch("modules");
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        let mut r = Recorder::start(plan(&mut elm, &dir, true)).unwrap();
        assert!(
            r.left_out()
                .iter()
                .any(|w| w.contains("700 22 1F05") && w.contains("session")),
            "{:?}",
            r.left_out()
        );
        let t0 = Instant::now();
        // long enough for every module request to come round (one each MODULE_STEP)
        while t0.elapsed() < Duration::from_secs(4) {
            r.sweep(&mut elm, &[], t0.elapsed().as_secs_f64()).unwrap();
        }
        let rows = r.rows;
        let paths = r.close().unwrap();
        assert_eq!(paths.len(), 1);
        let text = std::fs::read_to_string(&paths[0]).unwrap();
        let year = crate::garage::model_year(Some(crate::sim::VIN));
        assert!(year.is_some());
        assert_eq!(module_data_of(&text), Some(("sim".into(), year)));
        // which vehicle's garage folder it belongs to, and when it began, in its first lines
        let hashes: Vec<String> = text
            .lines()
            .take_while(|l| l.starts_with('#'))
            .map(str::to_string)
            .collect();
        assert_eq!(
            crate::maintenance::vehicle_of(&hashes).as_deref(),
            Some("Made-up Truck")
        );
        assert!(
            crate::maintenance::began_of(&hashes).is_some(),
            "{hashes:?}"
        );
        let s = drivelog::series(&text).unwrap();
        assert_eq!(s.t.len(), rows, "every row held");
        let rpm = s.find(&["engine speed [rpm]"]).unwrap();
        assert_eq!(
            s.names[rpm], "Engine speed [rpm]",
            "the standard columns first"
        );
        assert!(s.cols[rpm].iter().all(|v| v.is_some_and(|x| x > 700.0)));
        let knock = s
            .find(&["knock correction (700 22 1f01)"])
            .expect("a module column");
        let atf = s
            .find(&["transmission fluid temperature (701 22 1f11)"])
            .unwrap();
        let raw = s.find(&["700 22 1f01 answer [hex]"]).unwrap();
        assert!(s.cols[knock].contains(&Some(-2.0)), "{:?}", s.cols[knock]);
        assert!(s.cols[atf].iter().any(|v| v.is_some()));
        assert!(
            s.cols[raw].iter().all(Option::is_none),
            "a raw answer is never read as a number"
        );
        assert!(
            !s.names
                .iter()
                .any(|n| n.contains("1F05") || n.contains("1F04")),
            "a request behind a session, or for other years, has no column: {:?}",
            s.names
        );
        assert!(
            drivelog::summarize(&text).is_ok(),
            "the summary reads it as any drive"
        );
        // the module values in turn come round less often than every row, the fast ones every row
        let trim = s
            .find(&["short-term fuel trim, bank 1 (700 22 1f02)"])
            .unwrap();
        let knocks = s.cols[knock].iter().filter(|v| v.is_some()).count();
        let trims = s.cols[trim].iter().filter(|v| v.is_some()).count();
        assert!(knocks > 1 && knocks < rows, "{knocks} of {rows}");
        assert!(trims > 1 && trims < rows, "{trims} of {rows}");

        // the set improved: knock correction is in quarter degrees, and a value is added from the same answer
        let mut files: Vec<(String, String)> = crate::sim::data()
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect();
        for f in files.iter_mut().filter(|f| f.0 == "700.toml") {
            f.1 = f.1.replacen(
                "  signed = true\n  div = 2.0",
                "  signed = true\n  div = 4.0",
                1,
            );
            f.1 = f.1.replacen(
                "[[request.value]]\n  id = \"SIM_BATT\"",
                "[[request.value]]\n  id = \"SIM_B5\"\n  name = \"byte five\"\n  byte = 5\n  bits = 8\n\n  [[request.value]]\n  id = \"SIM_BATT\"",
                1,
            );
        }
        let (_, modules, problems) = moddata::read_files(&files, "test").unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        let again = redecode(&text, &modules, None, &none()).unwrap();
        let s2 = drivelog::series(&again).unwrap();
        assert_eq!(s2.t, s.t, "the same rows");
        let k2 = s2.find(&["knock correction (700 22 1f01)"]).unwrap();
        for (a, b) in s.cols[knock].iter().zip(&s2.cols[k2]) {
            assert_eq!(
                a.map(|x| x / 2.0),
                *b,
                "the new scale, from the old answers"
            );
        }
        let b5 = s2.find(&["byte five (700 22 1f01)"]).unwrap();
        assert!(s2.cols[b5].contains(&Some(252.0)), "-4 as a byte");
        let rpm2 = s2.find(&["engine speed [rpm]"]).unwrap();
        assert_eq!(s2.cols[rpm2], s.cols[rpm], "standard values as they were");
        assert_eq!(
            s2.names
                .iter()
                .filter(|n| n.contains("knock correction"))
                .count(),
            1,
            "the old column replaced, not kept beside the new"
        );
        assert!(redecode(
            "time_s,\"Engine speed [rpm]\"\n0,700\n",
            &modules,
            None,
            &none()
        )
        .is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The engine's state, switched by the test, and a count of opens (the adapter "gone" for a while: opens refused).
    struct Bench {
        engine: Arc<AtomicBool>,
        dir: PathBuf,
        opens: Arc<AtomicU32>,
        refuse: Arc<AtomicBool>,
        /// The adapter's first connection dies after this many commands (a glitch: ICA-112).
        die_after: Option<u32>,
        /// The adapter comes back on a vehicle with this VIN (connections after the first).
        later_vin: Option<&'static str>,
        /// A GPS asked for (a missing one never holds the drive up).
        gps: Option<String>,
        stop_at: Instant,
        said: Arc<Mutex<Vec<String>>>,
        /// The recording lock the run holds (`Config::lock`), and whether it was held at each try to open the adapter.
        lock_seen: Option<(PathBuf, Arc<Mutex<Vec<bool>>>)>,
        /// Every line sent to the adapter, and `CONNECTED` once each connection is up (`RECORDING` once a recording
        /// starts, `FREE` once `other` is let go).
        heard: Option<Arc<Mutex<Vec<String>>>>,
        /// Plans that fail before one is made (a reset adapter, a folder that cannot be written).
        fail_plans: u32,
        /// The recording lock held by another program, let go after this many waits for it (`lock_wait`), counted.
        other: Option<(u32, crate::reclock::Held)>,
        /// The waits for the lock so far.
        looks: u32,
        /// Ends the run once this many service 01 reads went out after a recording started (`heard`).
        stop_after_reads: Option<usize>,
    }

    /// What `Bench::heard` holds once a recording has started, and once the other program let go of the lock.
    const RECORDING: &str = "(recording)";
    const FREE: &str = "(free)";

    /// What `Bench::heard` holds once the adapter has answered its setup.
    const CONNECTED: &str = "(connected)";

    /// The simulated vehicle, with every line sent to it kept.
    struct Heard {
        car: SimCar,
        lines: Arc<Mutex<Vec<String>>>,
    }

    impl crate::port::Port for Heard {
        fn send(&mut self, data: &[u8]) -> std::io::Result<()> {
            let line = String::from_utf8_lossy(data).trim().to_string();
            if !line.is_empty() {
                self.lines.lock().unwrap().push(line);
            }
            self.car.send(data)
        }
        fn recv(&mut self, buf: &mut [u8], timeout: Duration) -> std::io::Result<usize> {
            self.car.recv(buf, timeout)
        }
        fn stand_in(&self) -> Option<crate::link::StandIn> {
            self.car.stand_in()
        }
    }

    impl Driver for Bench {
        fn open(&mut self) -> Result<Box<dyn Link>, String> {
            if let Some((p, seen)) = &self.lock_seen {
                seen.lock().unwrap().push(crate::reclock::held_in(p));
            }
            if self.refuse.load(Ordering::SeqCst) {
                return Err("no adapter".into());
            }
            let n = self.opens.fetch_add(1, Ordering::SeqCst);
            let e = self.engine.clone();
            let mut car = SimCar::new().with_engine(Arc::new(move || e.load(Ordering::SeqCst)));
            if n == 0 {
                if let Some(k) = self.die_after {
                    car = car.dying_after(k);
                }
            } else if let Some(v) = self.later_vin {
                car = car.with_vin(v);
            }
            let Some(lines) = &self.heard else {
                return Elm::connect(Box::new(car))
                    .map(|e| Box::new(e) as Box<dyn Link>)
                    .map_err(|e| e.to_string());
            };
            let port = Heard {
                car,
                lines: lines.clone(),
            };
            let elm = Elm::connect(Box::new(port)).map_err(|e| e.to_string())?;
            lines.lock().unwrap().push(CONNECTED.into());
            Ok(Box::new(elm))
        }
        fn plan(&mut self, link: &mut dyn Link) -> Result<Plan, String> {
            if self.fail_plans > 0 {
                self.fail_plans -= 1;
                return Err("the made-up adapter reset as the engine cranked".into());
            }
            let mut p = plan(link, &self.dir, true);
            p.gps = self.gps.clone();
            Ok(p)
        }
        fn stop(&self) -> Option<String> {
            if let (Some(h), Some(n)) = (&self.heard, self.stop_after_reads) {
                let h = h.lock().unwrap();
                if let Some(i) = h.iter().position(|x| x == RECORDING) {
                    if h[i..].iter().filter(|x| x.starts_with("01")).count() >= n {
                        return Some("enough rows".into());
                    }
                }
            }
            (Instant::now() >= self.stop_at).then(|| "the test is over".into())
        }
        fn say(&mut self, line: &str) {
            if let Some(h) = self
                .heard
                .as_ref()
                .filter(|_| line.starts_with("Recording "))
            {
                h.lock().unwrap().push(RECORDING.into());
            }
            self.said.lock().unwrap().push(line.to_string());
        }
        fn lock_wait(&mut self) {
            self.looks += 1;
            if self.other.as_ref().is_some_and(|o| self.looks >= o.0) {
                if let Some(h) = &self.heard {
                    h.lock().unwrap().push(FREE.into());
                }
                self.other = None;
            }
        }
    }

    fn quick(auto: bool) -> Config {
        Config {
            auto,
            off_after: Duration::from_millis(1500),
            retry: Duration::from_millis(200),
            idle_every: Duration::from_millis(100),
            glitches: 3,
            prune_after: 60.0,
            held_first: HELD_FIRST,
            held_most: HELD_MOST,
            waiting_first: WAITING_FIRST,
            waiting_reopen: WAITING_REOPEN,
            lock: None,
        }
    }

    /// The simulated vehicle with a battery charger on it (ICA-237): the battery reads 13.6 V (ATRV), and asleep every
    /// request to the vehicle is answered CAN ERROR (with the key off nothing acknowledges it), a new connection's first
    /// request too.
    struct Charged {
        car: SimCar,
        asleep: Arc<AtomicBool>,
        said: std::collections::VecDeque<u8>,
    }

    impl crate::port::Port for Charged {
        fn send(&mut self, data: &[u8]) -> std::io::Result<()> {
            let line: String = String::from_utf8_lossy(data)
                .chars()
                .filter(|c| !c.is_whitespace())
                .collect::<String>()
                .to_uppercase();
            if line == "ATRV" {
                self.said.extend(b"13.6V\r\r>");
                return Ok(());
            }
            if self.asleep.load(Ordering::SeqCst)
                && !line.starts_with("AT")
                && !line.starts_with("ST")
            {
                self.said.extend(b"CAN ERROR\r\r>");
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

    /// `icarus record` on the charged vehicle: asleep once the recording starts, awake again `WAKE_AFTER` after a charger
    /// was said; the openings counted.
    struct OnCharger {
        asleep: Arc<AtomicBool>,
        dir: PathBuf,
        opens: u32,
        quiet_opens: u32,
        said: Vec<String>,
        charger_said: Option<Instant>,
    }

    impl OnCharger {
        const WAKE_AFTER: Duration = Duration::from_millis(1500);

        fn port(&self) -> Box<Charged> {
            Box::new(Charged {
                car: SimCar::new(),
                asleep: self.asleep.clone(),
                said: Default::default(),
            })
        }
    }

    impl Driver for OnCharger {
        fn open(&mut self) -> Result<Box<dyn Link>, String> {
            self.opens += 1;
            Elm::connect(self.port())
                .map(|e| Box::new(e) as Box<dyn Link>)
                .map_err(|e| e.to_string())
        }
        fn open_quiet(&mut self, protocol: u8) -> Result<Box<dyn Link>, String> {
            self.quiet_opens += 1;
            Elm::listen(self.port(), protocol)
                .map(|e| Box::new(e) as Box<dyn Link>)
                .map_err(|e| e.to_string())
        }
        fn plan(&mut self, link: &mut dyn Link) -> Result<Plan, String> {
            Ok(plan(link, &self.dir, false))
        }
        fn stop(&self) -> Option<String> {
            let since = self.charger_said?.elapsed();
            if since >= Self::WAKE_AFTER {
                self.asleep.store(false, Ordering::SeqCst);
            }
            // a second after the vehicle answered again: rows written after it
            (since >= Self::WAKE_AFTER + Duration::from_secs(1)).then(|| "the test is over".into())
        }
        fn say(&mut self, line: &str) {
            if line.starts_with("Recording ") {
                self.asleep.store(true, Ordering::SeqCst);
            }
            if line.contains("is the likely cause") && self.charger_said.is_none() {
                self.charger_said = Some(Instant::now());
            }
            self.said.push(line.to_string());
        }
    }

    /// ICA-237's done for `icarus record`: a charger at 13.6 V with the bus answering CAN ERROR is first taken for the
    /// engine running (the adapter let go and opened again); after `CHARGER_REOPENS` openings with nothing answering the
    /// adapter is opened once with nothing sent and held, a charger or maintainer said to be the likely cause, and it is
    /// opened no more while the vehicle sleeps. Once the vehicle answers it is opened again and the recording goes on.
    #[test]
    fn a_charger_with_can_error_is_taken_as_asleep_after_the_reopens() {
        let dir = scratch("charger");
        let mut d = OnCharger {
            asleep: Arc::new(AtomicBool::new(false)),
            dir: dir.to_path_buf(),
            opens: 0,
            quiet_opens: 0,
            said: Vec::new(),
            charger_said: None,
        };
        let mut n = Notifier::new(true, Box::new(StandIn::every()));
        let files = run(&quick(false), &mut d, &mut n).unwrap();
        let said = d.said.join("\n");
        assert!(said.contains("opening the adapter again"), "{said}");
        assert!(
            said.contains(
                "Nothing has answered (CAN ERROR) through 3 openings of the adapter with the battery at 13.6 V: a \
                 battery charger or maintainer is the likely cause"
            ),
            "{said}"
        );
        // the first connection, the openings counted, and the one after the vehicle answered: none while it slept
        assert_eq!(d.opens, 1 + CHARGER_REOPENS + 1, "{said}");
        assert_eq!(d.quiet_opens, 1);
        assert!(said.contains("The vehicle answered: opening the adapter again to read it."));
        assert_eq!(files.len(), 1, "one recording through it: {files:?}");
        let s = drivelog::series(&std::fs::read_to_string(&files[0]).unwrap()).unwrap();
        assert!(!s.t.is_empty(), "rows once the vehicle answered");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The simulated vehicle with its engine running (14.1 V) behind an adapter whose CAN side sticks (ICA-237 review):
    /// once `heals` is set, an adapter opened before then, or opened with nothing sent, answers CAN ERROR to every
    /// request to the vehicle; one opened as a connection from then on answers as the vehicle does. `latched`: stuck
    /// from the first request after its connection, at 12.8 V (a smart alternator keeping the battery low).
    struct Sticky {
        car: SimCar,
        born: Instant,
        quiet: bool,
        heals: Arc<Mutex<Option<Instant>>>,
        /// The battery as it reads while latched.
        low: Arc<Mutex<f64>>,
        latched: bool,
        connected: bool,
        said: std::collections::VecDeque<u8>,
    }

    impl Sticky {
        fn new(d: &Unsticking, quiet: bool, latched: bool) -> Box<Sticky> {
            Box::new(Sticky {
                car: SimCar::new(),
                born: Instant::now(),
                quiet,
                heals: d.heals.clone(),
                low: d.low.clone(),
                latched,
                connected: false,
                said: Default::default(),
            })
        }
    }

    impl crate::port::Port for Sticky {
        fn send(&mut self, data: &[u8]) -> std::io::Result<()> {
            let line = String::from_utf8_lossy(data).trim().to_uppercase();
            if line == "ATRV" {
                let v = if self.latched {
                    *self.low.lock().unwrap()
                } else {
                    14.1
                };
                self.said.extend(format!("{v:.1}V\r\r>").bytes());
                return Ok(());
            }
            if line == "ATDPN" {
                self.connected = true;
            }
            let stuck = (self.latched && self.connected)
                || self
                    .heals
                    .lock()
                    .unwrap()
                    .is_some_and(|h| self.quiet || self.born < h);
            if stuck && !line.starts_with("AT") && !line.starts_with("ST") {
                self.said.extend(b"CAN ERROR\r\r>");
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

    /// `icarus record` on the sticky adapter: stuck from the recording's start until `HEAL` later (or, `latched`, its first
    /// connection latched); the openings counted, ended a second after it reconnected (or once a recording starts).
    struct Unsticking {
        heals: Arc<Mutex<Option<Instant>>>,
        latched: bool,
        dir: PathBuf,
        opens: u32,
        quiet_opens: u32,
        said: Vec<String>,
        back: Option<Instant>,
        until: Instant,
        /// The battery while latched (12.8 V), and when it rises to 12.8 V from lower (the engine started).
        low: Arc<Mutex<f64>>,
        rise_at: Option<Instant>,
    }

    impl Unsticking {
        const HEAL: Duration = Duration::from_millis(1500);

        fn new(dir: &Path, latched: bool) -> Unsticking {
            Unsticking {
                heals: Default::default(),
                latched,
                dir: dir.to_path_buf(),
                opens: 0,
                quiet_opens: 0,
                said: Vec::new(),
                back: None,
                until: Instant::now() + Duration::from_secs(20),
                low: Arc::new(Mutex::new(12.8)),
                rise_at: None,
            }
        }
    }

    impl Driver for Unsticking {
        fn open(&mut self) -> Result<Box<dyn Link>, String> {
            self.opens += 1;
            let latched = self.latched && self.opens == 1;
            Elm::connect(Sticky::new(self, false, latched))
                .map(|e| Box::new(e) as Box<dyn Link>)
                .map_err(|e| e.to_string())
        }
        fn open_quiet(&mut self, protocol: u8) -> Result<Box<dyn Link>, String> {
            self.quiet_opens += 1;
            Elm::listen(Sticky::new(self, true, false), protocol)
                .map(|e| Box::new(e) as Box<dyn Link>)
                .map_err(|e| e.to_string())
        }
        fn plan(&mut self, link: &mut dyn Link) -> Result<Plan, String> {
            Ok(plan(link, &self.dir, false))
        }
        fn stop(&self) -> Option<String> {
            if self.rise_at.is_some_and(|t| Instant::now() >= t) {
                *self.low.lock().unwrap() = 12.8;
            }
            let done = self
                .back
                .is_some_and(|t| t.elapsed() >= Duration::from_secs(1))
                || (self.latched && self.said.iter().any(|l| l.starts_with("Recording ")))
                || Instant::now() >= self.until;
            done.then(|| "the test is over".into())
        }
        fn say(&mut self, line: &str) {
            let mut heals = self.heals.lock().unwrap();
            if line.starts_with("Recording ") && !self.latched && heals.is_none() {
                *heals = Some(Instant::now() + Self::HEAL);
            }
            if line.starts_with("Connected:") && heals.is_some() && self.back.is_none() {
                self.back = Some(Instant::now());
            }
            self.said.push(line.to_string());
        }
    }

    /// ICA-237 review: the openings counted only after a let-go and until an answer or a connection; held for a charger,
    /// the adapter is due to be opened again after 30 s, then 60, 120, 240 and every 300 s; the battery rising 0.3 V over
    /// the charger's reading drops the charger, and the openings are counted again.
    #[test]
    fn the_openings_and_the_held_adapters_waits() {
        let mut r = Reopens::default();
        assert!(!r.tried(), "nothing counted before a let-go");
        r.let_go();
        assert!(!r.tried() && !r.tried() && r.tried() && r.charger());
        assert!(r.held(0.0, Some(13.6)), "said the first time");
        let mut at = 0.0;
        let mut waits = Vec::new();
        for _ in 0..6 {
            let next = (1..400)
                .map(|k| at + f64::from(k))
                .find(|t| r.due(*t))
                .unwrap();
            waits.push(next - at);
            at = next;
            assert!(!r.held(at, Some(13.6)));
        }
        assert_eq!(waits, [30.0, 60.0, 120.0, 240.0, 300.0, 300.0]);
        assert!(!r.rose(13.8) && r.charger(), "a charger's float");
        assert!(
            r.rose(14.2) && r.charger(),
            "0.3 V over the highest: opened again, still a charger"
        );
        r.answered();
        assert!(
            !r.charger() && !r.tried(),
            "a connection made forgets it all"
        );
    }

    /// ICA-237 (second review): a maintainer stepping from its float (13.6 V) to its absorption charge (14.4 V) and back,
    /// over and over: the adapter is opened again at its first step only, the wait doubling on (not started again), and
    /// the highest reading kept, so a step back up to it is no rise; the engine's charge over it is.
    #[test]
    fn a_cycling_maintainer_costs_one_opening_at_its_first_step() {
        let mut r = Reopens::default();
        r.let_go();
        while !r.tried() {}
        assert!(r.held(0.0, Some(13.6)));
        assert!(r.due(30.0));
        r.held(30.0, Some(13.6));
        assert!(r.rose(14.4), "the first step up: opened again");
        r.held(50.0, Some(14.4));
        assert!(
            !r.due(169.0) && r.due(170.0),
            "the wait went on doubling: 120 s"
        );
        for v in [13.6, 13.5, 14.4, 13.6, 14.45] {
            assert!(!r.rose(v), "{v} V: the maintainer's cycle again");
        }
        assert!(r.charger());
        assert!(r.rose(14.8), "over its highest: opened again");
    }

    /// ICA-237 review: an adapter whose CAN side sticks with the engine running (14.1 V, CAN ERROR to everything, a new
    /// connection stuck too until it heals) is taken for a charger after the openings, and held; but it is still opened
    /// again as a connection after a backed-off wait, so once an opening would reset it the drive is recorded again.
    #[test]
    fn a_stuck_adapter_is_still_opened_again_while_held() {
        let dir = scratch("sticky");
        let mut d = Unsticking::new(&dir, false);
        let cfg = Config {
            held_first: Duration::from_millis(300),
            held_most: Duration::from_secs(1),
            ..quick(false)
        };
        let mut n = Notifier::new(true, Box::new(StandIn::every()));
        let files = run(&cfg, &mut d, &mut n).unwrap();
        let said = d.said.join("\n");
        assert!(
            said.contains("a battery charger or maintainer is the likely cause"),
            "{said}"
        );
        assert!(d.back.is_some(), "connected again: {said}");
        assert!(
            d.quiet_opens >= 1 && d.opens > 1 + CHARGER_REOPENS,
            "{said}"
        );
        assert_eq!(files.len(), 1, "{files:?}");
        let s = drivelog::series(&std::fs::read_to_string(&files[0]).unwrap()).unwrap();
        assert!(!s.t.is_empty(), "recorded again once reset: {said}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// ICA-237 review: `icarus record --auto` waiting for the engine with a CAN side latched in its error (CAN ERROR at
    /// 12.8 V, a smart alternator's low charge, the engine running) opens the adapter again after `waiting_first` (the
    /// later wait far longer), and the drive is recorded.
    #[test]
    fn waiting_through_a_latched_can_error_opens_the_adapter_again() {
        let dir = scratch("latched");
        let mut d = Unsticking::new(&dir, true);
        let cfg = Config {
            waiting_first: Duration::from_millis(300),
            waiting_reopen: Duration::from_secs(60),
            ..quick(true)
        };
        let mut n = Notifier::new(true, Box::new(StandIn::every()));
        run(&cfg, &mut d, &mut n).unwrap();
        let said = d.said.join("\n");
        assert!(said.contains("The engine runs"), "{said}");
        assert!(said.contains("Recording "), "{said}");
        assert_eq!(d.opens, 2, "{said}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// ICA-237 (second review): waiting through a latched CAN ERROR, the battery rising `WAKE_RISE` (12.2 V to 12.8 V,
    /// the engine started behind a clone that reads low) has the adapter opened again at once, not after the waits.
    #[test]
    fn waiting_through_can_error_a_rising_battery_opens_the_adapter_at_once() {
        let dir = scratch("latched-rise");
        let mut d = Unsticking::new(&dir, true);
        *d.low.lock().unwrap() = 12.2;
        d.rise_at = Some(Instant::now() + Duration::from_millis(400));
        let cfg = Config {
            waiting_first: Duration::from_secs(60),
            waiting_reopen: Duration::from_secs(60),
            ..quick(true)
        };
        let mut n = Notifier::new(true, Box::new(StandIn::every()));
        run(&cfg, &mut d, &mut n).unwrap();
        let said = d.said.join("\n");
        assert!(said.contains("The battery rose to 12.8 V"), "{said}");
        assert!(said.contains("Recording "), "{said}");
        assert_eq!(d.opens, 2, "{said}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// ICA-237: `icarus record --auto` waiting for the engine takes CAN ERROR with the battery under the charging level for
    /// the vehicle asleep, as NO DATA, and keeps the adapter, rather than let it go after a few looks and open it again
    /// every few seconds all night.
    #[test]
    fn waiting_for_the_engine_keeps_the_adapter_through_can_error() {
        struct Waiting {
            opens: u32,
            until: Instant,
        }
        impl Driver for Waiting {
            fn open(&mut self) -> Result<Box<dyn Link>, String> {
                self.opens += 1;
                // awake for the connection, then the key off: CAN ERROR at 12.4 V
                struct KeyOff {
                    car: SimCar,
                    connected: bool,
                    said: std::collections::VecDeque<u8>,
                }
                impl crate::port::Port for KeyOff {
                    fn send(&mut self, data: &[u8]) -> std::io::Result<()> {
                        let line = String::from_utf8_lossy(data).trim().to_uppercase();
                        if line == "ATRV" {
                            self.said.extend(b"12.4V\r\r>");
                            return Ok(());
                        }
                        if line == "ATDPN" {
                            self.connected = true;
                        }
                        if self.connected && line.starts_with("01") {
                            self.said.extend(b"CAN ERROR\r\r>");
                            return Ok(());
                        }
                        self.car.send(data)
                    }
                    fn recv(&mut self, buf: &mut [u8], t: Duration) -> std::io::Result<usize> {
                        if self.said.is_empty() {
                            return self.car.recv(buf, t);
                        }
                        let n = buf.len().min(self.said.len());
                        for (b, s) in buf.iter_mut().zip(self.said.drain(..n)) {
                            *b = s;
                        }
                        Ok(n)
                    }
                }
                Elm::connect(Box::new(KeyOff {
                    car: SimCar::new(),
                    connected: false,
                    said: Default::default(),
                }))
                .map(|e| Box::new(e) as Box<dyn Link>)
                .map_err(|e| e.to_string())
            }
            fn plan(&mut self, _: &mut dyn Link) -> Result<Plan, String> {
                Err("no recording in this test".into())
            }
            fn stop(&self) -> Option<String> {
                (Instant::now() >= self.until).then(|| "the test is over".into())
            }
            fn say(&mut self, _: &str) {}
        }
        // a look every 100 ms for a second: ten CAN ERRORs, three of which let a dead adapter go
        let mut d = Waiting {
            opens: 0,
            until: Instant::now() + Duration::from_secs(1),
        };
        let mut n = Notifier::new(true, Box::new(StandIn::every()));
        run(&quick(true), &mut d, &mut n).unwrap();
        assert_eq!(d.opens, 1, "the adapter kept");
    }

    /// ICA-208's done: on the simulated vehicle, engine off, then running, then off: the recording starts by itself once
    /// the engine runs, holds every row, and ends with its file closed once the engine has been off for the set time; the
    /// notifications say started and stopped (with the rows) once each.
    #[test]
    fn a_drive_records_itself_from_engine_start_to_engine_off() {
        let dir = scratch("auto");
        let engine = Arc::new(AtomicBool::new(false));
        let said = Arc::new(Mutex::new(Vec::new()));
        let mut bench = Bench {
            engine: engine.clone(),
            dir: dir.to_path_buf(),
            opens: Default::default(),
            refuse: Default::default(),
            die_after: None,
            later_vin: None,
            gps: None,
            stop_at: Instant::now() + Duration::from_secs(8),
            said: said.clone(),
            lock_seen: None,
            heard: None,
            fail_plans: 0,
            other: None,
            looks: 0,
            stop_after_reads: None,
        };
        let desk = StandIn::every();
        let mut n = Notifier::new(false, Box::new(desk.clone()));
        let e = engine.clone();
        let script = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1200));
            e.store(true, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(2500));
            e.store(false, Ordering::SeqCst);
        });
        let files = run(&quick(true), &mut bench, &mut n).unwrap();
        script.join().unwrap();
        assert_eq!(files.len(), 1, "one drive, one part: {files:?}");
        let text = std::fs::read_to_string(&files[0]).unwrap();
        let s = drivelog::series(&text).unwrap();
        let rpm = s.find(&["engine speed [rpm]"]).unwrap();
        assert!(
            s.cols[rpm][0].is_some_and(|r| r >= RUNNING_RPM),
            "it began with the engine running, not before"
        );
        assert!(
            s.cols[rpm].iter().rev().take(2).all(|r| *r == Some(0.0)),
            "and holds the engine stopping"
        );
        let shown = desk.shown();
        let titles: Vec<&str> = shown.iter().map(|x| x.0.as_str()).collect();
        assert_eq!(
            titles,
            ["Recording started", "Recording stopped"],
            "{shown:?}"
        );
        assert_eq!(
            shown[1].1,
            format!(
                "{} rows saved ({}).",
                s.t.len(),
                files[0].file_name().unwrap().to_string_lossy()
            ),
            "every row held"
        );
        let said = said.lock().unwrap();
        assert!(
            said.iter().any(|l| l.contains("the drive is over")),
            "{said:?}"
        );
        // closed: nothing is added after the loop ended
        let len = std::fs::metadata(&files[0]).unwrap().len();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(std::fs::metadata(&files[0]).unwrap().len(), len);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The engine stops and starts again within the drive: the rows after it go to a part file of their own.
    #[test]
    fn an_ignition_cycle_within_a_drive_is_a_part_file() {
        let dir = scratch("parts");
        let engine = Arc::new(AtomicBool::new(true));
        let mut bench = Bench {
            engine: engine.clone(),
            dir: dir.to_path_buf(),
            opens: Default::default(),
            refuse: Default::default(),
            die_after: None,
            later_vin: None,
            gps: None,
            stop_at: Instant::now() + Duration::from_secs(3),
            said: Default::default(),
            lock_seen: None,
            heard: None,
            fail_plans: 0,
            other: None,
            looks: 0,
            stop_after_reads: None,
        };
        let mut n = Notifier::new(true, Box::new(StandIn::every()));
        let e = engine.clone();
        let script = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(800));
            e.store(false, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(600));
            e.store(true, Ordering::SeqCst);
        });
        let mut cfg = quick(true);
        cfg.off_after = Duration::from_secs(10);
        let files = run(&cfg, &mut bench, &mut n).unwrap();
        script.join().unwrap();
        assert_eq!(files.len(), 2, "{files:?}");
        assert!(files[1].to_string_lossy().ends_with("-part2.csv"));
        let second = std::fs::read_to_string(&files[1]).unwrap();
        assert!(second.contains("# part 2 of the drive"));
        // each part says when it began: the second's start is its own, not the first part's stamp
        let (a, b) = (
            crate::maintenance::recording_start(&files[0]).unwrap(),
            crate::maintenance::recording_start(&files[1]).unwrap(),
        );
        assert!(second.contains("# began: ") && b >= a, "{a:?} {b:?}");
        let s = drivelog::series(&second).unwrap();
        let rpm = s.find(&["engine speed [rpm]"]).unwrap();
        assert!(s.cols[rpm][0].is_some_and(|r| r >= RUNNING_RPM));
        assert_eq!(s.t[0], 0.0, "each part's time from its start");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The simulated vehicle replaying a made-up drive on a clock the test moves, behind a port that answers NO DATA to
    /// every request to the vehicle while `quiet` (the vehicle asleep).
    struct Quiet {
        car: SimCar,
        said: std::collections::VecDeque<u8>,
        quiet: Arc<AtomicBool>,
    }

    impl crate::port::Port for Quiet {
        fn send(&mut self, data: &[u8]) -> std::io::Result<()> {
            let line: String = data
                .iter()
                .map(|b| *b as char)
                .filter(|c| !c.is_whitespace())
                .collect();
            if self.quiet.load(Ordering::SeqCst) && !line.to_uppercase().starts_with("AT") {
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
        fn stand_in(&self) -> Option<crate::link::StandIn> {
            self.car.stand_in()
        }
    }

    /// A made-up drive, a row a second: (from, to, rpm, km/h).
    fn drive_text(spans: &[(u32, u32, f64, f64)]) -> String {
        let mut s = String::from("time_s,\"Engine speed [rpm]\",\"Vehicle speed [km/h]\"\n");
        for &(a, b, rpm, kmh) in spans {
            for t in a..b {
                s += &format!("{t}.00,{rpm:.2},{kmh:.2}\n");
            }
        }
        s
    }

    /// ICA-180 (review): a recorder made by `start_closing` (the window's) closes its part only for a stop that lasts
    /// `STOPPED_CLOSE`: the engine under running speed with the vehicle standing, nothing answering, or the adapter gone;
    /// never for a hybrid moving on its battery (0 rpm at 30 mph) or a start-stop light shorter than that. Each part is
    /// closed with what happened, and the next is headed with what ended it. Two rows a second on the test's clock.
    #[test]
    fn a_stop_that_lasts_closes_the_file() {
        let dir = scratch("stopped-close");
        let clock = Arc::new(Mutex::new(0.0f64));
        let c = clock.clone();
        let text = drive_text(&[
            (0, 10, 1500.0, 50.0),
            (10, 60, 0.0, 48.0), // a hybrid on its battery: no stop
            (60, 80, 0.0, 0.0),  // the engine stopped at a light, 20 s: no stop that lasts
            (80, 90, 800.0, 20.0),
            (90, 130, 0.0, 0.0), // stopped and standing for 40 s: closed at 120 s
            (130, 300, 900.0, 10.0),
        ]);
        let car = SimCar::new()
            .replaying(&text, Arc::new(move || *c.lock().unwrap()))
            .unwrap();
        let quiet = Arc::new(AtomicBool::new(false));
        let mut elm = Elm::connect(Box::new(Quiet {
            car,
            said: Default::default(),
            quiet: quiet.clone(),
        }))
        .unwrap();
        let mut r =
            Recorder::start_closing(plan(&mut elm, &dir, false), 60.0, STOPPED_CLOSE).unwrap();
        let mut closed = Vec::new();
        let mut began = Vec::new();
        for k in 0..400 {
            let t = k as f64 * 0.5;
            *clock.lock().unwrap() = t;
            // the vehicle asleep from 150 s to 190 s: nothing answers
            quiet.store((150.0..190.0).contains(&t), Ordering::SeqCst);
            let s = r.sweep(&mut elm, &[], t).unwrap();
            if let Some(c) = s.closed {
                closed.push((t, c.1));
            }
            if s.new_part.is_some() {
                began.push((t, s.resumed));
            }
        }
        assert_eq!(
            closed,
            vec![(120.0, Stop::Engine), (180.0, Stop::Silent)],
            "the hybrid stretch and the short light close nothing"
        );
        assert_eq!(
            began,
            vec![
                (0.0, None),
                (130.0, Some((Stop::Engine, Ended::Engine))),
                (190.0, Some((Stop::Silent, Ended::Engine)))
            ]
        );
        let files = r.close().unwrap();
        assert_eq!(files.len(), 3, "{files:?}");
        let second = std::fs::read_to_string(&files[1]).unwrap();
        assert!(
            second.contains("# part 2 of the drive")
                && second.contains(&Stop::Engine.ended_by(Ended::Engine)),
            "{second}"
        );
        assert!(std::fs::read_to_string(&files[2])
            .unwrap()
            .contains(&Stop::Silent.ended_by(Ended::Engine)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A part's file that takes rows but fails to sync (a disk gone full, a card pulled).
    struct Failing;
    impl Write for Failing {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::other("the disk is full"))
        }
    }
    impl PartOut for Failing {
        fn sync(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::other("the disk is full"))
        }
    }

    /// ICA-180 (second review): a part's file is never lost silently. A first part whose file cannot be made (its
    /// folder not writable) is a file error, not an adapter's, and is made at the next row once it can be; a part that
    /// cannot be closed for a stop stays the one written, with the error said, and the stop is not taken as done; the
    /// computer is kept awake through a part closed for a stop; and a part begun when the adapter came back says so.
    #[test]
    fn a_part_is_never_lost_to_its_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("file-errors");
        std::fs::create_dir_all(&dir).unwrap();
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        let mut p = plan(&mut elm, &dir, false);
        p.keep_awake = true;
        let mut r = Recorder::start_closing(p, 60.0, STOPPED_CLOSE).unwrap();
        assert!(r._awake.is_some(), "kept awake from the start");
        // root opens a file in a folder it may not write; the refusal is only asked of an ordinary user
        let root = unsafe { libc::geteuid() } == 0;
        if !root {
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
            let e = r.sweep(&mut elm, &[], 0.0).unwrap_err();
            assert!(matches!(e, SweepError::File(_)), "{e}");
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let s = r.sweep(&mut elm, &[], 0.5).unwrap();
        assert!(s.row && s.new_part.is_some(), "made at the next row");
        assert!(r
            .path()
            .is_some_and(|p| p.ends_with(format!("drive-{}.csv", r.stamp))));
        // the adapter gone 30 s: closed, the computer still kept awake; it comes back with the engine running
        assert_eq!(r.idle(1.0, Stop::NoAdapter).unwrap(), None);
        assert!(r.idle(31.0, Stop::NoAdapter).unwrap().is_some());
        assert!(r._awake.is_some(), "kept awake through a closed part");
        let s = r.sweep(&mut elm, &[], 32.0).unwrap();
        assert_eq!(s.resumed, Some((Stop::NoAdapter, Ended::Engine)));
        let second = s.new_part.unwrap();
        assert!(std::fs::read_to_string(&second)
            .unwrap()
            .contains("(the adapter came back, the engine running)"));
        // a part that cannot be synced: the close fails, is said, and the part stays the one written
        r.part.as_mut().unwrap().out = Box::new(Failing);
        assert_eq!(r.idle(40.0, Stop::NoAdapter).unwrap(), None);
        let why = r.idle(70.0, Stop::NoAdapter).unwrap_err();
        assert!(why.contains("the disk is full"), "{why}");
        assert!(r.part.is_some() && r.resting.is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// ICA-180 (review): a recording that waits for its first row makes no file while nothing answers (a Record drive
    /// started long before the vehicle wakes), its first when the vehicle answers; with no sweep at all (the adapter
    /// gone) a part is closed 30 s on, said as the adapter gone. A recorder made by `start` (`icarus record`'s, whose
    /// `--auto` ends the drive at `off_after`) keeps its part open through the same stops.
    #[test]
    fn a_recording_begins_with_its_first_row() {
        let dir = scratch("first-row");
        let quiet = Arc::new(AtomicBool::new(false));
        let mut elm = Elm::connect(Box::new(Quiet {
            car: SimCar::new(),
            said: Default::default(),
            quiet: quiet.clone(),
        }))
        .unwrap();
        let p = plan(&mut elm, &dir, false);
        quiet.store(true, Ordering::SeqCst);
        let mut r = Recorder::start_closing(p, 60.0, STOPPED_CLOSE).unwrap();
        for k in 0..100 {
            let s = r.sweep(&mut elm, &[], k as f64 * 0.5).unwrap();
            assert!(s.closed.is_none() && s.new_part.is_none() && !s.row);
        }
        assert!(r.path().is_none() && std::fs::read_dir(&dir).map_or(0, |d| d.count()) == 0);
        quiet.store(false, Ordering::SeqCst);
        let s = r.sweep(&mut elm, &[], 50.0).unwrap();
        assert!(s.row && s.new_part.is_some() && s.resumed.is_none());
        assert_eq!(r.idle(60.0, Stop::NoAdapter).unwrap(), None);
        assert_eq!(r.idle(89.9, Stop::NoAdapter).unwrap(), None);
        let (_, why) = r.idle(90.0, Stop::NoAdapter).unwrap().unwrap();
        assert_eq!(why, Stop::NoAdapter);
        assert_eq!(r.close().unwrap().len(), 1);
        // icarus record's recorder: one part through the silence
        let mut r = Recorder::start(plan(&mut elm, &dir, false)).unwrap();
        assert!(r.sweep(&mut elm, &[], 0.0).unwrap().row);
        quiet.store(true, Ordering::SeqCst);
        for k in 1..100 {
            assert!(r
                .sweep(&mut elm, &[], k as f64 * 0.5)
                .unwrap()
                .closed
                .is_none());
        }
        assert_eq!(r.close().unwrap().len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// ICA-112 and the manual form: a recording started now goes on through the adapter dying (opened again, the same
    /// file), the stall and the resumption are said once each, and the end (as Ctrl+C or SIGTERM gives it) closes the file.
    #[test]
    fn a_recording_goes_on_through_an_adapter_that_drops() {
        let dir = scratch("glitch");
        let refuse = Arc::new(AtomicBool::new(false));
        let opens = Arc::new(AtomicU32::new(0));
        let said = Arc::new(Mutex::new(Vec::new()));
        let mut bench = Bench {
            engine: Arc::new(AtomicBool::new(true)),
            dir: dir.to_path_buf(),
            opens: opens.clone(),
            refuse: refuse.clone(),
            die_after: Some(120),
            later_vin: None,
            gps: None,
            stop_at: Instant::now() + Duration::from_secs(6),
            said: said.clone(),
            lock_seen: None,
            heard: None,
            fail_plans: 0,
            other: None,
            looks: 0,
            stop_after_reads: None,
        };
        let desk = StandIn::every();
        let mut n = Notifier::new(false, Box::new(desk.clone()));
        n.stall_after = 1.0;
        // the adapter stays away for a while after it died (the opens refused), then comes back
        let (r2, o2) = (refuse.clone(), opens.clone());
        let watcher = std::thread::spawn(move || {
            let end = Instant::now() + Duration::from_secs(5);
            while Instant::now() < end {
                if o2.load(Ordering::SeqCst) == 1 {
                    // connected once: refuse the next opens for a while (from the first connection: long enough past its
                    // death, after 120 commands, for a stall)
                    r2.store(true, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(2500));
                    r2.store(false, Ordering::SeqCst);
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        let files = run(&quick(false), &mut bench, &mut n).unwrap();
        watcher.join().unwrap();
        assert_eq!(files.len(), 1, "the same recording: {files:?}");
        assert!(opens.load(Ordering::SeqCst) >= 2, "opened again");
        let titles: Vec<String> = desk.shown().into_iter().map(|x| x.0).collect();
        assert_eq!(
            titles,
            [
                "Recording started",
                "Recording stalled",
                "Recording resumed",
                "Recording stopped"
            ]
        );
        let said = said.lock().unwrap();
        assert!(
            said.iter()
                .any(|l| l.contains("the recording goes on when it is back")),
            "{said:?}"
        );
        let s = drivelog::series(&std::fs::read_to_string(&files[0]).unwrap()).unwrap();
        let gap = s.t.windows(2).map(|w| w[1] - w[0]).fold(0.0f64, f64::max);
        assert!(
            gap > 1.0,
            "rows before and after the gap, in one file: {gap}"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The recording lock (ICA-233's second review): held from the recording's start through an adapter drop (every try
    /// to open the adapter again finds it held, so the window does not take the vehicle meanwhile) and let go when the
    /// drive ends.
    #[test]
    fn a_recording_keeps_the_lock_through_an_adapter_drop() {
        let dir = scratch("lockdrop");
        let lock = dir.join("state/icarus/recording.lock");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let refuse = Arc::new(AtomicBool::new(false));
        let opens = Arc::new(AtomicU32::new(0));
        let mut bench = Bench {
            engine: Arc::new(AtomicBool::new(true)),
            dir: dir.to_path_buf(),
            opens: opens.clone(),
            refuse: refuse.clone(),
            die_after: Some(120),
            later_vin: None,
            gps: None,
            stop_at: Instant::now() + Duration::from_secs(5),
            said: Default::default(),
            lock_seen: Some((lock.clone(), seen.clone())),
            heard: None,
            fail_plans: 0,
            other: None,
            looks: 0,
            stop_after_reads: None,
        };
        let (r2, o2) = (refuse.clone(), opens.clone());
        let watcher = std::thread::spawn(move || {
            let end = Instant::now() + Duration::from_secs(4);
            while Instant::now() < end {
                if o2.load(Ordering::SeqCst) == 1 {
                    r2.store(true, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(1500));
                    r2.store(false, Ordering::SeqCst);
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        });
        let mut cfg = quick(false);
        cfg.lock = Some(lock.clone());
        let mut n = Notifier::new(true, Box::new(StandIn::every()));
        let files = run(&cfg, &mut bench, &mut n).unwrap();
        watcher.join().unwrap();
        assert_eq!(files.len(), 1, "the same recording");
        let seen = seen.lock().unwrap().clone();
        assert!(seen.len() >= 2, "opened again after the drop: {seen:?}");
        assert!(!seen[0], "not held before the recording started");
        assert!(
            seen[1..].iter().all(|h| *h),
            "held at every reopen: {seen:?}"
        );
        assert!(
            !crate::reclock::held_in(&lock),
            "let go when the drive ended"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// ICA-233's fourth review: while another program holds the recording lock (the window recording through one adapter,
    /// `icarus record --auto` on another), this run sends nothing onto the bus (no look at the engine, no sweep), says
    /// once that another program records the vehicle, and starts (taking the lock) once it is free. Counted: the other
    /// program lets go after five waits for it, and the run ends after ten reads of the recording.
    #[test]
    fn another_recording_is_waited_for_without_a_request() {
        let dir = scratch("lockother");
        let lock = dir.join("state/icarus/recording.lock");
        let heard = Arc::new(Mutex::new(Vec::new()));
        let said = Arc::new(Mutex::new(Vec::new()));
        let mut bench = Bench {
            engine: Arc::new(AtomicBool::new(true)),
            dir: dir.to_path_buf(),
            opens: Default::default(),
            refuse: Default::default(),
            die_after: None,
            later_vin: None,
            gps: None,
            stop_at: Instant::now() + Duration::from_secs(120),
            said: said.clone(),
            lock_seen: None,
            heard: Some(heard.clone()),
            fail_plans: 0,
            other: Some((5, crate::reclock::take_in(&lock).unwrap())),
            looks: 0,
            stop_after_reads: Some(10),
        };
        let mut cfg = quick(true);
        cfg.lock = Some(lock.clone());
        let mut n = Notifier::new(true, Box::new(StandIn::every()));
        let files = run(&cfg, &mut bench, &mut n).unwrap();
        assert_eq!(bench.looks, 5, "waited until the other let go");
        let heard = heard.lock().unwrap().clone();
        let up = heard
            .iter()
            .position(|x| x == CONNECTED)
            .expect("connected");
        let free = heard.iter().position(|x| x == FREE).expect("let go");
        let asked: Vec<&String> = heard[up + 1..free]
            .iter()
            .filter(|x| !x.starts_with("AT") && !x.starts_with("ST"))
            .collect();
        assert!(
            asked.is_empty(),
            "nothing onto the bus meanwhile: {asked:?}"
        );
        let said = said.lock().unwrap().clone();
        assert_eq!(
            said.iter()
                .filter(|x| x.starts_with("Another program is recording this vehicle"))
                .count(),
            1,
            "said once: {said:?}"
        );
        assert!(
            heard[free..].iter().any(|x| x == RECORDING),
            "recorded once free"
        );
        assert_eq!(files.len(), 1, "{files:?}");
        assert!(!crate::reclock::held_in(&lock), "let go at the end");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// ICA-233's fifth review: a recording that could not start (the adapter reset as the engine cranked) lets go of the
    /// lock it took, so the run does not take its own lock for another program's: it connects again and records.
    #[test]
    fn a_failed_start_lets_go_of_the_lock_and_records_next_time() {
        let dir = scratch("lockfail");
        let lock = dir.join("state/icarus/recording.lock");
        let heard = Arc::new(Mutex::new(Vec::new()));
        let said = Arc::new(Mutex::new(Vec::new()));
        let opens = Arc::new(AtomicU32::new(0));
        let mut bench = Bench {
            engine: Arc::new(AtomicBool::new(true)),
            dir: dir.to_path_buf(),
            opens: opens.clone(),
            refuse: Default::default(),
            die_after: None,
            later_vin: None,
            gps: None,
            stop_at: Instant::now() + Duration::from_secs(120),
            said: said.clone(),
            lock_seen: None,
            heard: Some(heard.clone()),
            fail_plans: 1,
            other: None,
            looks: 0,
            stop_after_reads: Some(10),
        };
        let mut cfg = quick(true);
        cfg.lock = Some(lock.clone());
        let mut n = Notifier::new(true, Box::new(StandIn::every()));
        let files = run(&cfg, &mut bench, &mut n).unwrap();
        let said = said.lock().unwrap().clone();
        assert!(
            said.iter()
                .any(|x| x.starts_with("Could not start recording: ")),
            "{said:?}"
        );
        assert!(
            !said.iter().any(|x| x.starts_with("Another program")),
            "never its own lock taken for another's: {said:?}"
        );
        assert_eq!(bench.looks, 0);
        assert_eq!(opens.load(Ordering::SeqCst), 2, "connected again");
        assert_eq!(files.len(), 1, "and recorded: {files:?}");
        assert!(!crate::reclock::held_in(&lock), "let go at the end");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// ICA-233's fifth review: a recording lock that cannot be taken at all (its folder cannot be made: here a file
    /// stands where the folder would be) never loses the drive: it is said once and the drive recorded without it.
    #[test]
    fn a_lock_that_cannot_be_taken_never_loses_the_drive() {
        let dir = scratch("lockbroken");
        std::fs::write(dir.join("state"), "").unwrap();
        let lock = dir.join("state/icarus/recording.lock");
        let heard = Arc::new(Mutex::new(Vec::new()));
        let said = Arc::new(Mutex::new(Vec::new()));
        let mut bench = Bench {
            engine: Arc::new(AtomicBool::new(true)),
            dir: dir.to_path_buf(),
            opens: Default::default(),
            refuse: Default::default(),
            die_after: None,
            later_vin: None,
            gps: None,
            stop_at: Instant::now() + Duration::from_secs(120),
            said: said.clone(),
            lock_seen: None,
            heard: Some(heard.clone()),
            fail_plans: 0,
            other: None,
            looks: 0,
            stop_after_reads: Some(10),
        };
        let mut cfg = quick(false);
        cfg.lock = Some(lock);
        let mut n = Notifier::new(true, Box::new(StandIn::every()));
        let files = run(&cfg, &mut bench, &mut n).unwrap();
        let said = said.lock().unwrap().clone();
        assert_eq!(
            said.iter()
                .filter(|x| x.starts_with("Note: the recording lock could not be taken ("))
                .count(),
            1,
            "{said:?}"
        );
        assert_eq!(files.len(), 1, "recorded without it: {files:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The recording lock is not held while `icarus record --auto` only waits for the engine (the window may connect
    /// meanwhile), and is once the engine runs and the drive is recorded.
    #[test]
    fn waiting_for_the_engine_holds_no_lock() {
        let dir = scratch("lockwait");
        let lock = dir.join("state/icarus/recording.lock");
        let engine = Arc::new(AtomicBool::new(false));
        let opens = Arc::new(AtomicU32::new(0));
        let mut bench = Bench {
            engine: engine.clone(),
            dir: dir.to_path_buf(),
            opens: opens.clone(),
            refuse: Default::default(),
            die_after: None,
            later_vin: None,
            gps: None,
            stop_at: Instant::now() + Duration::from_secs(6),
            said: Default::default(),
            lock_seen: None,
            heard: None,
            fail_plans: 0,
            other: None,
            looks: 0,
            stop_after_reads: None,
        };
        let (l2, o2, e2) = (lock.clone(), opens.clone(), engine.clone());
        let watcher = std::thread::spawn(move || {
            let end = Instant::now() + Duration::from_secs(5);
            while o2.load(Ordering::SeqCst) == 0 && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(10));
            }
            // connected and waiting for the engine for a while: no lock
            std::thread::sleep(Duration::from_millis(500));
            let waiting = crate::reclock::held_in(&l2);
            e2.store(true, Ordering::SeqCst);
            let mut recording = false;
            while !recording && Instant::now() < end {
                recording = crate::reclock::held_in(&l2);
                std::thread::sleep(Duration::from_millis(10));
            }
            (waiting, recording)
        });
        let mut cfg = quick(true);
        cfg.lock = Some(lock.clone());
        let mut n = Notifier::new(true, Box::new(StandIn::every()));
        run(&cfg, &mut bench, &mut n).unwrap();
        let (waiting, recording) = watcher.join().unwrap();
        assert!(!waiting, "waiting for the engine holds no lock");
        assert!(recording, "a drive being recorded does");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Review of ICA-208: the adapter comes back on another vehicle (its VIN differs) after dropping mid-recording: the
    /// recording ends there, and the next one (a file of its own) is that vehicle's.
    #[test]
    fn another_vehicle_after_the_adapter_drops_ends_the_recording() {
        let dir = scratch("vin");
        let said = Arc::new(Mutex::new(Vec::new()));
        let mut bench = Bench {
            engine: Arc::new(AtomicBool::new(true)),
            dir: dir.to_path_buf(),
            opens: Default::default(),
            refuse: Default::default(),
            die_after: Some(120),
            later_vin: Some("5TFICARUSDONOR001"),
            gps: None,
            stop_at: Instant::now() + Duration::from_secs(3),
            said: said.clone(),
            lock_seen: None,
            heard: None,
            fail_plans: 0,
            other: None,
            looks: 0,
            stop_after_reads: None,
        };
        let desk = StandIn::every();
        let mut n = Notifier::new(false, Box::new(desk.clone()));
        let files = run(&quick(false), &mut bench, &mut n).unwrap();
        assert_eq!(files.len(), 2, "{files:?}");
        let said = said.lock().unwrap();
        assert!(
            said.iter()
                .any(|l| l.contains("another vehicle (5TFICARUSDONOR001)")),
            "{said:?}"
        );
        let titles: Vec<String> = desk.shown().into_iter().map(|x| x.0).collect();
        assert_eq!(
            titles.iter().filter(|t| *t == "Recording stopped").count(),
            2,
            "{titles:?}"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Review of ICA-208, and ICA-234 for every recording: a GPS that does not open is gone without: the drive is
    /// recorded with no position columns, and that is said and shown once, and written in the file's `# gps:` line.
    #[test]
    fn a_missing_gps_does_not_hold_up_a_drive() {
        let dir = scratch("gps");
        let said = Arc::new(Mutex::new(Vec::new()));
        let mut bench = Bench {
            engine: Arc::new(AtomicBool::new(true)),
            dir: dir.to_path_buf(),
            opens: Default::default(),
            refuse: Default::default(),
            die_after: None,
            later_vin: None,
            gps: Some("/nonexistent-icarus-test/ttyGPS".into()),
            stop_at: Instant::now() + Duration::from_millis(1500),
            said: said.clone(),
            lock_seen: None,
            heard: None,
            fail_plans: 0,
            other: None,
            looks: 0,
            stop_after_reads: None,
        };
        let desk = StandIn::every();
        let mut n = Notifier::new(false, Box::new(desk.clone()));
        let files = run(&quick(true), &mut bench, &mut n).unwrap();
        assert_eq!(files.len(), 1);
        let s = drivelog::series(&std::fs::read_to_string(&files[0]).unwrap()).unwrap();
        assert!(!s.t.is_empty() && s.find(&["gps latitude"]).is_none());
        let said = said.lock().unwrap();
        assert!(
            said.iter()
                .any(|l| l.contains("the GPS (/nonexistent-icarus-test/ttyGPS) did not open")),
            "{said:?}"
        );
        let titles: Vec<String> = desk.shown().into_iter().map(|x| x.0).collect();
        assert_eq!(
            titles,
            [
                "Recording started",
                "Recording without GPS",
                "Recording stopped"
            ]
        );
        let text = std::fs::read_to_string(&files[0]).unwrap();
        assert!(
            text.contains(
                "\n# gps: the GPS (/nonexistent-icarus-test/ttyGPS) did not open (/nonexistent-icarus-test/ttyGPS@9600: "
            ) && text.contains("): recording without positions\n"),
            "{text}"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// ICA-242 review: a listening GPS source's changes are said only once they have held 2 s, and at most once every
    /// 10 s, so a phone connecting and dropping over and over does not fill a recording's notes.
    #[test]
    fn gps_changes_are_said_sparingly() {
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let (waiting, connected, fixed) = ((false, false), (true, false), (true, true));
        let mut n = GpsNews::default();
        assert!(
            !n.see(waiting, at(0)),
            "the first state is the start's, already said"
        );
        // a peer flapping every half second for a minute: nothing held 2 s, nothing said
        for i in 1..=120 {
            let s = if i % 2 == 1 { connected } else { waiting };
            assert!(!n.see(s, at(i * 500)), "flap {i}");
        }
        // connected and held: said after 2 s, once
        assert!(!n.see(connected, at(60_000)));
        assert!(!n.see(connected, at(61_999)));
        assert!(n.see(connected, at(62_000)));
        assert!(!n.see(connected, at(63_000)));
        // a fix held 2 s, but within 10 s of the last note: waits for the gap, then said once
        assert!(!n.see(fixed, at(63_000)));
        assert!(
            !n.see(fixed, at(65_000)),
            "held, but the last note was 3 s ago"
        );
        assert!(n.see(fixed, at(72_000)));
        assert!(!n.see(fixed, at(80_000)));
        // a change that goes back before it holds is never said
        assert!(!n.see(waiting, at(90_000)));
        assert!(!n.see(fixed, at(91_000)));
        assert!(
            !n.see(waiting, at(95_000)),
            "a new change starts its own 2 s"
        );
        assert!(!n.see(waiting, at(96_999)));
        assert!(n.see(waiting, at(97_000)));
    }

    /// ICA-243: a recording of a vehicle that offers PID 33 has its own column of the elevation estimated from that
    /// pressure, filled from the last reading, and the GPS elevation column keeps what the receiver said.
    #[test]
    fn the_barometric_elevation_is_its_own_column() {
        let dir = scratch("baroelev");
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        let mut p = plan(&mut elm, &dir.join("gps"), false);
        p.gps = Some("sim".into());
        let mut r = Recorder::start(p).unwrap();
        assert!(
            r.pids.contains(&0x33),
            "the simulated vehicle offers PID 33"
        );
        let end = Instant::now() + Duration::from_secs(30);
        while r.gps.as_ref().unwrap().cells()[3].is_none() {
            assert!(Instant::now() < end, "no elevation from the receiver");
            std::thread::sleep(Duration::from_millis(50));
        }
        // PID 33 is read in turn: a few sweeps reach it, and later rows keep using it
        for i in 0..20 {
            r.sweep(&mut elm, &[], f64::from(i) * 0.5).unwrap();
        }
        let path = r.close().unwrap().remove(0);
        let s = drivelog::series(&std::fs::read_to_string(path).unwrap()).unwrap();
        let est = s
            .find(&["elevation from barometric"])
            .expect("the estimated column");
        let gps_col = s.find(&["gps elevation"]).unwrap();
        assert_ne!(est, gps_col);
        assert_eq!(s.names[est], gps::BARO_ELEVATION_COLUMN);
        let kpa = s.find(&["barometric pressure"]).unwrap();
        let k = s.cols[kpa]
            .iter()
            .flatten()
            .next()
            .copied()
            .expect("PID 33 read");
        let want = gps::elevation_from_pressure_m(k).unwrap();
        // independently of the helper: the standard-atmosphere formula written out
        let by_hand = 44330.0 * (1.0 - (k / 101.325_f64).powf(0.1903));
        assert!((want - by_hand).abs() < 1e-9);
        let got: Vec<f64> = s.cols[est].iter().flatten().copied().collect();
        assert!(!got.is_empty());
        assert!(
            got.iter().all(|g| (g - want).abs() < 0.06),
            "{got:?} {want}"
        );
        assert!(s.cols[gps_col].iter().flatten().all(|g| *g == 10.0));
    }

    /// ICA-234: the `# gps:` line says what a recording holds, in every part: a GPS with a fix (its four columns,
    /// elevation among them, filled), one with no fix yet (said at the start with a notice, its columns empty), and none
    /// chosen. The one without a fix is a stand-in on this computer's loopback sending made-up "no fix" sentences.
    #[test]
    fn the_gps_line_says_what_a_recording_holds() {
        use std::io::Write as _;
        let dir = scratch("gpsline");
        let header = |path: &Path| {
            let text = std::fs::read_to_string(path).unwrap();
            let hashes: Vec<String> = text
                .lines()
                .take_while(|l| l.starts_with('#'))
                .map(str::to_string)
                .collect();
            (text, hashes)
        };
        // with a fix (the simulated receiver)
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        let mut p = plan(&mut elm, &dir.join("fix"), false);
        p.gps = Some("sim".into());
        let mut r = Recorder::start(p).unwrap();
        assert_eq!(
            r.gps_start(),
            (
                "GPS: sim, with a fix: positions, elevation and GPS speed are recorded."
                    .to_string(),
                None
            )
        );
        // the elevation comes in the receiver's GGA sentence, after the RMC that gave the fix
        let end = Instant::now() + Duration::from_secs(30);
        while r.gps.as_ref().unwrap().cells()[3].is_none() {
            assert!(
                Instant::now() < end,
                "no elevation from the simulated receiver"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        r.sweep(&mut elm, &[], 0.0).unwrap();
        let path = r.close().unwrap().remove(0);
        let (text, hashes) = header(&path);
        assert_eq!(
            hashes.last().map(String::as_str),
            Some("# gps: sim: positions, elevation and GPS speed in its columns")
        );
        let s = drivelog::series(&text).unwrap();
        let elevation = s.find(&["gps elevation"]).expect("the elevation column");
        assert_eq!(s.cols[elevation][0], Some(10.0));
        // no fix yet: a receiver that answers with "no fix" only
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let receiver = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let line = format!(
                "{}\r\n",
                gps::sentence("GPRMC,120000.00,V,,,,,,,010126,,,N")
            );
            // until Icarus closes the connection
            while s.write_all(line.as_bytes()).is_ok() {
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        let mut p = plan(&mut elm, &dir.join("nofix"), false);
        p.gps = Some(format!("tcp:127.0.0.1:{port}"));
        let r = Recorder::start(p).unwrap();
        let (said, notice) = r.gps_start();
        assert!(said.contains("has no fix yet"), "{said}");
        assert_eq!(notice, Some("GPS without a fix"));
        let path = r.close().unwrap().remove(0);
        let (_, hashes) = header(&path);
        assert_eq!(
            hashes.last().cloned(),
            Some(format!(
                "# gps: tcp:127.0.0.1:{port}: no fix as this part began, its columns empty until one comes"
            ))
        );
        receiver.join().unwrap();
        // the recording settings did not read (ICA-234 review): said as such, with a notice, never as "none chosen"
        let mut p = plan(&mut elm, &dir.join("unread"), false);
        p.settings_error = Some("recording.toml: a made-up error".into());
        let r = Recorder::start(p).unwrap();
        let (said, notice) = r.gps_start();
        assert!(
            said.contains("the recording settings did not read (recording.toml: a made-up error)"),
            "{said}"
        );
        assert_eq!(notice, Some("Recording without GPS"));
        let path = r.close().unwrap().remove(0);
        let (_, hashes) = header(&path);
        assert_eq!(
            hashes.last().map(String::as_str),
            Some(
                "# gps: the recording settings did not read (recording.toml: a made-up error), so no GPS is \
                 followed: recording without positions"
            )
        );
        // none chosen: said, as it was not before
        let r = Recorder::start(plan(&mut elm, &dir.join("none"), false)).unwrap();
        assert!(r.gps_start().0.starts_with("GPS: none chosen"));
        let path = r.close().unwrap().remove(0);
        let (text, hashes) = header(&path);
        assert_eq!(
            hashes.last().map(String::as_str),
            Some("# gps: none chosen: no positions in this recording")
        );
        assert!(!text.contains("GPS latitude"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// ICA-87 in the shared recorder: a value read in turn that never answers is no longer asked after the watch.
    #[test]
    fn a_value_that_never_answers_stops_being_read() {
        let dir = scratch("prune");
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        let mut p = plan(&mut elm, &dir, false);
        p.offered.push(0x3D);
        let mut r = Recorder::start_pruning(p, 1.0).unwrap();
        assert!(r.rest.contains(&0x3D));
        let t0 = Instant::now();
        let mut notes = Vec::new();
        while t0.elapsed() < Duration::from_millis(2500) {
            notes.extend(
                r.sweep(&mut elm, &[], t0.elapsed().as_secs_f64())
                    .unwrap()
                    .notes,
            );
        }
        assert!(
            !r.rest.contains(&0x3D) && r.rest.contains(&0x46),
            "{:?}",
            r.rest
        );
        assert!(notes.iter().any(|n| n.contains("PID 3D")), "{notes:?}");
        r.close().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// One program per adapter: a recording that cannot have the port says so, naming it in use, and keeps waiting.
    #[test]
    fn a_port_in_use_is_said() {
        let (_master, path) = crate::port::tests::pty();
        let held = crate::port::open_serial(&path, 115200).unwrap();
        struct Busy(String, Vec<String>);
        impl Driver for Busy {
            fn open(&mut self) -> Result<Box<dyn Link>, String> {
                crate::elm::connect_target(&crate::port::Target::Serial {
                    path: self.0.clone(),
                    baud: 115200,
                })
                .map(|(e, _)| Box::new(e) as Box<dyn Link>)
            }
            fn plan(&mut self, _: &mut dyn Link) -> Result<Plan, String> {
                unreachable!()
            }
            fn stop(&self) -> Option<String> {
                (!self.1.is_empty()).then(|| "enough".into())
            }
            fn say(&mut self, line: &str) {
                self.1.push(line.into());
            }
        }
        let mut b = Busy(path, Vec::new());
        let mut n = Notifier::new(true, Box::new(StandIn::default()));
        assert!(run(&quick(true), &mut b, &mut n).unwrap().is_empty());
        assert!(
            b.1[0].starts_with("Waiting for the adapter") && b.1[0].contains("open"),
            "{:?}",
            b.1
        );
        assert!(
            b.1[0].contains("one connection at a time") || b.1[0].contains("one program at a time")
        );
        drop(held);
    }

    /// The simulated vehicle at an adapter's pace (ICA-218): each AT command takes `at` and each request to the vehicle
    /// `req`, roughly as an ELM327 over Bluetooth does; every command is logged. From the first command starting with
    /// `mute_on` the adapter says nothing more (a link that times out rather than breaks).
    struct Paced {
        car: SimCar,
        at: Duration,
        req: Duration,
        log: Arc<Mutex<Vec<String>>>,
        mute_on: Option<&'static str>,
        muted: bool,
    }

    impl crate::port::Port for Paced {
        fn send(&mut self, data: &[u8]) -> std::io::Result<()> {
            let cmd = String::from_utf8_lossy(data).trim().to_uppercase();
            if !cmd.is_empty() {
                self.log.lock().unwrap().push(cmd.clone());
                let at = cmd.starts_with("AT") || cmd.starts_with("ST");
                std::thread::sleep(if at { self.at } else { self.req });
                if self.mute_on.is_some_and(|m| cmd.starts_with(m)) {
                    self.muted = true;
                }
            }
            if self.muted {
                return Ok(());
            }
            self.car.send(data)
        }
        fn recv(&mut self, buf: &mut [u8], timeout: Duration) -> std::io::Result<usize> {
            if self.muted {
                std::thread::sleep(timeout.min(Duration::from_millis(20)));
                return Ok(0);
            }
            self.car.recv(buf, timeout)
        }
    }

    /// The paced vehicle's pace: an AT command and a request to the vehicle.
    const PACED_AT: Duration = Duration::from_millis(15);
    const PACED_REQ: Duration = Duration::from_millis(53);

    fn paced(car: SimCar, mute_on: Option<&'static str>) -> (Elm, Arc<Mutex<Vec<String>>>) {
        let log = Arc::new(Mutex::new(Vec::new()));
        let port = Paced {
            car,
            at: PACED_AT,
            req: PACED_REQ,
            log: log.clone(),
            mute_on,
            muted: false,
        };
        (Elm::connect(Box::new(port)).unwrap(), log)
    }

    /// What the paced vehicle's commands from `log` took in its own time: `PACED_AT` for each AT or ST command, `PACED_REQ`
    /// for each request. Counted, not measured: it does not depend on how busy the computer is (ICA-226).
    fn paced_time(log: &[String]) -> f64 {
        log.iter()
            .map(|c| {
                if c.starts_with("AT") || c.starts_with("ST") {
                    PACED_AT.as_secs_f64()
                } else {
                    PACED_REQ.as_secs_f64()
                }
            })
            .sum()
    }

    /// A recording of `secs` on the paced vehicle `car` watching `watch` (None: the defaults).
    struct PacedDrive {
        /// Rows a second by the clock, once settled (after the first 2 s).
        rate: f64,
        /// Rows a second in the paced vehicle's own time (`paced_time` of the commands sent for those rows): what a
        /// comparison of two recordings uses, since the clock's rate moves with the computer's load (ICA-226).
        own_rate: f64,
        series: drivelog::Series,
        /// What it said when it started.
        said: Vec<String>,
        /// The notes of its sweeps.
        notes: Vec<String>,
    }

    fn paced_drive(tag: &str, car: SimCar, watch: Option<&[&str]>, secs: f64) -> PacedDrive {
        let dir = scratch(tag);
        let (mut elm, log) = paced(car, None);
        let mut p = plan(&mut elm, &dir, true);
        if let Some(w) = watch {
            p.modules = p.modules.map(|m| m.watching(w));
        }
        let mut r = Recorder::start(p).unwrap();
        r.rate_after = secs / 2.0;
        let said = r.watch_lines();
        let mut notes = Vec::new();
        let t0 = Instant::now();
        // settled: after the first 2 s (one answer pending, one refusal asked twice, at the start)
        let (mut from, mut rows) = (None, 0usize);
        while t0.elapsed().as_secs_f64() < secs {
            let t = t0.elapsed().as_secs_f64();
            if t >= 2.0 && from.is_none() {
                from = Some(log.lock().unwrap().len());
            }
            let s = r.sweep(&mut elm, &[], t).unwrap();
            if from.is_some() && s.row {
                rows += 1;
            }
            notes.extend(s.notes.into_iter().chain(s.rate));
        }
        let own = paced_time(&log.lock().unwrap()[from.unwrap_or(0)..]);
        let paths = r.close().unwrap();
        let s = drivelog::series(&std::fs::read_to_string(&paths[0]).unwrap()).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        let late: Vec<f64> = s.t.iter().copied().filter(|t| *t >= 2.0).collect();
        let rate = match (late.first(), late.last()) {
            (Some(a), Some(b)) if b > a => (late.len() - 1) as f64 / (b - a),
            _ => 0.0,
        };
        PacedDrive {
            rate,
            own_rate: if own > 0.0 { rows as f64 / own } else { 0.0 },
            series: s,
            said,
            notes,
        }
    }

    /// ICA-218's done on the simulated vehicle: the watched module values (by default the gear and lock-up, in the
    /// transmission's request) are read in every sweep while the others rotate, which is said at the start, and the rows
    /// a second (said too) stay at `RATE_KEPT` or more of a recording that watches nothing (as before ICA-218). The first
    /// build kept 0.39 here. The two rates are compared in the paced vehicle's own time (its commands counted at their
    /// pace), not by the clock: the clock's ratio sat at 0.56 and fell under the floor on a busy computer (ICA-226).
    #[test]
    fn watched_module_values_come_every_sweep_and_the_rest_in_turn() {
        let unwatched = paced_drive("unwatched", SimCar::new(), Some(&[]), 6.0);
        let (before, old) = (unwatched.own_rate, &unwatched.series);
        assert!(
            unwatched.said[0].contains("nothing watched"),
            "{:?}",
            unwatched.said
        );
        let watched = paced_drive("watched", SimCar::new(), None, 6.0);
        let (rate, s, said, notes) = (
            watched.own_rate,
            &watched.series,
            &watched.said,
            &watched.notes,
        );
        assert!(
            said[0].contains("every sweep")
                && said[0].contains("gear, torque converter lock-up (701 22 1F11)")
                && !said[0].contains("1F01"),
            "{said:?}"
        );
        let rows = s.t.len();
        assert!(rows >= 8, "{rows} rows");
        let col = |name: &str| s.find(&[name]).unwrap_or_else(|| panic!("{name}"));
        let count = |c: usize| s.cols[c].iter().filter(|v| v.is_some()).count();
        // watched: in every row
        let atf = col("transmission fluid temperature (701 22 1f11)");
        assert_eq!(count(atf), rows, "{:?}", s.cols[atf]);
        // in turn: they still come, less often
        for name in [
            "knock correction (700 22 1f01)",
            "short-term fuel trim, bank 1 (700 22 1f02)",
            "idle speed control (7e0 21 a7)",
        ] {
            let n = count(col(name));
            assert!(n >= 1 && n < rows, "{name}: {n} of {rows}");
        }
        // before ICA-218 the transmission's request came only in its turn
        let a_old = old
            .find(&["transmission fluid temperature (701 22 1f11)"])
            .unwrap();
        let old_atf = old.cols[a_old].iter().filter(|v| v.is_some()).count();
        assert!(old_atf < old.t.len(), "{old_atf} of {}", old.t.len());
        // the rate kept (in the paced vehicle's own time), and said
        assert!(
            before > 0.0 && rate >= RATE_KEPT * before,
            "{rate:.2} rows a second watching, {before:.2} before, in the paced vehicle's own time"
        );
        let line = notes
            .iter()
            .find(|n| n.starts_with("Recording at "))
            .expect("the rate said");
        assert!(
            line.contains("rows a second") && line.contains("the watched module values every"),
            "{line}"
        );
        eprintln!(
            "ICA-218 on the paced simulated vehicle, in its own time: {before:.2} rows a second before, {rate:.2} watching \
             ({:.2}); by the clock {:.2} and {:.2} ({line})",
            rate / before,
            unwatched.rate,
            watched.rate
        );
    }

    /// Review of ICA-218: a module busy for good (7F 22 21 to every read) does not hold the sweep up: its slowdown is
    /// never waited out, so the standard values keep their pace (no gap of several seconds between rows).
    #[test]
    fn a_busy_module_does_not_hold_the_standard_values_up() {
        let d = paced_drive("busy", SimCar::new().busy_module(0x701), None, 5.0);
        let (rate, s) = (d.rate, &d.series);
        let gap = s.t.windows(2).map(|w| w[1] - w[0]).fold(0.0f64, f64::max);
        // one busy read (four sends, 300 ms apart: about 1.5 s) can still be in a sweep; waiting out the slowdown (up to
        // 2 s more, so 3.5 s) is not. By the clock, with room for a busy computer (ICA-226).
        assert!(gap < 2.5, "a gap of {gap:.2} s between rows");
        assert!(rate >= 1.5, "{rate:.2} rows a second");
        let atf = s
            .find(&["transmission fluid temperature (701 22 1f11)"])
            .unwrap();
        assert!(s.cols[atf].iter().all(Option::is_none), "busy: no answer");
        eprintln!(
            "ICA-218 review, a busy module: {rate:.2} rows a second, the longest gap {gap:.2} s"
        );
    }

    /// ICA-228: behind one gateway (the simulated Toyota's 750) a busy module rests alone: the body module (address byte
    /// 40) answers busy, and the tire pressure module (2A) beside it is still asked at once. The pacer's own waits are
    /// counted, not slept.
    #[test]
    fn a_busy_module_behind_a_gateway_rests_alone() {
        let profiles = crate::vehicles::builtin();
        let file = |ext: &str, kind: &str| {
            (
                format!("750.{ext}.toml"),
                format!(
                    "format = 1\n[module]\nname = \"{kind}\"\ntx = 0x750\nrx = 0x758\next = 0x{ext}\ntester = 0x{ext}\n\
                     kind = \"{kind}\"\n[[request]]\nservice = 0x22\nident = 0x2021\n\
                     [[request.value]]\nid = \"V\"\nname = \"Value\"\nbyte = 0\nbits = 8\n"
                ),
            )
        };
        let files = vec![
            (
                "set.toml".to_string(),
                "format = 1\nname = \"gateway\"\nmake = \"toyota\"\n\n[source]\nfrom = \"hand\"\n"
                    .to_string(),
            ),
            file("40", "body"),
            file("2A", "tpms"),
        ];
        let set = moddata::load_files(&files, "test", &profiles)
            .unwrap()
            .on_vehicle(&profiles, Some("toyota"));
        fn counted(_: Duration) {}
        fn never() -> Option<String> {
            None
        }
        let mut md = Modules::new(
            set,
            Scope::default(),
            Pacer::new(Instant::now, counted, never),
        );
        let at = |md: &Modules, ext: u8| {
            (0..md.items.len())
                .find(|i| md.item(*i).0.module.ext == Some(ext))
                .unwrap()
        };
        let (body, tires) = (at(&md, 0x40), at(&md, 0x2A));
        let mut elm = Elm::connect(Box::new(SimCar::new().busy_module(0x7_5040))).unwrap();
        let mut notes = Vec::new();
        assert_eq!(
            md.ask(body, &mut elm, &mut notes),
            Some(Err(Outcome::Refused(0x21))),
            "{notes:?}"
        );
        assert!(
            md.ask(body, &mut elm, &mut notes).is_none(),
            "the busy module rests"
        );
        assert!(
            matches!(md.ask(tires, &mut elm, &mut notes), Some(Ok(d)) if !d.is_empty()),
            "the module beside it does not: {notes:?}"
        );
    }

    /// ICA-269: one value that two modules answer to the same request (my truck's lock-up state, at the engine computer and
    /// the transmission's) is watched at the first; under another name, or in another request, both are.
    #[test]
    fn one_value_at_two_modules_is_watched_once() {
        let profiles = crate::vehicles::builtin();
        let watched_at = |ident: &str, name: &str| {
            let module = |tx: &str, kind: &str, ident: &str, name: &str| {
                (
                    format!("{tx}.toml"),
                    format!(
                        "format = 1\n[module]\nname = \"{kind}\"\ntx = 0x{tx}\nkind = \"{kind}\"\n\
                         [[request]]\nservice = 0x22\nident = {ident}\n\
                         [[request.value]]\nid = \"L{tx}\"\nname = \"{name}\"\nbyte = 0\nbits = 8\n"
                    ),
                )
            };
            let files = vec![
                (
                    "set.toml".to_string(),
                    "format = 1\nname = \"twice\"\nmake = \"toyota\"\n\n[source]\nfrom = \"hand\"\n"
                        .to_string(),
                ),
                module("700", "engine", "0x1F20", "Lock up state"),
                module("701", "transmission", ident, name),
            ];
            let set = moddata::load_files(&files, "test", &profiles)
                .unwrap()
                .on_vehicle(&profiles, Some("toyota"));
            fn never() -> Option<String> {
                None
            }
            let pacer = Pacer::new(Instant::now, std::thread::sleep, never);
            let md = Modules::new(set, Scope::default(), pacer);
            assert_eq!(md.items.len(), 2, "both still read");
            md.priority
                .iter()
                .map(|i| md.item(*i).0.module.tx)
                .collect::<Vec<_>>()
        };
        assert_eq!(watched_at("0x1F20", "Lock up state"), [0x700]);
        assert_eq!(watched_at("0x1F21", "Lock up state"), [0x700, 0x701]);
        assert_eq!(watched_at("0x1F20", "Lock up command"), [0x700, 0x701]);
    }

    /// ICA-265: a module whose requests never answer (the Tacoma's engine and transmission computers to service 21) is
    /// said once, as not answered on this vehicle, and all its requests are dropped with it; a module that answered and
    /// then went quiet still says it stopped answering. Each request is asked in turn twice over, as a recording does.
    #[test]
    fn a_module_that_never_answered_is_said_once_and_not_as_stopped() {
        let profiles = crate::vehicles::builtin();
        let module = |tx: &str, kind: &str, n: u8| {
            let mut t = format!(
                "format = 1\n[module]\nname = \"{kind}\"\ntx = 0x{tx}\nkind = \"{kind}\"\n"
            );
            for ident in 1..=n {
                t += &format!(
                    "[[request]]\nservice = 0x21\nident = 0x{ident:02X}\n\
                     [[request.value]]\nid = \"V{ident}\"\nname = \"Value {ident}\"\nbyte = 0\nbits = 8\n"
                );
            }
            (format!("{tx}.toml"), t)
        };
        let files = vec![
            (
                "set.toml".to_string(),
                "format = 1\nname = \"silent\"\nmake = \"toyota\"\n\n[source]\nfrom = \"hand\"\n"
                    .to_string(),
            ),
            module("7E0", "engine", 5),
            module("7E1", "transmission", 4),
        ];
        let set = moddata::load_files(&files, "test", &profiles)
            .unwrap()
            .on_vehicle(&profiles, Some("toyota"));
        fn counted(_: Duration) {}
        fn never() -> Option<String> {
            None
        }
        let mut md = Modules::new(
            set,
            Scope::default(),
            Pacer::new(Instant::now, counted, never),
        );
        assert_eq!(md.items.len(), 9);

        /// The engine computer (7E0) never answers service 21; the transmission's (7E1) answers while `awake`.
        struct Quiet {
            awake: bool,
        }
        impl Link for Quiet {
            fn request(
                &mut self,
                _: &[u8],
            ) -> Result<Vec<crate::elm::Answer>, crate::elm::ObdError> {
                unreachable!()
            }
            fn request_to(
                &mut self,
                tx: u32,
                rx: u32,
                data: &[u8],
            ) -> Result<Vec<crate::elm::Answer>, crate::elm::ObdError> {
                Ok(match (tx, data) {
                    (0x7E1, [0x21, ident]) if self.awake => vec![crate::elm::Answer {
                        from: format!("{rx:03X}"),
                        data: vec![0x61, *ident, 42],
                    }],
                    _ => Vec::new(),
                })
            }
            fn protocol(&self) -> crate::elm::Protocol {
                crate::elm::Protocol::Can11At500
            }
            fn adapter(&self) -> String {
                "quiet".into()
            }
            fn voltage(&mut self) -> Option<f64> {
                None
            }
        }
        let mut link = Quiet { awake: true };
        let mut notes = Vec::new();
        let turn = |md: &mut Modules, link: &mut Quiet, notes: &mut Vec<String>| {
            for i in 0..md.items.len() {
                if md.asked[i] {
                    md.ask(i, link, notes);
                }
            }
        };
        // the transmission answers every request once, then goes quiet (the ignition off) for two turns
        turn(&mut md, &mut link, &mut notes);
        link.awake = false;
        turn(&mut md, &mut link, &mut notes);
        turn(&mut md, &mut link, &mut notes);

        let engine: Vec<&String> = notes
            .iter()
            .filter(|n| n.starts_with("Module data 7E0"))
            .collect();
        assert_eq!(
            engine.len(),
            1,
            "one line for the engine computer: {notes:?}"
        );
        assert!(
            engine[0].contains("not answered on this vehicle") && !engine[0].contains("stopped"),
            "{engine:?}"
        );
        assert!(
            engine[0].contains("21 01, 21 02, 21 03, 21 04, 21 05 (5 values)"),
            "{engine:?}"
        );
        let transmission: Vec<&String> = notes
            .iter()
            .filter(|n| n.starts_with("Module data 7E1"))
            .collect();
        assert_eq!(transmission.len(), 1, "{notes:?}");
        assert!(
            transmission[0].contains("7E1 stopped answering (ignition off?)")
                && !transmission[0].contains("not answered on this vehicle"),
            "{transmission:?}"
        );
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert!(
            md.asked.iter().all(|a| !a),
            "every request of both is dropped"
        );

        // ICA-269: remembered beside the vehicle's state, and after the third such drive left out of the next one, columns
        // and all, while the module that answered stays
        let dir = scratch("silent");
        let state = dir.join("module-data.toml");
        let beside = || crate::silent::Silent::beside(Some(&state));
        let next = |set: &Loaded| {
            let scope = Scope {
                silent: beside(),
                ..Default::default()
            };
            Modules::new(set.clone(), scope, Pacer::new(Instant::now, counted, never))
        };
        for drive in 0..3 {
            assert_eq!(next(&md.set).items.len(), 9, "drive {drive}");
            md.scope.silent = beside();
            md.keep_silent().unwrap();
        }
        let after = next(&md.set);
        assert_eq!(after.items.len(), 4);
        assert!((0..4).all(|i| after.item(i).0.module.tx == 0x7E1));
        assert_eq!(after.left_out.len(), 1, "one line: {:?}", after.left_out);
        assert!(
            after.left_out[0].starts_with("5 request(s) not answered on the last 3 drives")
                && after.left_out[0].contains("(7E0 21 01, 21 02, 21 03, 21 04, 21 05)"),
            "{:?}",
            after.left_out
        );
    }

    /// Review of ICA-218: a link that stops answering during the module requests ends them for that sweep (one time-out,
    /// not one a request), so the next standard read finds the adapter gone at once.
    #[test]
    fn a_link_that_times_out_ends_the_module_requests() {
        let dir = scratch("mute");
        let (mut elm, log) = paced(SimCar::new(), Some("221F01"));
        let mut p = plan(&mut elm, &dir, true);
        // two watched requests, the engine's first (by module): its time-out must end the sweep's module requests
        p.modules = p.modules.map(|m| m.watching(&["knock correction", "gear"]));
        assert_eq!(p.modules.as_ref().unwrap().priority.len(), 2);
        let mut r = Recorder::start(p).unwrap();
        let sent = |log: &Arc<Mutex<Vec<String>>>| {
            log.lock().unwrap().iter().any(|c| c.starts_with("221F01"))
        };
        let mut took = Duration::ZERO;
        for k in 0..5 {
            let t0 = Instant::now();
            let s = r.sweep(&mut elm, &[], k as f64).unwrap();
            took = t0.elapsed();
            assert!(s.row, "the standard values written");
            if sent(&log) {
                break;
            }
            std::thread::sleep(moddata::MIN_EVERY);
        }
        let log = log.lock().unwrap();
        let at = log.iter().position(|c| c.starts_with("221F01")).unwrap();
        assert!(
            !log[at + 1..]
                .iter()
                .any(|c| c.starts_with("22") || c.starts_with("21")),
            "nothing asked after the time-out: {:?}",
            &log[at..]
        );
        assert!(took < Duration::from_secs(8), "one time-out: {took:?}");
        drop(log);
        r.close().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Review of ICA-218: matching by whole words, one request a module and name (the most often asked, then the shortest),
    /// never a request asked every minute or less often, at most `PRIORITY_PER_SWEEP` a sweep taking turns, nothing
    /// re-sent within the pacer's floor, and what found nothing said in the right words.
    #[test]
    fn the_watch_picks_its_requests_and_says_what_it_could_not() {
        assert!(
            watched("Lock up state", "lockup") && watched("torque converter lock-up", "lock up")
        );
        assert!(watched("Torque converter lockup", "lock-up"));
        assert!(!watched("Clock update", "lock up") && !watched("Gearbox oil", "gear"));
        assert!(
            watched("Current gear", "gear")
                && watched("Shift SW status, parking", "shift sw status")
        );
        assert!(!watched("Knock feedback value", "knock correction") && !watched("Gear", ""));
        assert!(watched("Cylinder #1 misfire count", "cylinder 1"));
        // one request a module: 22 1F06 and 22 1F07 both carry "bytes"; the shorter answer is the one watched
        let m = sim_modules().watching(&["bytes"]);
        assert_eq!(m.watching, vec!["22 1F07 (3 bytes) (700 22 1F07)"]);
        // a request asked every minute or less often is left in turn
        let mut m = sim_modules();
        for r in m.set.modules.iter_mut().flat_map(|m| m.requests.iter_mut()) {
            if r.ident == 0x1F01 {
                r.every = Some(3600.0);
            }
        }
        let m = m.watching(&["knock correction"]);
        assert!(m.priority.is_empty());
        assert!(
            m.watch_lines()[1]
                .contains("only in request(s) read every 60 s or less often (700 22 1F01)"),
            "{:?}",
            m.watch_lines()
        );
        // what found nothing: a name no value has, one only a request the gates leave out carries, a none among names
        let mut m = sim_modules().watching(&[
            "knock correction",
            "fuel trim",
            "idle speed control",
            "gear",
            "a value nobody has",
            "a value behind a session",
            "none",
        ]);
        let said = m.watch_lines();
        assert!(said[0].contains("2 a sweep in turn"), "{said:?}");
        assert!(
            said.iter()
                .any(|l| l.contains("no value of the set sim is named \"a value nobody has\"")),
            "{said:?}"
        );
        assert!(
            said.iter().any(|l| l.contains(
                "\"a value behind a session\" is only in request(s) the gates leave out (700 22 1F05)"
            )),
            "{said:?}"
        );
        assert!(
            said.iter().any(|l| l.contains("\"none\" was ignored")),
            "{said:?}"
        );
        assert_eq!(m.priority.len(), 4);
        // two a sweep at most, taking turns: within four sweeps a real adapter's time apart, each comes
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        let mut seen = std::collections::BTreeSet::new();
        let mut notes = Vec::new();
        for _ in 0..4 {
            let sent: Vec<usize> = m
                .phase(&mut elm, &mut notes)
                .into_iter()
                .map(|x| x.0)
                .filter(|i| m.priority.contains(i))
                .collect();
            assert!(
                !sent.is_empty() && sent.len() <= PRIORITY_PER_SWEEP,
                "{sent:?}"
            );
            seen.extend(sent);
            std::thread::sleep(moddata::MIN_EVERY);
        }
        let still: Vec<usize> = m.priority.iter().copied().filter(|i| m.asked[*i]).collect();
        assert!(still.iter().all(|i| seen.contains(i)), "{still:?} {seen:?}");
        // watching nothing puts every request back in turn
        let m = m.watching::<&str>(&[]);
        assert!(m.priority.is_empty() && m.watch_lines()[0].contains("nothing watched"));
    }

    /// Watch lists' slower entries (the review of the watch lists: knock and the gear keep their every-sweep pace): a
    /// slow request is read in the place of the request in turn, beside the watched one, never as one more in the sweep's
    /// two; one that rides in a request read every sweep already is said so; one the set does not have is named.
    #[test]
    fn slower_watched_values_take_the_turns_place() {
        let mut m = sim_modules().watching(&["gear"]).watching_slow(&[
            "intake air temperature",
            "transmission fluid temperature",
            "a made-up value",
        ]);
        let lines = m.watch_lines();
        assert!(
            lines
                .iter()
                .any(|l| l.starts_with("Module data watched more slowly")
                    && l.contains("intake air temperature (700 22 ")),
            "{lines:?}"
        );
        assert!(
            lines.iter().any(|l| l.contains(
                "\"transmission fluid temperature\" come(s) with a value read every sweep (701 22 1F11)"
            )),
            "{lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|l| l.contains("no value of the set sim is named \"a made-up value\"")),
            "{lines:?}"
        );
        let (slow, fast) = (m.slow.clone(), m.priority.clone());
        assert_eq!((slow.len(), fast.len()), (1, 1));
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        let mut notes = Vec::new();
        let mut sweep = |m: &mut Modules| -> Vec<usize> {
            m.phase(&mut elm, &mut notes).iter().map(|x| x.0).collect()
        };
        let asked = sweep(&mut m);
        assert_eq!(
            asked,
            [slow[0], fast[0]],
            "the slow one in the turn's place, then the watched one"
        );
        // not due again until SLOW_EVERY has gone by (its last read moved past now, so no clock is waited on): the turns
        // in between go to the requests read in turn again
        m.slow_last = Some(Instant::now() + Duration::from_secs(3600));
        let mut in_turn = Vec::new();
        for _ in 0..4 {
            in_turn.extend(sweep(&mut m));
        }
        assert!(!in_turn.contains(&slow[0]), "{in_turn:?}");
        assert!(
            in_turn.iter().any(|i| *i != slow[0] && *i != fast[0]),
            "the turn's requests come back: {in_turn:?}"
        );
        // once SLOW_EVERY has gone by, the next turn is the slow one's again
        m.slow_last = Some(Instant::now() - SLOW_EVERY);
        let mut later = Vec::new();
        for _ in 0..2 {
            later.extend(sweep(&mut m));
        }
        assert!(later.contains(&slow[0]), "{later:?}");
    }

    /// Review of ICA-218: two sweeps in quick succession (a fast adapter) do not send a watched request twice within the
    /// pacer's floor.
    #[test]
    fn a_watched_request_is_not_sent_again_within_the_floor() {
        let mut m = sim_modules();
        let watched = m.priority.clone();
        assert_eq!(watched.len(), 1, "the transmission's request");
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        let mut notes = Vec::new();
        let first = m.phase(&mut elm, &mut notes);
        assert!(first.iter().any(|x| x.0 == watched[0]), "{first:?}");
        let t = Instant::now();
        let second = m.phase(&mut elm, &mut notes);
        assert!(t.elapsed() < moddata::MIN_EVERY);
        assert!(!second.iter().any(|x| x.0 == watched[0]), "{second:?}");
        std::thread::sleep(moddata::MIN_EVERY);
        assert!(m
            .phase(&mut elm, &mut notes)
            .iter()
            .any(|x| x.0 == watched[0]));
    }

    /// ICA-233 review: a stand-in found in the remembered adapter's file is never taken (the service would open it).
    #[test]
    fn a_remembered_stand_in_is_never_taken() {
        let dir = scratch("remembered");
        let p = dir.join("adapter");
        for spec in [
            "sim",
            "sim:drive",
            "sim:off",
            "sim:j2534",
            "replay:/x",
            "tcp:127.0.0.1:35000",
        ] {
            std::fs::write(&p, format!("{spec}\n")).unwrap();
            assert_eq!(remembered_in(&p), None, "{spec}");
        }
        std::fs::write(&p, "bt:AA:BB:CC:DD:EE:01\n").unwrap();
        assert_eq!(remembered_in(&p).as_deref(), Some("bt:AA:BB:CC:DD:EE:01"));
        assert_eq!(remembered_in(&dir.join("none")), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The window's file from before watch lists: a name a line, a line beginning with # a comment (a # inside a name
    /// is part of it), `none` alone for nothing, the defaults when empty.
    #[test]
    fn the_watch_file_reads_back() {
        let all: Vec<String> = WATCH_DEFAULT.iter().map(|w| w.to_string()).collect();
        assert_eq!(parse_watch("# only a comment\n\n"), all);
        assert_eq!(
            parse_watch("Knock feedback\ngear\n"),
            ["Knock feedback", "gear"]
        );
        assert_eq!(
            parse_watch("Cylinder #1 misfire count\n   # a comment\nnone\ngear\n"),
            vec!["Cylinder #1 misfire count", "none", "gear"],
            "none among names is kept (and said ignored)"
        );
        assert!(parse_watch("none\n# nothing watched\nNONE\n").is_empty());
    }

    #[test]
    fn the_module_line_and_cells() {
        assert_eq!(
            module_data_of(&format!(
                "# adapter: x\n{}\ntime_s\n",
                module_line("toyota-tacoma", Some(2017))
            )),
            Some(("toyota-tacoma".into(), Some(2017)))
        );
        assert_eq!(
            module_data_of(&format!("{}\n", module_line("s", None))),
            Some(("s".into(), None))
        );
        assert_eq!(module_data_of("time_s\n"), None);
        assert_eq!(cell_text(&Cell::Text("a, \"b\"".into())), "\"a, b\"");
        assert_eq!(cell_text(&Cell::Num(1.234)), "1.23");
        let (fast, rest) = drive_set(&[0x05, 0x06, 0x0C, 0x2F, 0x34]);
        assert_eq!(
            (fast, rest),
            (vec![0x0C, 0x06, 0x34], vec![0x05, 0x2F]),
            "engine speed first, the rest in turn"
        );
    }

    /// ICA-127 review: a recording made with no vehicle behind the adapter says so in its second line, in every part:
    /// on the simulated vehicle and on a replayed capture, as the link itself says (`Link::stand_in`); a link to a
    /// vehicle writes no such line. Readers know such a file as nobody's drive.
    #[test]
    fn a_recording_on_a_stand_in_says_so_in_its_header() {
        let dir = scratch("standin");
        let record = |link: &mut dyn Link, sub: &str| -> Vec<String> {
            let p = Plan {
                stand_in: link.stand_in(),
                vehicle: None,
                ..plan(link, &dir.join(sub), false)
            };
            let mut r = Recorder::start(p).unwrap();
            r.sweep(link, &[], 0.0).unwrap();
            let paths = r.close().unwrap();
            let text = std::fs::read_to_string(&paths[0]).unwrap();
            drivelog::hashes(&text)
                .into_iter()
                .map(str::to_string)
                .collect()
        };
        let mut sim = Elm::connect(Box::new(SimCar::new())).unwrap();
        let on_sim = record(&mut sim, "sim");
        assert!(on_sim[0].starts_with("# adapter: "));
        assert_eq!(
            on_sim[1],
            "# stand-in: the simulated vehicle (no vehicle: this is not a drive of any vehicle of mine)"
        );
        assert!(on_sim[2].starts_with("# began: "), "{on_sim:?}");
        assert!(drivelog::made_on_stand_in(&on_sim));
        let capture = ">ATH1\nOK\n>0100\n7E8 06 41 00 08 18 00 00\n>010C\n7E8 04 41 0C 1F 40\n";
        let car = crate::replay::ReplayCar::new(crate::replay::read(capture.as_bytes()).unwrap());
        let mut replay = Elm::listen(Box::new(car), 6).unwrap();
        let on_replay = record(&mut replay, "replay");
        assert_eq!(
            on_replay[1],
            "# stand-in: a replayed capture (no vehicle: this is not a drive of any vehicle of mine)"
        );
        assert!(drivelog::made_on_stand_in(&on_replay));
        // a link to a vehicle (stood in for here, as these tests do): no such line
        let real = {
            let p = plan(&mut sim, &dir.join("real"), false);
            let mut r = Recorder::start(p).unwrap();
            r.sweep(&mut sim, &[], 0.0).unwrap();
            std::fs::read_to_string(&r.close().unwrap()[0]).unwrap()
        };
        assert!(
            !real.contains("# stand-in:") && !drivelog::made_on_stand_in(&drivelog::hashes(&real))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
