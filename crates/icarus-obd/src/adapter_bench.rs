//! An adapter's logging rate, measured (ICA-118): `icarus obd bench --adapter A [--secs 30]`. For `secs` seconds it
//! reads what a recording reads every sweep (`drive::FAST`, as far as the vehicle offers it, through
//! `j1979::read_many`, the recorder's own call), and reports the values and requests a second, the mean, the
//! 95th-percentile and the longest answer time, the timeouts and adapter errors, and the adapter and protocol. One
//! command per adapter makes two adapters (an OBDLink MX+ over Bluetooth, an EX over USB) or two settings comparable on
//! the same vehicle; before it, such figures were read off logs by hand.
//!
//! Reads only: service 01, nothing else. Every request goes through a link that times it (`Timed`), by a clock the
//! caller gives: the command gives the computer's, the tests one that the stand-in adapter counts forward by its own
//! pace, so no test waits or depends on how busy the computer is (ICA-226). (`bench.rs` is kept for the ECU bench.)

use crate::elm::{Answer, ObdError, Protocol};
use crate::link::{Bus, Link, Reach};
use crate::{drive, j1979};

/// How long a bench reads unless told otherwise, and the range `--secs` takes.
pub const SECS: f64 = 30.0;
pub const SECS_RANGE: std::ops::RangeInclusive<f64> = 1.0..=600.0;
/// This many sweeps in a row without one value: the adapter or the vehicle has stopped answering, and the bench ends.
pub const SILENT_SWEEPS: usize = 10;

/// What a bench measured.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    /// The adapter as it names itself, and the vehicle's protocol.
    pub adapter: String,
    pub protocol: &'static str,
    /// The values read every sweep (PIDs): the recording's fast set, as far as the vehicle offers it.
    pub fast: Vec<u8>,
    /// How long it read, by the clock given.
    pub seconds: f64,
    pub sweeps: usize,
    /// Values read, and requests sent for them: every one that went onto the bus, so a request that failed with the
    /// response count and was asked again without it (`asked_again` of them) counts twice.
    pub values: usize,
    pub requests: usize,
    pub asked_again: usize,
    /// Each answered request's time from sent to read, seconds (one asked again: from its first sending).
    pub answer_times: Vec<f64>,
    /// Requests the adapter did not answer in time, ones it answered with an error of its own (or whose link failed),
    /// ones no module answered (NO DATA), and answers that could not be read.
    pub timeouts: usize,
    pub adapter_errors: usize,
    pub unanswered: usize,
    pub unreadable: usize,
}

impl Report {
    pub fn values_a_second(&self) -> f64 {
        per(self.values, self.seconds)
    }

    pub fn requests_a_second(&self) -> f64 {
        per(self.requests, self.seconds)
    }

    pub fn sweeps_a_second(&self) -> f64 {
        per(self.sweeps, self.seconds)
    }

    /// The answered requests' mean, 95th-percentile (nearest rank) and longest time, in ms; None when none answered.
    pub fn answer_ms(&self) -> Option<(f64, f64, f64)> {
        let mut t = self.answer_times.clone();
        if t.is_empty() {
            return None;
        }
        t.sort_by(f64::total_cmp);
        let rank = ((t.len() as f64 * 0.95).ceil() as usize).clamp(1, t.len());
        Some((
            t.iter().sum::<f64>() / t.len() as f64 * 1000.0,
            t[rank - 1] * 1000.0,
            t[t.len() - 1] * 1000.0,
        ))
    }

    /// Everything measured in one line, for a log: "22.3 values/s, 3.7 requests/s (answers: mean 85 ms, 95 % within
    /// 120 ms, longest 310 ms), 0 timeouts, 0 adapter errors; OBDLink MX+ ..., ISO 15765-4 CAN ...".
    pub fn line(&self) -> String {
        let answers = match self.answer_ms() {
            Some((mean, p95, max)) => {
                format!("mean {mean:.0} ms, 95 % within {p95:.0} ms, longest {max:.0} ms")
            }
            None => "none".to_string(),
        };
        format!(
            "{:.1} values/s, {:.1} requests/s (answers: {answers}), {} timeout{}, {} adapter error{}; {}, {}",
            self.values_a_second(),
            self.requests_a_second(),
            self.timeouts,
            plural(self.timeouts),
            self.adapter_errors,
            plural(self.adapter_errors),
            self.adapter,
            self.protocol
        )
    }

