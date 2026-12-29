//! Module-data reads that need the extended diagnostic session (ICA-189): requests a set marks `needs_session = "10 03"`
//! (OBDb's `din`, mostly on European modules), which a module refuses in its default session (`7F 22 7F`).
//!
//! Off unless switched on for the vehicle, by VIN, on this computer only: `~/.config/icarus/session-reads.toml`
//! (`icarus garage session-reads VIN on|off`), a file of its own beside the Read-Only list, so no profile or state file
//! gains a field an older build would refuse. Switched off (every vehicle's default), nothing here is sent.
//!
//! What the owner agreed to on 2026-11-27, held in code:
//! - The extended session (`10 03`) only, for these reads only; never the programming session (`10 02`) or any other.
//!   `lock::changes_vehicle` still counts `10 03` as a change, so the Read-Only floor every link keeps for raw requests
//!   is unchanged.
//! - Only `check`'s requests go out: `10 03`, `10 01`, tester present (`3E 00`, as the other session users send it) and
//!   the reads themselves (`22 hi lo`, `21 id`), the reads through module data's gates and pacer as any data read.
//! - Before anything is sent to the module (`allowed`): not a guest session (ICA-172), session reads switched on for the
//!   VIN the vehicle on the port gives now (the vehicle may have been switched since the command started), and
//!   `lock::writes_allowed` (the session floor, and the vehicle's own Read-Only switch).
//! - Every session opened is in the action log (`audit`), with how it ended.
//! - A module that answers `10 03` negatively has its session reads skipped, with a note.
//! - The module goes back to `10 01` afterward, whatever happened: an error, a refusal, a stop. If `10 01` fails, a
//!   warning says so, and that the module leaves the session by itself a few seconds after the last tester present. A
//!   guard (`Open`) sends `10 01` if the reads are left any other way, a panic included.
//! - A session request counts as answered only with its own session echoed (`50 03`, `50 01`).
//! - A module behind a gateway (an address byte) gets no session request at all: its addressing for these requests has
//!   not been checked on a vehicle.

