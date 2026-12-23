//! The identifier sweep (ICA-126): Icarus finds a module's identifiers itself. `icarus obd discover [MODULE]` walks the
//! bit maps of a module's local identifiers and then its data identifiers by priority; `icarus obd find MODULE` asks one
//! module for every local identifier from 01 to FF. Both are reads, through ICA-125's allow-list (`allowed(To::Swept,
//! ..)`: the reads of `discover` and `22` of any identifier but those `never_swept` names), the pacer (50 ms or more
//! between requests), and the vehicle's record, one module at a time. I start it, never a tool: nothing here is
//! reachable from `icarus mcp`, which may only read what the sweep left (CONTRACTS.md).
//!
//! **Who is swept.** A module is swept only when it is listed: the vehicle's profile (built in, or my file for the make)
//! names it, or the module-data set chosen for the vehicle gives its file a kind outside the fenced ones (the rule
//! `Vehicle::kept_to_identity` holds all reads of discovery to). A module that is not listed, an airbag or occupant
//! module, an immobilizer, smart-key or certification module, and a chassis or driver-assist module (the gate asbuilt
//! shares, ICA-100, which lets only the identifiers a module's own file lists through) get **identity reads only**: the
//! standard identification values Icarus already reads (`uds::IDENTITY` but the VIN), no bit map, no block, no sweep.
//! There is no opt-in. FA00-FAFF and F200-F3FF are never asked.
//!
//! **Order.** `discover`: the bit maps (21 00, 20, 40...) on a make whose profile says its modules keep them, each local
//! identifier they list; then data identifiers by high byte: 01, 10-16, 1A-1F, 20, 23, 28, 2A-2B (the ones I have seen
//! Toyota's modules answer on), then every other, 00 to FF in each. `find`: 21 01 to 21 FF. An identifier already in
//! the vehicle's record as answered or refused is not asked again (a sweep resumes where the record says it was).
//! A map's own identifier is not a value: it is shown as a map.
//!
//! **Conditions.** Ignition on, engine off, parked, and nothing here checks that alone. The voltage comes from the link,
//! else from PID 42 (control module voltage); a sweep stops below 12.2 V. Past 15 minutes it needs a maintainer on the
//! battery, which I attest (`Options::charger`, logged); with neither reading (no voltage from the link, none from PID
//! 42) a charger I attest allows 15 minutes at most, and without one nothing starts. It pauses (and asks nothing) while
//! road speed is above 0 or cannot be read, and goes on when it is 0 again; after two minutes of that it ends,
//! resumable. It ends on a module that goes silent (the pacer's three reads in a row) or whose identity changed (it
//! reset), and the whole sweep ends on any trouble code new since it began (the codes are read before, every
//! `Options::check_every` requests and after), a voltage too low, Ctrl+C, or the session's cap (30 minutes). No code is
//! ever cleared: the allow-list has no such request, and the conditions only read.
//!
//! **Results.** Each identifier that answers is written as an unnamed placeholder in a module-data set (`placeholders`:
//! its bytes as hex, "not named, not checked", unverified: `icarus data` names them, `icarus obd suggest` proposes);
//! each refusal reaches the vehicle's record through the link as every request to one module does; a 33 (security
//! access denied) is kept as "exists, locked", never worked around. Nothing is sent to Norn, and nothing from the
//! immobilizer, smart-key or certification modules is ever kept: they are never swept.

use super::*;
use crate::record::{self, Record};
use icarus_core::moddata::{Ids, ModuleDef, RequestDef, SetInfo, Source, ValueDef, ValueKind};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

/// The most a session sweeps, all its modules together.
pub const SESSION_CAP: Duration = Duration::from_secs(30 * 60);
/// Past this a maintainer on the battery is needed, and with no voltage to read this is all a sweep may take.
pub const UNATTENDED: Duration = Duration::from_secs(15 * 60);
/// A sweep stops when the battery reads below this (volts).
pub const MIN_VOLTS: f64 = 12.2;
/// The conditions (speed, voltage, codes) are read once this many requests.
pub const CHECK_EVERY: usize = 20;
/// The module's identity is read again once this many requests: another answer is a module that reset.
pub const IDENTITY_EVERY: usize = 100;
/// How often a paused sweep looks at the speed again, and how long it waits before it ends (resumable).
pub const PAUSE_POLL: Duration = Duration::from_secs(2);
pub const PAUSE_MAX: Duration = Duration::from_secs(120);
/// How many reads in a row refused the same way for now end a module's sweep (a module that refuses all alike).
pub const SAME_REFUSALS_IN_SWEEP: usize = 64;
/// The requests one module's sweep may send: every identifier, each asked once more, and the spare.
const BUDGET: usize = 2 * 0x1_0000 + SPARE;