    /// The report as the command prints it: a field a line.
    pub fn lines(&self) -> Vec<String> {
        let answers = match self.answer_ms() {
            Some((mean, p95, max)) => {
                format!("mean {mean:.0} ms, 95th percentile {p95:.0} ms, longest {max:.0} ms")
            }
            None => "no request was answered".to_string(),
        };
        vec![
            format!("Adapter         {}", self.adapter),
            format!("Protocol        {}", self.protocol),
            format!(
                "Read            {} value{} a sweep (what a recording reads every sweep, as far as this vehicle offers it) for {:.1} s",
                self.fast.len(),
                plural(self.fast.len()),
                self.seconds
            ),
            format!(
                "Values          {:.1} a second ({} read in {} sweep{}, {:.1} sweeps a second)",
                self.values_a_second(),
                self.values,
                self.sweeps,
                plural(self.sweeps),
                self.sweeps_a_second()
            ),
            format!(
                "Requests        {:.1} a second ({} sent)",
                self.requests_a_second(),
                self.requests
            ),
            format!(
                "Asked again     {} (a request that failed with the response count, sent again without it; counted \
                 in the requests, and its answer timed from the first)",
                self.asked_again
            ),
            format!("Answer time     {answers}"),
            format!("Timeouts        {}", self.timeouts),
            format!("Adapter errors  {}", self.adapter_errors),
            format!(
                "Unanswered      {} (no module answered), {} answer{} that could not be read",
                self.unanswered,
                self.unreadable,
                plural(self.unreadable)
            ),
            format!("In one line     {}", self.line()),
        ]
    }
}

fn per(n: usize, seconds: f64) -> f64 {
    if seconds > 0.0 {
        n as f64 / seconds
    } else {
        0.0
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 {
        ""
    } else {
        "s"
    }
}

/// A link that times and counts every request through it, by the clock given. Everything else goes to the link as it
/// is.
pub struct Timed<'a> {
    link: &'a mut dyn Link,
    clock: &'a mut dyn FnMut() -> f64,
    /// Requests that went onto the bus, those the link asked a second time by itself among them (`asked_again`).
    pub requests: usize,
    pub asked_again: usize,
    pub answer_times: Vec<f64>,
    pub timeouts: usize,
    pub adapter_errors: usize,
    pub unanswered: usize,
    pub unreadable: usize,
}

impl<'a> Timed<'a> {
    pub fn new(link: &'a mut dyn Link, clock: &'a mut dyn FnMut() -> f64) -> Timed<'a> {
        Timed {
            link,
            clock,
            requests: 0,
            asked_again: 0,
            answer_times: Vec::new(),
            timeouts: 0,
            adapter_errors: 0,
            unanswered: 0,
            unreadable: 0,
        }
    }

    fn now(&mut self) -> f64 {
        (self.clock)()
    }

    fn timed(
        &mut self,
        ask: impl FnOnce(&mut dyn Link) -> Result<Vec<Answer>, ObdError>,
    ) -> Result<Vec<Answer>, ObdError> {
        let from = self.now();
        let r = ask(self.link);
        let took = self.now() - from;
        // a request the link asked a second time by itself (the response count failed) is two on the bus; the answer's
        // time runs from the first, since that is what the wait was
        let again = self.link.take_asked_again();
        self.asked_again += again;
        self.requests += 1 + again;
        match &r {
            Ok(_) => self.answer_times.push(took.max(0.0)),
            Err(ObdError::Timeout(_)) => self.timeouts += 1,
            Err(ObdError::NoData) => self.unanswered += 1,
            Err(ObdError::Garbled(_)) => self.unreadable += 1,
            Err(ObdError::Io(_) | ObdError::Adapter(_) | ObdError::NoConnection(_)) => {
                self.adapter_errors += 1
            }
            // refused before anything was sent: no request
            Err(ObdError::ReadOnly(_)) => self.requests -= 1 + again,
        }
        r
    }
}