use crate::elm::Answer;
use crate::link::Link;
use crate::moddata::{self, Gates, Outcome, Pacer, Scope};
use icarus_core::moddata::{ModuleDef, RequestDef, ValueDef};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Tester present is sent at least this often while a module is in the session (it leaves the session about 5 s after
/// the last request, ISO 14229-1's S3 time).
pub const TESTER_EVERY: Duration = Duration::from_secs(2);

/// The one session these reads open, as a set writes it.
pub const EXTENDED: &str = "10 03";

/// The only requests the session reads send: the extended session and the way back, tester present, and data reads.
/// Never `10 02` (programming), or any other session.
pub fn check(data: &[u8]) -> Result<(), String> {
    match data {
        [0x10, 0x03] | [0x10, 0x01] | [0x3E, 0x00] | [0x22, _, _] | [0x21, _] => Ok(()),
        _ => Err(format!(
            "refused: {data:02X?} is not a request the session reads send"
        )),
    }
}

/// Whether a request's `needs_session` is the one session these reads open; why not otherwise.
pub fn opens(needs: &str) -> Result<(), String> {
    let n: String = needs
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_uppercase();
    match n.as_str() {
        EXTENDED => Ok(()),
        "10 02" => Err("needs the programming session (10 02), which Icarus never opens".into()),
        other => Err(format!(
            "needs the session {other:?}; Icarus opens only the extended session (10 03)"
        )),
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// The switch, by VIN

/// `~/.config/icarus/session-reads.toml`: the VINs with session reads switched on.
pub fn path() -> Option<PathBuf> {
    crate::vehicles::user_dir().and_then(|d| d.parent().map(|p| p.join("session-reads.toml")))
}

fn normal(vin: &str) -> String {
    vin.trim().to_uppercase()
}

/// The VINs switched on in `file` (none when it is missing or does not read).
pub fn list_in(file: &Path) -> BTreeSet<String> {
    #[derive(serde::Deserialize)]
    struct List {
        #[serde(default)]
        vins: Vec<String>,
    }
    std::fs::read_to_string(file)
        .ok()
        .and_then(|t| toml::from_str::<List>(&t).ok())
        .map(|l| l.vins.iter().map(|v| normal(v)).collect())
        .unwrap_or_default()
}

#[cfg(any(test, feature = "test-home"))]
thread_local! {
    /// A test's own list, instead of the file in the config folder (this crate's tests, and the window's and the
    /// command's through the `test-home` feature: a test thread's switch is its own, never another test's).
    static FOR_TEST: std::cell::RefCell<Option<BTreeSet<String>>> = const { std::cell::RefCell::new(None) };
}

/// Switches session reads on for `vins` on this test thread (instead of the file in the config folder).
#[cfg(any(test, feature = "test-home"))]
pub fn switch_for_test(vins: &[&str]) {
    FOR_TEST.with(|t| *t.borrow_mut() = Some(vins.iter().map(|v| normal(v)).collect()));
}

/// The VINs with session reads switched on. In this crate's tests, the test's own list (`switch_for_test`), else none;
/// in the window's and the command's tests (the `test-home` feature), the test thread's own list, else only a test
/// home's file; never the real config folder's.
pub fn switched_on() -> BTreeSet<String> {
    #[cfg(any(test, feature = "test-home"))]
    if let Some(list) = FOR_TEST.with(|t| t.borrow().clone()) {
        return list;
    }
    #[cfg(test)]
    return BTreeSet::new();
    #[cfg(not(test))]
    {
        let p = path();
        #[cfg(feature = "test-home")]
        let p = p.filter(|p| crate::in_test_area(p));
        p.map(|p| list_in(&p)).unwrap_or_default()
    }
}

/// Whether session reads are switched on for this VIN.
pub fn on_for(vin: &str) -> bool {
    switched_on().contains(&normal(vin))
}

/// Switches session reads on or off for a vehicle in `file`.
pub fn set_in(file: &Path, vin: &str, on: bool) -> Result<(), String> {
    crate::guest::writes("the session reads list")?;
    if on {
        crate::garage::unsavable(vin)?;
    }
    let mut all = list_in(file);
    if on {
        all.insert(normal(vin));
    } else {
        all.remove(&normal(vin));
    }
    let list: Vec<String> = all.iter().map(|v| format!("  {v:?},")).collect();
    let body = format!(
        "# Icarus: vehicles whose module-data reads may open the extended diagnostic session (10 03), by VIN. Never the\n\
         # programming session, never on a Read-Only vehicle. On this computer only.\nvins = [\n{}\n]\n",
        list.join("\n")
    );
    if let Some(d) = file.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let tmp = file.with_extension("tmp");
    std::fs::write(&tmp, body)
        .and_then(|_| std::fs::rename(&tmp, file))
        .map_err(|e| format!("{}: {e}", file.display()))
}

/// `set_in` on the config folder's list.
pub fn set(vin: &str, on: bool) -> Result<(), String> {
    let p = path();
    #[cfg(feature = "test-home")]
    let p = p.filter(|p| crate::in_test_area(p));
    set_in(&p.ok_or("no config folder")?, vin, on)
}

// ---------------------------------------------------------------------------------------------------------------------
// Reading

/// The end of a VIN, enough to tell vehicles apart in a message.
fn tail(vin: &str) -> &str {
    &vin[vin.len().saturating_sub(6)..]
}

/// Whether the vehicle on `link` may have its module put in the extended session now; the reason when not. Nothing is
/// asked of the vehicle in a guest session or with the session floor held; otherwise its VIN is read (09 02), and
/// `lock::writes_allowed` asked.
pub fn allowed(link: &mut dyn Link) -> Result<(), String> {
    if crate::guest::on() {
        crate::audit::guest_refused();
        return Err(
            "guest session: Icarus opens no diagnostic session on a guest's vehicle (session reads are off)".into(),
        );
    }
    crate::lock::session_allows_changes()?;
    let on = switched_on();
    if on.is_empty() {
        return Err("session reads are not switched on for any vehicle".into());
    }
    let vin = match crate::j1979::vin(link) {
        Ok(Some(v)) if crate::garage::storable(&v) => normal(&v),
        _ => {
            crate::audit::log("session reads refused: the VIN could not be read");
            return Err(
                "the vehicle's VIN could not be read, so Icarus cannot tell whether session reads are switched on for it"
                    .into(),
            );
        }
    };
    if !on.contains(&vin) {
        return Err(format!(
            "session reads are not switched on for this vehicle (VIN ending {}; icarus garage session-reads VIN on)",
            tail(&vin)
        ));
    }
    crate::lock::writes_allowed(link)
}

/// What a module's session reads did: each request with its outcome, and notes to say (a module that refused the
/// session, one that did not go back to its default session).
#[derive(Debug, Default)]
pub struct SessionReads<'m> {
    pub got: Vec<(&'m RequestDef, Outcome)>,
    pub notes: Vec<String>,
    /// Whether a session was asked for (10 03 sent).
    pub opened: bool,
    /// Whether the module went back to its default session (10 01 answered). False when no session was asked for.
    pub back: bool,
}

/// Why a session request did not go: the module's refusal (`7F 10 xx`), or no answer, or the adapter's error.
pub(crate) enum Control {
    Refused(u8),
    Failed(String),
}

impl Control {
    pub(crate) fn words(&self) -> String {
        match self {
            Control::Refused(c) => format!("7F {c:02X}: {}", crate::uds::nrc(*c)),
            Control::Failed(e) => e.clone(),
        }
    }
}

/// Sends one session request (`10 03`, `10 01`, `3E 00`) to the module, through `check`; waits through "response
/// pending" and "busy" with the pacer's clock.
pub(crate) fn control(
    link: &mut dyn Link,
    tx: u32,
    rx: u32,
    data: &[u8],
    nap: fn(Duration),
) -> Result<(), Control> {
    check(data).map_err(Control::Failed)?;
    for _ in 0..4 {
        let answers = link
            .request_to(tx, rx, data)
            .map_err(|e| Control::Failed(e.to_string()))?;
        let Some(a): Option<Answer> = answers.into_iter().last() else {
            return Err(Control::Failed("no answer".into()));
        };
        match a.refusal() {
            Some((_, 0x78 | 0x21)) => nap(Duration::from_millis(300)),
            Some((_, code)) => return Err(Control::Refused(code)),
            // a session change is taken only with its own session echoed (50 03, 50 01): a 50 with another one is not
            // this answer (ICA-189 review); tester present as before
            None if data[0] == 0x10 && a.data.get(..2) == Some(&[0x50, data[1]][..]) => {
                return Ok(())
            }
            None if data[0] != 0x10 && a.data.first() == Some(&(data[0] + 0x40)) => return Ok(()),
            None => {
                return Err(Control::Failed(format!(
                    "an answer that is not one: {:02X?}",
                    a.data
                )))
            }
        }
    }
    Err(Control::Failed("the module stayed busy".into()))
}

/// Reads module `m`'s requests that need the extended session (those whose values pass `only`), inside that session:
/// `allowed` first (nothing is sent to the module when it says no), then `10 03`, tester present at once and every
/// `TESTER_EVERY`, each read through module data's gates and pacer, and `10 01` at the end whatever happened. A request
/// that needs another session is skipped and never sent. With session reads switched on for no vehicle, nothing at all is
/// sent and each such request is skipped as module data skips it.
pub fn read_module<'m>(
    link: &mut dyn Link,
    pacer: &mut Pacer,
    gates: &Gates,
    m: &'m ModuleDef,
    scope: &Scope,
    only: Option<&dyn Fn(&ValueDef) -> bool>,
) -> SessionReads<'m> {
    let mut out = SessionReads::default();
    let mut todo: Vec<(&'m RequestDef, Vec<&ValueDef>)> = Vec::new();
    // switched on for no vehicle: as module data has it, and nothing more asked
    let on = !switched_on().is_empty();
    // a module behind a gateway (an address byte, `ext`): the session requests would need its address byte too, which
    // has not been checked on a vehicle, so none is sent, not even the VIN read (ICA-189 review)
    let gateway = on && m.module.ext.is_some();
    const GATEWAY: &str = "behind a gateway: session reads not supported yet";
    // nor to a 29-bit module (ICA-304: only its reads outside a session)
    let wide = on && m.module.ids == icarus_core::moddata::Ids::Can29;
    const WIDE: &str = "on 29-bit CAN: session reads not supported yet";
    let (kept_out, why_out) = (gateway || wide, if gateway { GATEWAY } else { WIDE });
    for r in m.requests.iter().filter(|r| r.needs_session.is_some()) {
        let wanted: Vec<&ValueDef> = r
            .values
            .iter()
            .filter(|v| only.is_none_or(|f| f(v)))
            .collect();
        if wanted.is_empty() {
            continue;
        }
        if kept_out {
            out.got.push((r, Outcome::Skipped(why_out.into())));
            continue;
        }
        match moddata::may_send_in(gates, m, r, scope, on) {
            Err(o) => out.got.push((r, o)),
            Ok(()) => todo.push((r, wanted)),
        }
    }
    let label = m.module.label();
    if kept_out && !out.got.is_empty() {
        out.notes.push(format!("{label}: {why_out}"));
    }
    if todo.is_empty() {
        return out;
    }
    let skip_all =
        |out: &mut SessionReads<'m>, todo: &[(&'m RequestDef, Vec<&ValueDef>)], why: &str| {
            for (r, _) in todo {
                out.got.push((r, Outcome::Skipped(why.to_string())));
            }
        };
    if let Err(why) = allowed(link) {
        skip_all(&mut out, &todo, &why);
        out.notes
            .push(format!("{label}: its session reads were not made: {why}"));
        return out;
    }
    let (tx, rx) = (m.module.tx, m.module.rx());
    let nap = pacer.nap();
    crate::audit::log(&format!(
        "session reads on {label}: extended session (10 03) for {} read(s)",
        todo.len()
    ));
    out.opened = true;
    pacer.begin();
    // from here the session is open (or may be): the guard sends 10 01 if this function is left any other way than by
    // `close` below, a panic included
    let mut open = Open::new(link, tx, rx, nap, label.clone());
    let link: &mut dyn Link = &mut *open.link;
    match control(link, tx, rx, &[0x10, 0x03], nap) {
        Err(c) => {
            let why = match &c {
                Control::Refused(_) => {
                    format!("the module refused the extended session ({})", c.words())
                }
                Control::Failed(_) => {
                    format!("the extended session could not be opened ({})", c.words())
                }
            };
            skip_all(&mut out, &todo, &why);
            out.notes.push(format!(
                "{label}: {why}: its {} session read(s) skipped",
                todo.len()
            ));
            crate::audit::log(&format!("session reads on {label}: {why}"));
        }
        Ok(()) => {
            let mut present: Option<Instant> = None;
            let mut rest = todo.iter();
            for (r, wanted) in rest.by_ref() {
                if let Some(why) = pacer.stopped() {
                    out.got.push((r, Outcome::Skipped(why.clone())));
                    out.notes
                        .push(format!("{label}: session reads stopped: {why}"));
                    break;
                }
                // tester present at once, then every TESTER_EVERY, so the module stays in the session between reads
                if present.is_none_or(|t| t.elapsed() >= TESTER_EVERY) {
                    if let Err(c) = control(link, tx, rx, &[0x3E, 0x00], nap) {
                        let why = format!("tester present failed ({})", c.words());
                        out.got.push((r, Outcome::Skipped(why.clone())));
                        out.notes
                            .push(format!("{label}: session reads stopped: {why}"));
                        break;
                    }
                    present = Some(Instant::now());
                }
                let o = match check(&r.bytes()) {
                    Err(why) => Outcome::Skipped(why),
                    Ok(()) => {
                        match moddata::fetch_request_in(link, pacer, gates, m, r, scope, true) {
                            Ok(d) => moddata::decode_all(r, &d, scope.year),
                            Err(o) => o,
                        }
                    }
                };
                let o = match o {
                    Outcome::Values(mut v) => {
                        v.retain(|x| wanted.iter().any(|w| w.id == x.id));
                        Outcome::Values(v)
                    }
                    o => o,
                };
                let failed = matches!(&o, Outcome::Failed(_));
                if let Outcome::Failed(e) = &o {
                    out.notes.push(format!(
                        "{label}: session reads stopped after an error: {e}"
                    ));
                }
                out.got.push((r, o));
                if failed {
                    break;
                }
            }
            for (r, _) in rest {
                out.got.push((
                    r,
                    Outcome::Skipped("not read: the session reads stopped before it".into()),
                ));
            }
        }
    }
    // back to the default session, whatever happened above (a module that refused 10 03 is in it already; asked all the
    // same, it answers 50 01)
    match open.close() {
        Ok(()) => out.back = true,
        Err(warn) => out.notes.push(warn),
    }
    out
}