/// The high bytes of the data identifiers asked first: the ones Toyota's modules have been seen to answer on.
pub const PRIORITY: [RangeInclusive<u8>; 7] = [
    0x01..=0x01,
    0x10..=0x16,
    0x1A..=0x1F,
    0x20..=0x20,
    0x23..=0x23,
    0x28..=0x28,
    0x2A..=0x2B,
];

/// The data identifiers a sweep asks, in order: the `PRIORITY` high bytes first, then every other, low byte 00 to FF in
/// each, without the ones `never_swept` names.
pub fn data_ids() -> impl Iterator<Item = u16> {
    let first = |hi: u8| PRIORITY.iter().any(|r| r.contains(&hi));
    let prior = PRIORITY.iter().flat_map(|r| r.clone());
    let rest = (0u8..=0xFF).filter(move |hi| !first(*hi));
    prior
        .chain(rest)
        .flat_map(|hi| (0u8..=0xFF).map(move |lo| u16::from_be_bytes([hi, lo])))
        .filter(|d| !never_swept(*d))
}

/// What the sweep does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Bit maps, then data identifiers by priority.
    Discover,
    /// Local identifiers 01-FF of one module.
    Find,
}

/// What a sweep is told.
#[derive(Clone, Debug)]
pub struct Options {
    pub mode: Mode,
    /// A charger or maintainer is on the battery, as I say (logged): past 15 minutes, and with no voltage to read, a
    /// sweep needs one.
    pub charger: bool,
    /// The session's cap (`SESSION_CAP`).
    pub cap: Duration,
    pub check_every: usize,
    pub identity_every: usize,
    /// Only the data identifiers in this range (`--range`), in `data_ids`' order.
    pub range: Option<RangeInclusive<u16>>,
}

impl Options {
    pub fn new(mode: Mode) -> Options {
        Options {
            mode,
            charger: false,
            cap: SESSION_CAP,
            check_every: CHECK_EVERY,
            identity_every: IDENTITY_EVERY,
            range: None,
        }
    }
}

/// What the vehicle is read for, besides the module: the conditions a sweep holds to. `StandardVitals` reads them from
/// the link; a test scripts them. Each read is a service 01 or 03/07 read Icarus already makes.
pub trait Vitals {
    /// The battery's voltage: the link's own measure, else PID 42.
    fn volts(&mut self, link: &mut dyn Link) -> Option<f64>;
    /// Road speed in km/h (PID 0D), None when it cannot be read.
    fn speed_kmh(&mut self, link: &mut dyn Link) -> Option<f64>;
    /// The trouble codes stored and pending now, None when they cannot be read.
    fn codes(&mut self, link: &mut dyn Link) -> Option<BTreeSet<String>>;
}

/// The vitals as the standard reads give them.
pub struct StandardVitals;

impl Vitals for StandardVitals {
    fn volts(&mut self, link: &mut dyn Link) -> Option<f64> {
        link.voltage().filter(|v| *v > 0.0).or_else(|| {
            j1979::read(link, 0x42)
                .ok()
                .and_then(|r| r.first().map(|r| r.value))
        })
    }
    fn speed_kmh(&mut self, link: &mut dyn Link) -> Option<f64> {
        j1979::read(link, 0x0D)
            .ok()
            .and_then(|r| r.first().map(|r| r.value))
    }
    fn codes(&mut self, link: &mut dyn Link) -> Option<BTreeSet<String>> {
        let mut all = BTreeSet::new();
        for kind in [j1979::DtcKind::Stored, j1979::DtcKind::Pending] {
            for (from, _, codes) in j1979::dtcs(link, kind).ok()? {
                all.extend(codes.into_iter().map(|c| format!("{from} {c}")));
            }
        }
        Some(all)
    }
}

/// The requests the vehicle's record already holds for a module, by (service, identifier): an identifier that answered,
/// or was refused for good (`moddata::lasting_refusal`: not there, or security access), is done; one that went
/// unanswered, was busy, or was refused for now (conditions not correct, an incorrect length: the state the vehicle was
/// in) is asked again on the next run. The bit maps' own identifiers are read again whatever the record says (`Step::Map`).
pub type Done = BTreeSet<(u8, u16)>;