impl Link for Timed<'_> {
    fn request(&mut self, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        self.timed(|l| l.request(data))
    }
    fn request_to(&mut self, tx: u32, rx: u32, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        self.timed(|l| l.request_to(tx, rx, data))
    }
    fn request_counted(&mut self, data: &[u8], frames: usize) -> Result<Vec<Answer>, ObdError> {
        self.timed(|l| l.request_counted(data, frames))
    }
    fn probe(&mut self, tx: u32, rx: u32, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        self.timed(|l| l.probe(tx, rx, data))
    }
    fn protocol(&self) -> Protocol {
        self.link.protocol()
    }
    fn adapter(&self) -> String {
        self.link.adapter()
    }
    fn voltage(&mut self) -> Option<f64> {
        self.link.voltage()
    }
    fn wired(&self) -> bool {
        self.link.wired()
    }
    fn stand_in(&self) -> Option<crate::link::StandIn> {
        self.link.stand_in()
    }
    fn set_ext(&mut self, ext: Option<u8>) -> Result<(), ObdError> {
        self.link.set_ext(ext)
    }
    fn reach(&self) -> Reach {
        self.link.reach()
    }
    fn set_bus(&mut self, bus: Bus) -> Result<(), ObdError> {
        self.link.set_bus(bus)
    }
    fn take_dropped(&mut self) -> Vec<String> {
        self.link.take_dropped()
    }
    fn take_outcomes(&mut self) -> Vec<crate::record::Outcome> {
        self.link.take_outcomes()
    }
    fn remember(&mut self, record: &crate::record::Record) {
        self.link.remember(record)
    }
    fn forget(&mut self, tx: u32, ext: Option<u8>) {
        self.link.forget(tx, ext)
    }
    fn spared(&self) -> usize {
        self.link.spared()
    }
    fn bench_make(&self) -> Option<String> {
        self.link.bench_make()
    }
    fn keep_bench_make(&mut self, make: Option<String>) -> bool {
        self.link.keep_bench_make(make)
    }
}

/// The standard values this vehicle offers (every module's, as a recording takes them).
pub fn offered(link: &mut dyn Link) -> Result<Vec<u8>, ObdError> {
    let mut v: Vec<u8> = j1979::supported(link)?
        .into_iter()
        .flat_map(|s| s.2)
        .filter(|p| j1979::pid(*p).is_some())
        .collect();
    v.sort();
    v.dedup();
    Ok(v)
}