/// A module put in the extended session (`read_module`): `close` sends 10 01, and if the session reads are left any
/// other way (a panic between 10 03 and 10 01), dropping it sends 10 01 all the same (ICA-189 review).
pub(crate) struct Open<'l, 'd> {
    pub(crate) link: &'l mut (dyn Link + 'd),
    tx: u32,
    rx: u32,
    nap: fn(Duration),
    label: String,
    closed: bool,
}

impl<'l, 'd> Open<'l, 'd> {
    /// Made just before 10 03 is sent (the memory read, `memread`, holds one too).
    pub(crate) fn new(
        link: &'l mut (dyn Link + 'd),
        tx: u32,
        rx: u32,
        nap: fn(Duration),
        label: String,
    ) -> Self {
        Open {
            link,
            tx,
            rx,
            nap,
            label,
            closed: false,
        }
    }

    /// Sends 10 01; the warning to say, loudly, when the module did not go back.
    pub(crate) fn close(&mut self) -> Result<(), String> {
        self.closed = true;
        match control(&mut *self.link, self.tx, self.rx, &[0x10, 0x01], self.nap) {
            Ok(()) => {
                crate::audit::log(&format!(
                    "session reads on {}: back in the default session (10 01)",
                    self.label
                ));
                Ok(())
            }
            Err(c) => {
                crate::audit::log(&format!(
                    "session reads on {}: 10 01 failed ({})",
                    self.label,
                    c.words()
                ));
                Err(format!(
                    "WARNING: {} did not go back to its default session (10 01: {}). It leaves the extended session by \
                     itself a few seconds after the last tester present (its S3 timer, about 5 s); if in doubt, switch \
                     the ignition off and on",
                    self.label,
                    c.words()
                ))
            }
        }
    }
}