/// `Done` for the module at `tx` (behind a gateway, `ext`) from the vehicle's record: where a sweep resumes.
pub fn done_in(rec: &Record, tx: u32, ext: Option<u8>) -> Done {
    rec.module(&record::module_name(tx, ext))
        .into_iter()
        .filter(|e| match e.got.as_str() {
            "data" => true,
            "refused" => e.code.is_some_and(moddata::lasting_refusal),
            _ => false,
        })
        .filter_map(
            |e| match icarus_core::moddata::parse_hex(&e.request).ok()?.as_slice() {
                [0x22, h, l] => Some((0x22, u16::from_be_bytes([*h, *l]))),
                [0x21, i] => Some((0x21, u16::from(*i))),
                _ => None,
            },
        )
        .collect()
}

/// An identifier that answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub service: u8,
    pub ident: u16,
    /// The data after the echo, a VIN in it masked.
    pub data: Vec<u8>,
}

impl Found {
    /// "22 1F06", "21 04".
    pub fn label(&self) -> String {
        if self.service == 0x22 {
            format!("22 {:04X}", self.ident)
        } else {
            format!("{:02X} {:02X}", self.service, self.ident)
        }
    }
}

/// How one module's sweep ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    /// Every identifier of its plan was asked (or was in the record).
    Finished,
    /// Ended, and why; what was found stays found.
    Stopped(String),
    /// Paused for speed and not resumed in time; the record says where it was.
    Paused(String),
    /// Only its identity was read, and why.
    IdentityOnly(String),
    /// Nothing was sent, and why.
    NotStarted(String),
}

/// One module's sweep.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModuleReport {
    pub label: String,
    /// The identification values read, as shown.
    pub identity: Vec<(u16, Got)>,
    pub found: Vec<Found>,
    /// Identifiers that exist but are locked (7F 33), as (service, identifier).
    pub locked: Vec<(u8, u16)>,
    /// The bit maps that answered, by base.
    pub maps: Vec<(u8, [u8; 4])>,
    /// Identifiers asked by the sweep, and left alone as the record has them.
    pub asked: usize,
    pub resumed: usize,
    pub refused: usize,
    pub end: End,
}

/// A whole session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub modules: Vec<ModuleReport>,
    /// Trouble codes that were not there when the sweep began.
    pub new_codes: Vec<String>,
    /// What was attested and checked, in order, for the log.
    pub log: Vec<String>,
    /// Why the whole session ended, when it ended before its modules did.
    pub ended: Option<String>,
    pub elapsed: Duration,
}

/// The kinds of reads a module gets when it is swept: its identity read, which every module gets.
fn identity_dids() -> Vec<u16> {
    uds::IDENTITY
        .iter()
        .map(|(d, _)| *d)
        .filter(|d| *d != 0xF190)
        .collect()
}

/// Whether the sweep goes through the module at `m`: Ok when it is listed and of no fenced kind and not a chassis or
/// driver-assist module; the reason it gets identity reads only otherwise. Nothing is sent to find out.
fn full_sweep(v: &Vehicle, reach: Reach, m: &ModuleAddr, says: &[&str]) -> Result<(), String> {
    if let Some(why) = v.kept_to_identity(m, says) {
        return Err(why);
    }
    match v.plan(reach, m, says, Some((0x22, 0..=0xFFFF)))? {
        Sweep::Whole => Ok(()),
        Sweep::Listed(_) => Err(
            "a chassis or driver-assist module: identity only unless its module-data file lists the identifiers to read"
                .into(),
        ),
    }
}

/// The state of one session: the clock, the conditions, the codes at the start.
struct Session<'o> {
    opts: &'o Options,
    start: Instant,
    /// The time the session may take, once it has begun.
    limit: Duration,
    baseline: Option<BTreeSet<String>>,
    volts_known: bool,
    began: bool,
    since: usize,
    log: Vec<String>,
    new_codes: BTreeSet<String>,
}

/// How far a stop reaches: the whole session (the vehicle, the clock, me) or only the module it happened to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Span {
    Session,
    Module,
}

/// What the conditions say before the next request.
enum Tick {
    Go,
    Stop(Span, String),
    Pause(String),
}