/// Reads the recording's fast set (of the `offered` values) for `secs` seconds by `clock` (seconds, from anywhere, going
/// forward) and reports the rate. An error when the vehicle offers none of the fast values, the link is gone, or
/// `SILENT_SWEEPS` sweeps in a row brought no value.
pub fn run(
    link: &mut dyn Link,
    offered: &[u8],
    secs: f64,
    clock: &mut dyn FnMut() -> f64,
) -> Result<Report, String> {
    let (fast, _) = drive::drive_set(offered);
    if fast.is_empty() {
        return Err(
            "this vehicle offers none of the values a recording reads every sweep: nothing to measure"
                .into(),
        );
    }
    let (adapter, protocol) = (link.adapter(), link.protocol().describe());
    let mut timed = Timed::new(link, clock);
    let (mut sweeps, mut values, mut silent) = (0usize, 0usize, 0usize);
    let from = timed.now();
    let mut seconds = 0.0;
    while seconds < secs {
        let read = match j1979::read_many(&mut timed, &fast) {
            Ok(all) => all.iter().filter(|v| !v.1.is_empty()).count(),
            Err(ObdError::Io(e)) => return Err(format!("the adapter's link is gone: {e}")),
            Err(e) if silent + 1 >= SILENT_SWEEPS => {
                return Err(format!(
                    "{SILENT_SWEEPS} sweeps in a row brought no value; the last said: {e}"
                ))
            }
            Err(_) => 0,
        };
        sweeps += 1;
        values += read;
        silent = if read == 0 { silent + 1 } else { 0 };
        if silent >= SILENT_SWEEPS {
            return Err(format!(
                "{SILENT_SWEEPS} sweeps in a row brought no value: is the ignition on?"
            ));
        }
        seconds = timed.now() - from;
    }
    Ok(Report {
        adapter,
        protocol,
        fast,
        seconds,
        sweeps,
        values,
        requests: timed.requests,
        asked_again: timed.asked_again,
        answer_times: timed.answer_times,
        timeouts: timed.timeouts,
        adapter_errors: timed.adapter_errors,
        unanswered: timed.unanswered,
        unreadable: timed.unreadable,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::Elm;
    use crate::port::Port;
    use crate::sim::SimCar;
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;
    use std::rc::Rc;
    use std::time::Duration;

    /// What the stand-in adapter does besides passing commands on to the simulated vehicle; set while a test runs.
    #[derive(Default)]
    struct Pace {
        /// Its clock, seconds: each AT or ST command moves it on by 15 ms, each request to the vehicle by `req` (or by
        /// the next of `slow`, while one is left). Counted, never waited for.
        clock: Cell<f64>,
        req: Cell<f64>,
        slow: RefCell<VecDeque<f64>>,
        /// Requests to the vehicle so far, and from which one on (if any) it answers every request with this line
        /// instead of the vehicle's answer.
        requests: Cell<usize>,
        instead: Cell<Option<(usize, &'static str)>>,
        /// Every request sent to the vehicle, as written to the adapter.
        sent: RefCell<Vec<String>>,
    }

    struct Counted {
        car: SimCar,
        pace: Rc<Pace>,
        out: VecDeque<u8>,
    }

    impl Port for Counted {
        fn send(&mut self, data: &[u8]) -> std::io::Result<()> {
            let cmd = String::from_utf8_lossy(data).trim().to_uppercase();
            if cmd.is_empty() {
                return self.car.send(data);
            }
            let p = &self.pace;
            if cmd.starts_with("AT") || cmd.starts_with("ST") {
                p.clock.set(p.clock.get() + 0.015);
                return self.car.send(data);
            }
            p.requests.set(p.requests.get() + 1);
            p.sent.borrow_mut().push(cmd.clone());
            let took = p.slow.borrow_mut().pop_front().unwrap_or(p.req.get());
            p.clock.set(p.clock.get() + took);
            match p.instead.get() {
                Some((from, line)) if p.requests.get() >= from => {
                    self.out.extend(format!("{line}\r\r>").bytes());
                    Ok(())
                }
                _ => self.car.send(data),
            }
        }
        fn recv(&mut self, buf: &mut [u8], timeout: Duration) -> std::io::Result<usize> {
            if self.out.is_empty() {
                return self.car.recv(buf, timeout);
            }
            let n = buf.len().min(self.out.len());
            for (b, o) in buf.iter_mut().zip(self.out.drain(..n)) {
                *b = o;
            }
            Ok(n)
        }
    }

    /// The simulated vehicle through the stand-in adapter at 50 ms a request, connected, with what it offers.
    fn counted() -> (Elm, Rc<Pace>, Vec<u8>) {
        counted_on(SimCar::new())
    }

    /// The same on the simulated vehicle `car`.
    fn counted_on(car: SimCar) -> (Elm, Rc<Pace>, Vec<u8>) {
        let pace = Rc::new(Pace::default());
        pace.req.set(0.050);
        let port = Counted {
            car,
            pace: pace.clone(),
            out: VecDeque::new(),
        };
        let mut elm = Elm::connect(Box::new(port)).unwrap();
        let offered = offered(&mut elm).unwrap();
        (elm, pace, offered)
    }

    /// The response count through the bench (ICA-118, `--digit`): on a vehicle whose engine alone answers, every
    /// request of the bench goes to the adapter with its frame count after it, through the timing link. On a clone
    /// that answers the digit `?`, the first three are asked again without it, which the bench counts as requests of
    /// their own (six went onto the bus for three answers), and their answers are timed from the first sending.
    #[test]
    fn the_bench_carries_the_response_count_and_counts_what_is_asked_again() {
        let (mut elm, pace, offered) = counted_on(SimCar::new().engine_only());
        let (fast, _) = drive::drive_set(&offered);
        let per_sweep = fast.len().div_ceil(j1979::PIDS_PER_REQUEST);
        elm.count_responses(true);
        pace.sent.borrow_mut().clear();
        let r = run(&mut elm, &offered, 5.0, &mut || pace.clock.get()).unwrap();
        let sent = pace.sent.borrow().clone();
        assert_eq!(sent.len(), r.requests);
        assert!(r.requests >= per_sweep && r.asked_again == 0);
        for (i, group) in fast.chunks(j1979::PIDS_PER_REQUEST).enumerate() {
            let hex: String = group.iter().map(|p| format!("{p:02X}")).collect();
            assert_eq!(
                sent[i],
                format!("01{hex}{:X}", j1979::frames_for(group)),
                "the request with its frame count"
            );
        }
        assert!(
            sent.iter().all(|c| !c.len().is_multiple_of(2)),
            "every request carried the count: {:?}",
            &sent[..per_sweep]
        );
        assert_eq!(
            elm.counting(),
            format!("on ({} requests carried it)", r.requests)
        );
        assert_eq!(r.values, r.sweeps * fast.len(), "and read every value");
        let text = r.lines().join("\n");
        assert!(
            text.contains("Asked again     0 (a request that failed"),
            "{text}"
        );

        let (mut elm, pace, offered) = counted_on(SimCar::new().engine_only().not_counting());
        elm.count_responses(true);
        pace.sent.borrow_mut().clear();
        let r = run(&mut elm, &offered, 5.0, &mut || pace.clock.get()).unwrap();
        let sent = pace.sent.borrow().clone();
        assert_eq!(r.asked_again, 3);
        assert_eq!(sent.len(), r.requests, "each sending is a request");
        assert_eq!(r.requests, r.sweeps * per_sweep + 3);
        assert_eq!(
            sent.iter().filter(|c| !c.len().is_multiple_of(2)).count(),
            3,
            "three with the count, then none: {:?}",
            &sent[..8]
        );
        assert_eq!(r.answer_times.len(), r.sweeps * per_sweep);
        assert!(
            r.answer_times[..3].iter().all(|t| (t - 0.100).abs() < 1e-9)
                && r.answer_times[3..].iter().all(|t| (t - 0.050).abs() < 1e-9),
            "an answer asked for twice took both sendings: {:?}",
            &r.answer_times[..5]
        );
        assert_eq!((r.adapter_errors, r.unanswered, r.unreadable), (0, 0, 0));
        assert!(elm
            .counting()
            .starts_with("turned off: 3 requests in a row failed with it"));
        assert!(r
            .lines()
            .join("\n")
            .contains("Asked again     3 (a request that failed"));
    }

    /// ICA-118's done on the simulated vehicle: the bench reports every field, and the rates are the stand-in adapter's
    /// own pace (50 ms a request), counted on its clock and so the same on any computer.
    #[test]
    fn the_bench_measures_the_adapters_own_pace() {
        let (mut elm, pace, offered) = counted();
        let (fast, _) = drive::drive_set(&offered);
        assert!(fast.len() > 6, "more than one request a sweep: {fast:02X?}");
        let r = run(&mut elm, &offered, 30.0, &mut || pace.clock.get()).unwrap();
        assert_eq!(r.fast, fast);
        // each sweep is the fast set in requests of six values, 50 ms each, and nothing else
        let per_sweep = fast.len().div_ceil(j1979::PIDS_PER_REQUEST);
        assert_eq!(r.requests, r.sweeps * per_sweep);
        assert_eq!(r.values, r.sweeps * fast.len());
        assert!(
            (r.requests_a_second() - 20.0).abs() < 0.01,
            "{}",
            r.requests_a_second()
        );
        let want = 20.0 * fast.len() as f64 / per_sweep as f64;
        assert!(
            (r.values_a_second() - want).abs() < 0.01,
            "{} values a second, {want} by the pace",
            r.values_a_second()
        );
        assert!(
            (r.sweeps_a_second() - 20.0 / per_sweep as f64).abs() < 0.01,
            "{}",
            r.sweeps_a_second()
        );
        assert!(
            (30.0..30.0 + 0.05 * per_sweep as f64).contains(&r.seconds),
            "it ends with the sweep that passes 30 s: {}",
            r.seconds
        );
        let (mean, p95, max) = r.answer_ms().unwrap();
        assert!(
            (mean - 50.0).abs() < 1e-6 && (p95 - 50.0).abs() < 1e-6 && (max - 50.0).abs() < 1e-6,
            "{mean} {p95} {max}"
        );
        assert_eq!(
            (r.timeouts, r.adapter_errors, r.unanswered, r.unreadable),
            (0, 0, 0, 0)
        );
        assert!(r.adapter.contains("ELM327"), "{}", r.adapter);
        assert!(r.protocol.contains("CAN"), "{}", r.protocol);
        // every field is printed
        let text = r.lines().join("\n");
        for field in [
            "Adapter         ELM327",
            "Protocol        ISO 15765-4 CAN",
            "a sweep (what a recording reads every sweep",
            ") for 30.",
            "Values          ",
            " sweeps a second)",
            "Requests        20.0 a second (",
            "Answer time     mean 50 ms, 95th percentile 50 ms, longest 50 ms",
            "Timeouts        0",
            "Adapter errors  0",
            "Unanswered      0 (no module answered), 0 answers that could not be read",
            "In one line     ",
        ] {
            assert!(text.contains(field), "{field:?} is missing from:\n{text}");
        }
        assert!(
            r.line().contains(
                "20.0 requests/s (answers: mean 50 ms, 95 % within 50 ms, longest 50 ms), 0 timeouts, 0 adapter \
                 errors; ELM327"
            ),
            "{}",
            r.line()
        );
    }

    /// The answer times are told apart: a few slow answers move the 95th percentile and the longest, and the mean
    /// only a little.
    #[test]
    fn slow_answers_show_in_the_percentile_and_the_longest() {
        let (mut elm, pace, offered) = counted();
        let per_sweep = drive::drive_set(&offered)
            .0
            .len()
            .div_ceil(j1979::PIDS_PER_REQUEST);
        // whole sweeps, 200 requests or so: every tenth answer takes 250 ms, and one 900 ms
        let n = 200 / per_sweep * per_sweep;
        let mut slow: Vec<f64> = (0..n)
            .map(|i| if i % 10 == 9 { 0.250 } else { 0.050 })
            .collect();
        slow[55] = 0.900;
        let total: f64 = slow.iter().sum();
        *pace.slow.borrow_mut() = slow.into();
        let r = run(&mut elm, &offered, total - 0.001, &mut || pace.clock.get()).unwrap();
        assert_eq!(r.requests, n);
        assert!((r.seconds - total).abs() < 1e-9, "{} of {total}", r.seconds);
        let (mean, p95, max) = r.answer_ms().unwrap();
        assert!((max - 900.0).abs() < 1e-6, "{max}");
        assert!((p95 - 250.0).abs() < 1e-6, "{p95}");
        assert!((mean - total / n as f64 * 1000.0).abs() < 1e-6, "{mean}");
        assert!(mean > 60.0 && mean < 85.0, "{mean}");
    }

    /// An adapter or a vehicle that stops answering ends the bench with what happened, not with a rate; a vehicle that
    /// offers none of the fast values has nothing to measure.
    #[test]
    fn a_bench_with_nothing_to_measure_says_so() {
        // the ignition switched off part way: no module answers any more
        let (mut elm, pace, offered) = counted();
        pace.instead
            .set(Some((pace.requests.get() + 30, "NO DATA")));
        let e = run(&mut elm, &offered, 600.0, &mut || pace.clock.get()).unwrap_err();
        assert!(
            e.contains("10 sweeps in a row brought no value: is the ignition on?"),
            "{e}"
        );
        // the adapter itself in trouble: what it said last is told
        let (mut elm, pace, offered) = counted();
        pace.instead
            .set(Some((pace.requests.get() + 30, "CAN ERROR")));
        let e = run(&mut elm, &offered, 600.0, &mut || pace.clock.get()).unwrap_err();
        assert!(
            e.contains(
                "10 sweeps in a row brought no value; the last said: the adapter said: CAN ERROR"
            ),
            "{e}"
        );
        let (mut elm, pace, _) = counted();
        let e = run(&mut elm, &[0x05, 0x2F], 5.0, &mut || pace.clock.get()).unwrap_err();
        assert!(e.contains("offers none of the values"), "{e}");
    }

    /// The timing link counts what went wrong by kind, and times only what was answered.
    #[test]
    fn the_timed_link_counts_by_kind() {
        let (mut elm, pace, _) = counted();
        let mut now = || pace.clock.get();
        let mut t = Timed::new(&mut elm, &mut now);
        // a value the simulated vehicle does not have: NO DATA
        assert!(matches!(t.request(&[0x01, 0xA6]), Err(ObdError::NoData)));
        assert!(t.request(&[0x01, 0x0C]).is_ok());
        assert_eq!((t.requests, t.unanswered, t.answer_times.len()), (2, 1, 1));
        assert!((t.answer_times[0] - 0.050).abs() < 1e-9);
        pace.instead.set(Some((0, "BUFFER FULL")));
        assert!(matches!(
            t.request(&[0x01, 0x0C]),
            Err(ObdError::Adapter(_))
        ));
        pace.instead.set(Some((0, "7E8 03 41")));
        assert!(matches!(
            t.request(&[0x01, 0x0C]),
            Err(ObdError::Garbled(_))
        ));
        assert_eq!(
            (t.requests, t.timeouts, t.adapter_errors, t.unreadable),
            (4, 0, 1, 1)
        );
        assert_eq!(t.answer_times.len(), 1, "only the answered one is timed");
    }
}