impl Drop for Open<'_, '_> {
    fn drop(&mut self) {
        if self.closed {
            return;
        }
        // the send is caught: a second panic (the link that panicked panicking again) must never unwind out of a
        // destructor, which would abort the program while it unwinds (ICA-189 review)
        let tried = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.close()));
        let warn = match tried {
            Ok(Ok(())) => return,
            Ok(Err(warn)) => warn,
            Err(_) => {
                self.closed = true;
                let warn = format!(
                    "WARNING: {} may still be in the extended session: sending 10 01 failed (the link panicked). It \
                     leaves the session by itself a few seconds after the last request (its S3 timer, about 5 s); if \
                     in doubt, switch the ignition off and on",
                    self.label
                );
                crate::audit::log(&format!(
                    "session reads on {}: 10 01 not sent (the link panicked)",
                    self.label
                ));
                warn
            }
        };
        // `close` put its own line in the action log; the warning is said where a guard has nowhere else to put it
        eprintln!("{warn}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::Elm;
    use crate::sim::{SimCar, VIN};

    thread_local! {
        static STOP_AFTER: std::cell::Cell<u32> = const { std::cell::Cell::new(u32::MAX) };
        static ASKED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    }
    fn now() -> Instant {
        Instant::now()
    }
    fn no_sleep(_: Duration) {}
    fn never() -> Option<String> {
        None
    }
    /// A stop (Ctrl+C) once `STOP_AFTER` reads have been asked about.
    fn stop_counted() -> Option<String> {
        let n = ASKED.with(|a| {
            a.set(a.get() + 1);
            a.get()
        });
        (n > STOP_AFTER.with(|s| s.get())).then(|| "stopped (Ctrl+C)".to_string())
    }
    fn pacer() -> Pacer {
        Pacer::new(now, no_sleep, never)
    }

    fn sim_set() -> moddata::Loaded {
        moddata::load_set("sim", None, &crate::vehicles::builtin()).unwrap()
    }

    fn scope() -> Scope {
        Scope {
            year: crate::vin::decode(VIN).unwrap().year,
            ..Default::default()
        }
    }

    /// The simulated engine's UDS side with a second request behind the session (22 1F0B, which the simulated module
    /// answers only in the extended session too) and one behind the programming session (22 1F0C, never sent).
    fn engine_with_more(set: &moddata::Loaded) -> ModuleDef {
        let mut m = set.module(0x700).unwrap().clone();
        let behind = m
            .requests
            .iter()
            .find(|r| r.ident == 0x1F05)
            .unwrap()
            .clone();
        let mut b = behind.clone();
        b.ident = 0x1F0B;
        b.values[0].id = "SIM_SESSION_B".into();
        let mut c = behind;
        c.ident = 0x1F0C;
        c.needs_session = Some("10 02".into());
        c.values[0].id = "SIM_PROGRAMMING".into();
        m.requests.push(b);
        m.requests.push(c);
        m
    }

    fn sent(elm: &mut Elm) -> Vec<(u32, Vec<u8>)> {
        elm.take_sent()
            .into_iter()
            .map(|(_, h, d)| (h, d))
            .collect()
    }

    /// The requests that went to module 700.
    fn to_engine(log: &[(u32, Vec<u8>)]) -> Vec<Vec<u8>> {
        log.iter()
            .filter(|(h, _)| *h == 0x700)
            .map(|(_, d)| d.clone())
            .collect()
    }

    fn no_programming(log: &[(u32, Vec<u8>)]) {
        assert!(
            !log.iter().any(|(_, d)| d.starts_with(&[0x10, 0x02])),
            "10 02 was sent: {log:02X?}"
        );
    }

    fn outcome<'a>(got: &'a SessionReads, ident: u16) -> &'a Outcome {
        &got.got.iter().find(|(r, _)| r.ident == ident).unwrap().1
    }

    /// The simulated engine refuses 22 1F05 with 7F 22 7F in its default session. Session reads switched on for the
    /// simulated VIN: it is read inside 10 03 (tester present sent), and the module ends in 10 01; 22 1F0C, behind the
    /// programming session, is never sent. 10 02 is in no request of the whole log.
    #[test]
    fn a_read_refused_in_the_default_session_is_read_in_the_extended_one_and_ends_in_10_01() {
        crate::lock::switch_for_test(&[]);
        let set = sim_set();
        let m = engine_with_more(&set);
        let mut elm = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
        // the default session: refused, 7F 22 7F
        elm.take_sent();
        let plain = moddata::fetch_request_in(
            &mut elm,
            &mut pacer(),
            &set.gates,
            &m,
            &m.requests[4],
            &scope(),
            true,
        );
        assert_eq!(
            plain,
            Err(Outcome::Refused(0x7F)),
            "refused outside the session"
        );
        elm.take_sent();
        switch_for_test(&[VIN]);
        let mut p = pacer();
        let got = read_module(&mut elm, &mut p, &set.gates, &m, &scope(), None);
        assert!(got.opened && got.back, "{got:?}");
        assert!(got.notes.is_empty(), "{:?}", got.notes);
        match outcome(&got, 0x1F05) {
            Outcome::Values(v) => assert_eq!(v[0].id, "SIM_SESSION"),
            o => panic!("{o:?}"),
        }
        assert!(matches!(outcome(&got, 0x1F0B), Outcome::Values(_)));
        assert!(
            matches!(outcome(&got, 0x1F0C), Outcome::Skipped(w) if w.contains("programming session")),
            "{got:?}"
        );
        let log = sent(&mut elm);
        let engine = to_engine(&log);
        let sessions: Vec<&Vec<u8>> = engine.iter().filter(|d| d[0] == 0x10).collect();
        assert_eq!(sessions, [&vec![0x10, 0x03], &vec![0x10, 0x01]]);
        assert_eq!(engine.first(), Some(&vec![0x10, 0x03]));
        assert_eq!(
            engine.last(),
            Some(&vec![0x10, 0x01]),
            "ends in the default session"
        );
        assert!(engine.contains(&vec![0x3E, 0x00]), "tester present");
        assert!(!engine.contains(&vec![0x22, 0x1F, 0x0C]));
        // every request to the module is on the allow-list
        for d in &engine {
            check(d).unwrap();
        }
        no_programming(&log);
        // 10 03 is still a change to the vehicle; 10 01 and tester present are not
        assert!(crate::lock::changes_vehicle(&[0x10, 0x03]));
        assert!(crate::lock::changes_vehicle(&[0x10, 0x02]));
        assert!(
            !crate::lock::changes_vehicle(&[0x10, 0x01])
                && !crate::lock::changes_vehicle(&[0x3E, 0x00])
        );
        assert!(
            check(&[0x10, 0x02]).is_err()
                && check(&[0x27, 0x01]).is_err()
                && check(&[0x2E, 0x1F, 0x05, 0x00]).is_err()
        );
        assert!(opens("10 03").is_ok() && opens(" 10  03 ").is_ok());
        assert!(opens("10 02").unwrap_err().contains("never opens") && opens("10 40").is_err());
    }

    /// An error in the middle of the reads still ends in 10 01: a stop (Ctrl+C) after the first read, and a module
    /// whose reads fail (an adapter error) once in the session. 10 02 is never sent.
    #[test]
    fn an_error_mid_read_still_ends_in_10_01() {
        crate::lock::switch_for_test(&[]);
        switch_for_test(&[VIN]);
        let set = sim_set();
        let m = engine_with_more(&set);
        // a stop after the first read
        let mut elm = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
        elm.take_sent();
        // (the stop is asked twice a read: before it is sent, and by the pacer as it sends it)
        STOP_AFTER.with(|s| s.set(2));
        ASKED.with(|a| a.set(0));
        let mut p = Pacer::new(now, no_sleep, stop_counted);
        let got = read_module(&mut elm, &mut p, &set.gates, &m, &scope(), None);
        assert!(
            matches!(outcome(&got, 0x1F05), Outcome::Values(_)),
            "{got:?}"
        );
        assert!(
            matches!(outcome(&got, 0x1F0B), Outcome::Skipped(w) if w.contains("Ctrl+C")),
            "{got:?}"
        );
        assert!(got.back && got.notes.iter().any(|n| n.contains("stopped")));
        let log = sent(&mut elm);
        assert_eq!(to_engine(&log).last(), Some(&vec![0x10, 0x01]));
        assert!(!to_engine(&log).contains(&vec![0x22, 0x1F, 0x0B]));
        no_programming(&log);
        // the module refuses a read inside the session (7F 22 31, out of range): the next one goes, then 10 01
        let mut elm = Elm::connect(Box::new(
            SimCar::engine_off().refusing_in_session(0x700, 0x1F05),
        ))
        .unwrap();
        elm.take_sent();
        let got = read_module(&mut elm, &mut pacer(), &set.gates, &m, &scope(), None);
        assert_eq!(outcome(&got, 0x1F05), &Outcome::Refused(0x31));
        assert!(matches!(outcome(&got, 0x1F0B), Outcome::Values(_)));
        let log = sent(&mut elm);
        assert_eq!(to_engine(&log).last(), Some(&vec![0x10, 0x01]));
        no_programming(&log);
        // the adapter fails mid-read: the reads stop, and 10 01 is still asked for
        let mut elm =
            Elm::connect(Box::new(SimCar::engine_off().failing_in_session(0x700))).unwrap();
        elm.take_sent();
        let got = read_module(&mut elm, &mut pacer(), &set.gates, &m, &scope(), None);
        assert!(
            matches!(outcome(&got, 0x1F05), Outcome::Failed(_)),
            "{got:?}"
        );
        assert!(matches!(outcome(&got, 0x1F0B), Outcome::Skipped(w) if w.contains("stopped")));
        assert!(got.back, "{got:?}");
        let log = sent(&mut elm);
        assert_eq!(to_engine(&log).last(), Some(&vec![0x10, 0x01]));
        no_programming(&log);
    }

    /// A module that answers 10 03 negatively has its session reads skipped with a note (and is asked for 10 01 all
    /// the same); one that will not go back to 10 01 leaves a loud warning that it times out of the session by itself.
    #[test]
    fn a_refused_session_is_skipped_and_a_failed_way_back_is_said_loudly() {
        crate::lock::switch_for_test(&[]);
        switch_for_test(&[VIN]);
        let set = sim_set();
        let m = engine_with_more(&set);
        let mut elm =
            Elm::connect(Box::new(SimCar::engine_off().refusing_session(0x700, 0x03))).unwrap();
        elm.take_sent();
        let got = read_module(&mut elm, &mut pacer(), &set.gates, &m, &scope(), None);
        assert!(
            matches!(outcome(&got, 0x1F05), Outcome::Skipped(w) if w.contains("refused the extended session")),
            "{got:?}"
        );
        assert!(
            got.notes
                .iter()
                .any(|n| n.contains("2 session read(s) skipped")),
            "{:?}",
            got.notes
        );
        let engine = to_engine(&sent(&mut elm));
        assert!(
            !engine.iter().any(|d| d[0] == 0x22),
            "no read sent: {engine:02X?}"
        );
        let mut elm =
            Elm::connect(Box::new(SimCar::engine_off().refusing_session(0x700, 0x01))).unwrap();
        let got = read_module(&mut elm, &mut pacer(), &set.gates, &m, &scope(), None);
        assert!(matches!(outcome(&got, 0x1F05), Outcome::Values(_)));
        assert!(!got.back);
        let warn = got.notes.iter().find(|n| n.starts_with("WARNING")).unwrap();
        assert!(
            warn.contains("did not go back to its default session") && warn.contains("by itself"),
            "{warn}"
        );
    }

    /// Refused, with nothing sent to the module: a Read-Only vehicle (its switch, and the session floor), a guest
    /// session, and a vehicle on the port that is not the one switched on (its VIN read then). Switched on for no
    /// vehicle, nothing new is sent at all, not even the VIN read.
    #[test]
    fn session_reads_are_refused_on_a_read_only_vehicle_in_guest_mode_and_off() {
        let set = sim_set();
        let m = engine_with_more(&set);
        let refused = |elm: &mut Elm, word: &str| {
            elm.take_sent();
            let got = read_module(elm, &mut pacer(), &set.gates, &m, &scope(), None);
            assert!(!got.opened, "{got:?}");
            assert!(
                matches!(outcome(&got, 0x1F05), Outcome::Skipped(w) if w.contains(word)),
                "{word}: {got:?}"
            );
            let log = sent(elm);
            assert!(
                to_engine(&log).is_empty(),
                "{word}: nothing to the module: {log:02X?}"
            );
            log
        };
        // the vehicle's Read-Only switch
        switch_for_test(&[VIN]);
        crate::lock::switch_for_test(&[VIN]);
        let mut elm = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
        refused(&mut elm, "read-only");
        // the session floor
        crate::lock::switch_for_test(&[]);
        crate::lock::hold_session_read_only();
        // (the floor holds on this thread for the rest of the test, so it is the last but the guest's own thread)
        let mut elm = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
        refused(&mut elm, "session read-only");
        let t = std::thread::spawn({
            let set = set.clone();
            let m = m.clone();
            move || {
                switch_for_test(&[VIN]);
                crate::lock::switch_for_test(&[]);
                crate::guest::switch(true);
                let mut elm = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
                elm.take_sent();
                let got = read_module(&mut elm, &mut pacer(), &set.gates, &m, &scope(), None);
                assert!(
                    matches!(outcome(&got, 0x1F05), Outcome::Skipped(w) if w.contains("guest session")),
                    "{got:?}"
                );
                assert!(
                    elm.take_sent().is_empty(),
                    "nothing at all in a guest session"
                );
                // another vehicle on the port: its VIN is read, and nothing goes to the module
                crate::guest::switch(false);
                // a made-up VIN, not the simulated vehicle's
                switch_for_test(&["1FTEST00000000000"]);
                let mut other = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
                other.take_sent();
                let got = read_module(&mut other, &mut pacer(), &set.gates, &m, &scope(), None);
                assert!(
                    matches!(outcome(&got, 0x1F05), Outcome::Skipped(w) if w.contains("not switched on for this vehicle")),
                    "{got:?}"
                );
                assert!(to_engine(&sent(&mut other)).is_empty());
                // switched on for no vehicle: nothing new at all, as module data skips it
                switch_for_test(&[]);
                let mut off = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
                off.take_sent();
                let got = read_module(&mut off, &mut pacer(), &set.gates, &m, &scope(), None);
                assert!(!got.opened);
                assert_eq!(
                    outcome(&got, 0x1F05),
                    &moddata::may_send(&set.gates, &m, &m.requests[4], &scope()).unwrap_err()
                );
                assert!(
                    off.take_sent().is_empty(),
                    "the feature off sends nothing new"
                );
                // and module data's own read sends nothing for it either
                let plain =
                    moddata::read_module(&mut off, &mut pacer(), &set.gates, &m, &scope(), None);
                assert!(plain
                    .iter()
                    .filter(|(r, _)| r.needs_session.is_some())
                    .all(|(_, o)| matches!(o, Outcome::Skipped(_))));
                let log = sent(&mut off);
                assert!(
                    !log.iter().any(|(_, d)| d.first() == Some(&0x10)),
                    "{log:02X?}"
                );
                assert!(!log
                    .iter()
                    .any(|(_, d)| d == &[0x22, 0x1F, 0x05] || d == &[0x22, 0x1F, 0x0B]));
            }
        });
        t.join().unwrap();
    }

    #[test]
    fn the_switch_is_kept_by_vin() {
        // in the test run's own home (`crate::test_home`), never the real one
        let dir = crate::test_home().join("sessionread-switch");
        let _ = std::fs::remove_dir_all(&dir);
        let f = dir.join("session-reads.toml");
        assert!(list_in(&f).is_empty(), "no file: off for every vehicle");
        // made-up VINs, as in every test
        set_in(&f, " 1abcdefgh12345678 ", true).unwrap();
        set_in(&f, "2ABCDEFGH12345678", true).unwrap();
        assert_eq!(list_in(&f).len(), 2);
        set_in(&f, "1ABCDEFGH12345678", false).unwrap();
        assert_eq!(
            list_in(&f).into_iter().collect::<Vec<_>>(),
            ["2ABCDEFGH12345678"]
        );
        assert!(
            set_in(&f, "00000000000000000", true).is_err(),
            "a blank VIN names no vehicle"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ICA-189 review: a module behind a gateway (an address byte) gets no session request at all, not even the VIN read
    /// that `allowed` makes: the session requests would need its address byte, which has not been checked on a vehicle.
    #[test]
    fn a_module_behind_a_gateway_gets_no_session_request() {
        crate::lock::switch_for_test(&[]);
        switch_for_test(&[VIN]);
        let set = sim_set();
        let mut m = engine_with_more(&set);
        m.module.tx = 0x750;
        m.module.ext = Some(0x2A);
        let mut elm = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
        elm.take_sent();
        let got = read_module(&mut elm, &mut pacer(), &set.gates, &m, &scope(), None);
        assert!(!got.opened);
        assert!(
            got.notes
                .iter()
                .any(|n| n.contains("behind a gateway: session reads not supported yet")),
            "{:?}",
            got.notes
        );
        assert!(
            got.got
                .iter()
                .filter(|(r, _)| r.needs_session.as_deref() == Some("10 03"))
                .all(|(_, o)| matches!(o, Outcome::Skipped(w) if w.contains("behind a gateway"))),
            "{got:?}"
        );
        assert!(elm.take_sent().is_empty(), "nothing sent at all");
    }

    /// ICA-189 review: a panic between 10 03 and 10 01 (here in the stop check, after the session opened) still sends
    /// 10 01, by the guard's drop as the panic unwinds.
    #[test]
    fn a_panic_inside_the_session_still_ends_in_10_01() {
        crate::lock::switch_for_test(&[]);
        switch_for_test(&[VIN]);
        let set = sim_set();
        let m = engine_with_more(&set);
        fn panics() -> Option<String> {
            panic!("a bug between 10 03 and 10 01")
        }
        let mut elm = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
        elm.take_sent();
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut p = Pacer::new(now, no_sleep, panics);
            read_module(&mut elm, &mut p, &set.gates, &m, &scope(), None)
        }));
        assert!(caught.is_err(), "it panicked");
        let log = sent(&mut elm);
        let engine = to_engine(&log);
        assert_eq!(engine.first(), Some(&vec![0x10, 0x03]), "{engine:02X?}");
        assert_eq!(engine.last(), Some(&vec![0x10, 0x01]), "{engine:02X?}");
        no_programming(&log);
    }

    /// A link that panics when asked to send `panics_on` (and passes everything else to the simulated vehicle).
    struct Panicky {
        inner: Elm,
        panics_on: Vec<u8>,
    }

    impl Link for Panicky {
        fn request(&mut self, data: &[u8]) -> Result<Vec<Answer>, crate::elm::ObdError> {
            self.inner.request(data)
        }
        fn request_to(
            &mut self,
            tx: u32,
            rx: u32,
            data: &[u8],
        ) -> Result<Vec<Answer>, crate::elm::ObdError> {
            if data == self.panics_on.as_slice() {
                panic!("the link itself failed on {data:02X?}");
            }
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
        fn set_ext(&mut self, ext: Option<u8>) -> Result<(), crate::elm::ObdError> {
            Link::set_ext(&mut self.inner, ext)
        }
    }

    /// ICA-189 second review: a panic inside the session whose guard's 10 01 panics too (the link panicking again) does
    /// not abort the program: the guard catches it, and the first panic is the one that comes out.
    #[test]
    fn a_second_panic_in_the_guard_never_aborts() {
        crate::lock::switch_for_test(&[]);
        switch_for_test(&[VIN]);
        let set = sim_set();
        let m = engine_with_more(&set);
        fn panics() -> Option<String> {
            panic!("a bug between 10 03 and 10 01")
        }
        let mut link = Panicky {
            inner: Elm::connect(Box::new(SimCar::engine_off())).unwrap(),
            panics_on: vec![0x10, 0x01],
        };
        link.inner.take_sent();
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let mut p = Pacer::new(now, no_sleep, panics);
            read_module(&mut link, &mut p, &set.gates, &m, &scope(), None)
        }));
        let first = caught.unwrap_err();
        assert_eq!(
            first.downcast_ref::<&str>().copied(),
            Some("a bug between 10 03 and 10 01"),
            "the first panic comes out, the guard's is caught"
        );
        let engine = to_engine(&sent(&mut link.inner));
        assert_eq!(
            engine,
            [vec![0x10, 0x03]],
            "the 10 01 never went: the link panicked"
        );
    }

    /// ICA-189 review: a 10 03 answered with another session echoed (50 01) is not taken as the session opened: no read
    /// goes, the module's session reads are skipped with a note, and 10 01 is asked all the same.
    #[test]
    fn a_session_answer_must_echo_its_own_session() {
        crate::lock::switch_for_test(&[]);
        switch_for_test(&[VIN]);
        let set = sim_set();
        let m = engine_with_more(&set);
        let mut elm = Elm::connect(Box::new(
            SimCar::engine_off().echoing_another_session(0x700),
        ))
        .unwrap();
        elm.take_sent();
        let got = read_module(&mut elm, &mut pacer(), &set.gates, &m, &scope(), None);
        assert!(
            matches!(outcome(&got, 0x1F05), Outcome::Skipped(w) if w.contains("could not be opened")),
            "{got:?}"
        );
        let engine = to_engine(&sent(&mut elm));
        assert!(!engine.iter().any(|d| d[0] == 0x22), "{engine:02X?}");
        assert_eq!(engine.last(), Some(&vec![0x10, 0x01]));
    }
}