impl Session<'_> {
    /// Waits out the gap and then lets `f` read the vehicle for the conditions, so the next request waits its gap after.
    fn other<R>(pacer: &mut Pacer, f: impl FnOnce() -> R) -> R {
        pacer.paced_other(f)
    }

    /// The conditions once, before the first request of the session: voltage and charger, speed, the codes now.
    fn begin(
        &mut self,
        link: &mut dyn Link,
        pacer: &mut Pacer,
        vitals: &mut dyn Vitals,
    ) -> Result<(), String> {
        self.began = true;
        self.start = pacer.now();
        let volts = Self::other(pacer, || vitals.volts(link));
        self.limit = self.opts.cap;
        match volts {
            Some(v) if v < MIN_VOLTS => {
                return Err(format!(
                    "the battery reads {v:.1} V, below {MIN_VOLTS} V: a sweep does not start"
                ))
            }
            Some(v) => {
                self.volts_known = true;
                self.log
                    .push(format!("battery {v:.1} V at the start (above {MIN_VOLTS} V)"));
                if self.opts.charger {
                    self.log
                        .push("a charger or maintainer on the battery, as I say".into());
                } else {
                    self.limit = self.limit.min(UNATTENDED);
                    self.log.push(format!(
                        "no maintainer attested: the sweep ends at {} minutes (--charger says one is on)",
                        UNATTENDED.as_secs() / 60
                    ));
                }
            }
            None if self.opts.charger => {
                self.limit = self.limit.min(UNATTENDED);
                self.log.push(format!(
                    "no voltage reading (not from the link, not from PID 42); a charger on the battery, as I say, so the sweep takes {} minutes at most",
                    UNATTENDED.as_secs() / 60
                ));
            }
            None => {
                return Err(
                    "the battery's voltage can be read neither from the link nor from PID 42, and no charger is attested (--charger): a sweep does not start".into(),
                )
            }
        }
        match Self::other(pacer, || vitals.codes(link)) {
            Some(c) => self.baseline = Some(c),
            None => return Err("the trouble codes cannot be read, so a new one would not be seen: a sweep does not start".into()),
        }
        // parked: road speed 0 before the first request of any module (a pause that does not clear ends it, resumable)
        match self.speed_gate(link, pacer, vitals) {
            Tick::Go => Ok(()),
            Tick::Pause(why) | Tick::Stop(_, why) => Err(format!("{why}: a sweep does not start")),
        }
    }

    fn over(&self, pacer: &Pacer) -> bool {
        pacer.now().saturating_duration_since(self.start) >= self.limit
    }

    /// The conditions before one request: every `check_every` requests they are read; speed above 0 or unreadable pauses
    /// (nothing is asked meanwhile), anything else wrong stops.
    fn tick(&mut self, link: &mut dyn Link, pacer: &mut Pacer, vitals: &mut dyn Vitals) -> Tick {
        self.since += 1;
        if self.over(pacer) {
            return Tick::Stop(
                Span::Session,
                format!(
                    "the time limit ({} minutes) is reached",
                    self.limit.as_secs() / 60
                ),
            );
        }
        if self.since < self.opts.check_every.max(1) {
            return Tick::Go;
        }
        self.since = 0;
        self.check(link, pacer, vitals)
    }

    fn check(&mut self, link: &mut dyn Link, pacer: &mut Pacer, vitals: &mut dyn Vitals) -> Tick {
        let volts = Self::other(pacer, || vitals.volts(link));
        match volts {
            Some(v) if v < MIN_VOLTS => {
                return Tick::Stop(
                    Span::Session,
                    format!("the battery reads {v:.1} V, below {MIN_VOLTS} V"),
                )
            }
            None if self.volts_known => {
                return Tick::Stop(
                    Span::Session,
                    "the battery's voltage can no longer be read".into(),
                )
            }
            _ => {}
        }
        // a code that is new stops everything, and is shown
        match Self::other(pacer, || vitals.codes(link)) {
            Some(now) => {
                let fresh: Vec<String> = match &self.baseline {
                    Some(b) => now.difference(b).cloned().collect(),
                    None => Vec::new(),
                };
                if !fresh.is_empty() {
                    self.new_codes.extend(fresh.iter().cloned());
                    return Tick::Stop(
                        Span::Session,
                        format!("a new trouble code: {}", fresh.join(", ")),
                    );
                }
            }
            None => {
                return Tick::Stop(
                    Span::Session,
                    "the trouble codes can no longer be read".into(),
                )
            }
        }
        self.speed_gate(link, pacer, vitals)
    }

    /// Speed: above 0 or unreadable pauses (nothing is asked meanwhile) until it reads 0 again or the wait is over.
    fn speed_gate(
        &mut self,
        link: &mut dyn Link,
        pacer: &mut Pacer,
        vitals: &mut dyn Vitals,
    ) -> Tick {
        let mut waited = Duration::ZERO;
        loop {
            let speed = Self::other(pacer, || vitals.speed_kmh(link));
            match speed {
                Some(s) if s <= 0.0 => return Tick::Go,
                _ => {}
            }
            if waited >= PAUSE_MAX {
                return Tick::Pause(match speed {
                    Some(s) => format!("road speed stayed above 0 ({s:.0} km/h)"),
                    None => "road speed could not be read".into(),
                });
            }
            if let Some(why) = pacer.stopped() {
                return Tick::Stop(Span::Session, why);
            }
            (pacer.nap())(PAUSE_POLL);
            waited += PAUSE_POLL;
            if self.over(pacer) {
                return Tick::Stop(
                    Span::Session,
                    format!(
                        "the time limit ({} minutes) is reached",
                        self.limit.as_secs() / 60
                    ),
                );
            }
        }
    }

    /// The codes once more at the end: any that is new is kept.
    fn finish(&mut self, link: &mut dyn Link, pacer: &mut Pacer, vitals: &mut dyn Vitals) {
        if let (Some(base), Some(now)) = (
            self.baseline.clone(),
            Self::other(pacer, || vitals.codes(link)),
        ) {
            self.new_codes.extend(now.difference(&base).cloned());
        }
    }
}

/// The identification values of the module as they read now (`F187`...), for what the module says of itself and to tell
/// whether it reset.
fn read_identity(call: &mut Call, out: &mut Vec<(u16, Got)>) {
    out.clear();
    for did in identity_dids() {
        match call.read(Ask::Ident(0x22, did)) {
            Some(g) => out.push((did, g)),
            None => break,
        }
    }
}

fn sums(identity: &[(u16, Got)]) -> Vec<(u16, u64)> {
    identity
        .iter()
        .filter_map(|(did, g)| match g {
            Got::Data(d) => {
                let [hi, lo] = did.to_be_bytes();
                let mut answer = vec![0x62, hi, lo];
                answer.extend_from_slice(d);
                record::identity_sum(&[0x22, hi, lo], &answer).map(|s| (*did, s))
            }
            _ => None,
        })
        .collect()
}

/// Sweeps `modules` one at a time, as `opts` say. `done` gives each module's record so far (`done_in`).
///
/// Every module first has its identity read; the module is swept only when it is listed and of no fenced kind
/// (`full_sweep`), and gets identity reads only otherwise.
pub fn run(
    link: &mut dyn Link,
    pacer: &mut Pacer,
    vitals: &mut dyn Vitals,
    v: &Vehicle,
    modules: &[ModuleAddr],
    opts: &Options,
    record: &Record,
) -> Report {
    let mut session = Session {
        opts,
        start: pacer.now(),
        limit: opts.cap,
        baseline: None,
        volts_known: false,
        began: false,
        since: 0,
        log: Vec::new(),
        new_codes: BTreeSet::new(),
    };
    let mut report = Report::default();
    pacer.begin();
    for m in modules {
        if report.ended.is_some() {
            break;
        }
        let done = done_in(record, m.tx, m.ext);
        let one = module(link, pacer, vitals, v, m, &mut session, &done, &mut report);
        report.modules.push(one);
    }
    if session.began {
        session.finish(link, pacer, vitals);
        report.elapsed = pacer.now().saturating_duration_since(session.start);
    }
    report.new_codes = session.new_codes.into_iter().collect();
    report.log = session.log;
    report
}

#[allow(clippy::too_many_arguments)]
fn module(
    link: &mut dyn Link,
    pacer: &mut Pacer,
    vitals: &mut dyn Vitals,
    v: &Vehicle,
    m: &ModuleAddr,
    session: &mut Session,
    done: &Done,
    report: &mut Report,
) -> ModuleReport {
    let mut out = ModuleReport {
        label: label(m),
        identity: Vec::new(),
        found: Vec::new(),
        locked: Vec::new(),
        maps: Vec::new(),
        asked: 0,
        resumed: 0,
        refused: 0,
        end: End::Finished,
    };
    // the conditions first (voltage, the codes now, road speed 0), before anything is asked of the first module: its
    // identity reads too are made under them, and so are those of a module that gets identity reads only
    if !session.began {
        if let Err(why) = session.begin(link, pacer, vitals) {
            out.end = End::NotStarted(why.clone());
            report.ended = Some(why);
            return out;
        }
    }
    // its identity: every module gets that, and what it says of itself goes to the gates
    let mut halt = None;
    let reach = link.reach();
    {
        let mut call = Call::new(link, pacer, m, 4 * SPARE, &mut halt);
        read_identity(&mut call, &mut out.identity);
    }
    if out.identity.iter().all(|(_, g)| !matches!(g, Got::Data(_))) {
        // nothing answered with a value: a module that is not there, or one that keeps no identity
        if let Some(why) = halt.take() {
            if pacer.stopped().is_some() {
                report.ended = Some(why.clone());
            }
            out.end = End::Stopped(why);
            return out;
        }
    }
    let said: Vec<String> = out
        .identity
        .iter()
        .filter_map(|(_, g)| match g {
            Got::Data(d) => Some(uds::shown(d)),
            _ => None,
        })
        .collect();
    let says: Vec<&str> = said.iter().map(String::as_str).collect();
    if let Err(why) = full_sweep(v, reach, m, &says) {
        out.end = End::IdentityOnly(why);
        return out;
    }
    if let Some(why) = halt.take() {
        if pacer.stopped().is_some() {
            report.ended = Some(why.clone());
        }
        out.end = End::Stopped(why);
        return out;
    }
    let span = sweep(
        link, pacer, vitals, v, m, session, done, &mut out, &mut halt,
    );
    if let End::Stopped(why) = &out.end {
        // a condition of the whole session ends it; a module's own trouble ends only the module
        if span == Span::Session {
            report.ended = Some(why.clone());
        }
    }
    if let End::Paused(why) = &out.end {
        report.ended = Some(why.clone());
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn sweep(
    link: &mut dyn Link,
    pacer: &mut Pacer,
    vitals: &mut dyn Vitals,
    v: &Vehicle,
    m: &ModuleAddr,
    session: &mut Session,
    done: &Done,
    out: &mut ModuleReport,
    halt: &mut Option<String>,
) -> Span {
    let opts = session.opts;
    let reach = link.reach();
    let maps_walked = opts.mode == Mode::Discover && v.no_maps().is_none();
    // the plan: what is asked, in order (the bit maps' own identifiers come from the walk, so they are added as found)
    let mut call = Call::new(link, pacer, m, BUDGET, halt).sweeping(SAME_REFUSALS_IN_SWEEP);
    let before = sums(&out.identity);
    let mut since_identity = 0usize;
    // how far the stop that ended the module's sweep reaches, once there is one
    let span = std::cell::Cell::new(Span::Module);
    // one step: the conditions, the read; None to go on, Some(end) to end the module's sweep. A `Step::Map` is a bit map
    // of the walk: read again whatever the record holds (the record keeps no bytes, and a map is one cheap read, so a
    // second run rebuilds the identifiers it lists), and a four-byte answer is a map and no value.
    let mut step = |call: &mut Call,
                    out: &mut ModuleReport,
                    service: u8,
                    id: u16,
                    kind: Step|
     -> Option<End> {
        if kind == Step::Value && done.contains(&(service, id)) {
            out.resumed += 1;
            return None;
        }
        let tick = {
            let raw: &mut dyn Link = &mut *call.link.link;
            let p: &mut Pacer = &mut *call.pacer;
            session.tick(raw, p, vitals)
        };
        match tick {
            Tick::Go => {}
            Tick::Stop(by, why) => {
                span.set(by);
                return Some(End::Stopped(why));
            }
            Tick::Pause(why) => return Some(End::Paused(why)),
        }
        since_identity += 1;
        if since_identity >= opts.identity_every.max(1) {
            since_identity = 0;
            let mut now = Vec::new();
            read_identity(call, &mut now);
            let after = sums(&now);
            if before
                .iter()
                .any(|(d, s)| after.iter().any(|(d2, s2)| d2 == d && s2 != s))
            {
                return Some(End::Stopped(format!(
                    "{} reset: its identity changed",
                    call.label
                )));
            }
        }
        let Some(got) = call.read(Ask::Ident(service, id)) else {
            if call.pacer.stopped().is_some() {
                span.set(Span::Session);
            }
            return Some(End::Stopped(
                call.ended
                    .clone()
                    .unwrap_or_else(|| "the reads of this module ended".into()),
            ));
        };
        out.asked += 1;
        match got {
            Got::Data(mut d) => {
                super::mask_vin(&mut d, v.vin);
                if kind == Step::Map && d.len() == 4 {
                    if let Ok(map) = <[u8; 4]>::try_from(d.as_slice()) {
                        out.maps.push((id as u8, map));
                    }
                } else {
                    out.found.push(Found {
                        service,
                        ident: id,
                        data: d,
                    });
                }
            }
            Got::Refused(0x33) => out.locked.push((service, id)),
            Got::NotAsked(why) if call.ended.is_some() => {
                if call.pacer.stopped().is_some() {
                    span.set(Span::Session);
                }
                return Some(End::Stopped(why));
            }
            _ => out.refused += 1,
        }
        // a call that ended on this read says so on the next
        None
    };
    let mut end = None;
    match opts.mode {
        Mode::Find => {
            for id in 0x01u16..=0xFF {
                if let Some(e) = step(&mut call, out, 0x21, id, Step::Value) {
                    end = Some(e);
                    break;
                }
            }
        }
        Mode::Discover => {
            // the bit maps first: the chain 21 00, 20..., then each identifier a map lists
            if maps_walked {
                let mut listed: Vec<u8> = Vec::new();
                let mut base = Some(0u8);
                'walk: while let Some(b) = base {
                    let known = out.maps.iter().find(|(x, _)| *x == b).map(|(_, m)| *m);
                    if known.is_none() {
                        // 21 00 is a map and never a value, and the walk asks only what the map before lists
                        if let Some(e) = step(&mut call, out, 0x21, u16::from(b), Step::Map) {
                            end = Some(e);
                            break 'walk;
                        }
                    }
                    let Some(map) = out.maps.iter().find(|(x, _)| *x == b).map(|(_, m)| *m) else {
                        break;
                    };
                    let (ids, more) = local_map(b, &map);
                    listed.extend(ids);
                    base = b.checked_add(0x20).filter(|_| more);
                }
                if end.is_none() {
                    for id in listed {
                        if let Some(e) = step(&mut call, out, 0x21, u16::from(id), Step::Value) {
                            end = Some(e);
                            break;
                        }
                    }
                }
            }
            if end.is_none() {
                let ids: Box<dyn Iterator<Item = u16>> = match &opts.range {
                    Some(r) => Box::new(data_ids().filter(|d| r.contains(d))),
                    None => Box::new(data_ids()),
                };
                for id in ids {
                    if let Some(e) = step(&mut call, out, 0x22, id, Step::Value) {
                        end = Some(e);
                        break;
                    }
                }
            }
        }
    }
    let _ = reach;
    out.end = end.unwrap_or(End::Finished);
    span.get()
}

/// What a step of the sweep reads.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    /// An identifier whose answer is a value.
    Value,
    /// A bit map in the chain of the walk (`discover` of a make that keeps them).
    Map,
}

// ---------------------------------------------------------------------------------------------------------------------
// What was found, as a set

/// The name of the module-data set a make's sweeps are written to.
pub fn set_name(make: Option<&str>) -> String {
    let make: String = make
        .unwrap_or("unknown")
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    format!("found-{make}")
}

/// The module file the identifiers that answered make: one request each with one placeholder value, its bytes as hex,
/// unnamed and unverified for every year. `None` when nothing answered.
pub fn placeholders(m: &ModuleAddr, found: &[Found]) -> Option<ModuleDef> {
    let requests: Vec<RequestDef> = found
        .iter()
        .filter(|f| !f.data.is_empty())
        .filter_map(|f| {
            let bits = u16::try_from(f.data.len() * 8).ok()?;
            let mut value = ValueDef::new(
                &format!("RAW_{}", f.label().replace(' ', "_")),
                &format!("{} ({} bytes)", f.label(), f.data.len()),
                0,
                bits,
            );
            value.kind = ValueKind::Hex;
            value.note = format!(
                "found by Icarus's identifier sweep: not named, not checked; answered {} byte(s)",
                f.data.len()
            );
            let hex: String = f.data.iter().map(|b| format!("{b:02X}")).collect();
            Some(RequestDef {
                service: f.service,
                ident: f.ident,
                every: None,
                min_len: None,
                timeout_ms: None,
                years: vec![],
                unverified: vec![[0, 9999]],
                needs_session: None,
                sample: Some(format!(
                    "{}{}",
                    if f.service == 0x22 {
                        format!("62{:04X}", f.ident)
                    } else {
                        format!("61{:02X}", f.ident)
                    },
                    hex
                )),
                samples: vec![],
                values: vec![value],
            })
        })
        .collect();
    if requests.is_empty() {
        return None;
    }
    let mut def = ModuleDef {
        format: icarus_core::moddata::FORMAT,
        file: String::new(),
        module: snapshot::head(m),
        requests,
    };
    // a module without a kind of its own: the sweep says nothing of what it is
    def.module.kind = String::new();
    def.module.ids = if m.tx > 0x7FF { Ids::Can29 } else { Ids::Can11 };
    icarus_core::moddata::validate(&mut def).ok()?;
    Some(def)
}

/// The set for what was found: `existing` (the set's earlier files, read back) with the new placeholders added to their
/// modules, requests already there kept as they are, and its attribution saying how many are named by hand now.
pub fn set_of(
    name: &str,
    make: Option<&str>,
    today: &str,
    existing: Option<(SetInfo, Vec<ModuleDef>)>,
    found: Vec<ModuleDef>,
) -> icarus_core::moddata::Imported {
    let (mut set, mut modules) = existing.unwrap_or_else(|| {
        (
            SetInfo {
                format: icarus_core::moddata::FORMAT,
                name: name.into(),
                make: make.unwrap_or_default().into(),
                models: vec![],
                years: vec![],
                source: Source {
                    from: icarus_core::moddata::capture::SWEEP.into(),
                    file: String::new(),
                    sha256: String::new(),
                    imported: today.into(),
                    license: String::new(),
                    attribution: ATTRIBUTION.into(),
                },
            },
            Vec::new(),
        )
    });
    for new in found {
        let at = modules
            .iter()
            .position(|m| (m.module.tx, m.module.ext) == (new.module.tx, new.module.ext));
        match at {
            Some(i) => {
                for r in new.requests {
                    if !modules[i]
                        .requests
                        .iter()
                        .any(|q| (q.service, q.ident) == (r.service, r.ident))
                    {
                        modules[i].requests.push(r);
                    }
                }
            }
            None => modules.push(new),
        }
    }
    let (named, total) = icarus_core::moddata::capture::naming_counts(&modules);
    if let Some(now) =
        icarus_core::moddata::capture::attribution_named(&set.source.attribution, named, total)
    {
        set.source.attribution = now;
    }
    icarus_core::moddata::Imported {
        set: Some(set),
        modules,
        ..Default::default()
    }
}

/// What a set of found identifiers says of itself wherever its values appear.
pub const ATTRIBUTION: &str =
    "found by Icarus's identifier sweep (ICA-126): values unnamed and not verified";

// ---------------------------------------------------------------------------------------------------------------------
// In words

impl Report {
    /// The session as lines of text: each module, what was found, and why it ended.
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        for l in &self.log {
            out.push(format!("conditions: {l}"));
        }
        for m in &self.modules {
            out.push(format!("{}:", m.label));
            let identity: Vec<String> = m
                .identity
                .iter()
                .filter_map(|(d, g)| match g {
                    Got::Data(v) => Some(format!("{d:04X} {}", uds::shown(v))),
                    _ => None,
                })
                .collect();
            if !identity.is_empty() {
                out.push(format!("  identity: {}", identity.join("; ")));
            }
            match &m.end {
                End::IdentityOnly(why) => out.push(format!("  identity reads only: {why}")),
                End::NotStarted(why) => out.push(format!("  not started: {why}")),
                other => {
                    out.push(format!(
                        "  {} asked, {} already in the record, {} answered, {} locked (exists; not unlocked), {} refused",
                        m.asked,
                        m.resumed,
                        m.found.len(),
                        m.locked.len(),
                        m.refused
                    ));
                    if !m.maps.is_empty() {
                        out.push(format!(
                            "  bit maps at 21 {}",
                            m.maps
                                .iter()
                                .map(|(b, _)| format!("{b:02X}"))
                                .collect::<Vec<_>>()
                                .join(" ")
                        ));
                    }
                    for f in &m.found {
                        out.push(format!("  {}  {}", f.label(), hex(&f.data)));
                    }
                    for (s, i) in &m.locked {
                        out.push(format!(
                            "  {}  exists, locked",
                            Found {
                                service: *s,
                                ident: *i,
                                data: vec![]
                            }
                            .label()
                        ));
                    }
                    match other {
                        End::Finished => out.push("  finished".into()),
                        End::Stopped(why) => out.push(format!("  stopped: {why}")),
                        End::Paused(why) => {
                            out.push(format!("  paused: {why} (run it again to go on)"))
                        }
                        _ => {}
                    }
                }
            }
        }
        if !self.new_codes.is_empty() {
            out.push(format!(
                "new trouble codes since the sweep began: {} (none was cleared)",
                self.new_codes.join(", ")
            ));
        }
        if let Some(why) = &self.ended {
            out.push(format!("session ended: {why}"));
        }
        out
    }
}

#[cfg(test)]
mod tests;
