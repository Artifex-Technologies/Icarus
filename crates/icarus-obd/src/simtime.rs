//! Simulated timing (ICA-152). `simecu` and `SimCar` answer at once; a real module does not. `TimedEcu` is a module with a
//! clock: it answers a request after P2 (half of it), says "response pending" (7F xx 78) about every 0.75 x P2* while a
//! service is busy (an erase, a block) and gives its answer when the work is done, drops its extended session and
//! re-locks after S3 of silence, and gives P2 and P2* in the answer to a session change (`timing::SessionTimes`).
//!
//! It works in virtual time: `handle(now, request)` and `poll(until)` take the clock from the caller, so a test with a
//! virtual clock (the flash loop's simulated link) never sleeps. `Timed` puts one on a link's frames at a scale of real
//! time (`SimBus::with_timed`, `SimPassThru::with_timed`): an answer is released at its virtual time times the scale.
//!
//! What a service does when it is busy is the `Backend`'s (the flash simulator's memory is one); with none a service
//! this module does not know is refused (7F xx 11). It is a simulation: nothing here is a real module's behavior beyond
//! what ISO 14229-1 and -2 say, as far as I know them.

use crate::timing::SessionTimes;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// The most "response pending" answers the simulated module queues for one request.
const MAX_PENDING: usize = 10_000;

/// What the module declares and keeps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Profile {
    pub times: SessionTimes,
    /// The silence after which the extended session is dropped.
    pub s3: Duration,
    /// Whether a session answer carries the record (`50 xx P2 P2*`); without, `50 xx` alone.
    pub record_in_50: bool,
    /// The gap between "response pending" answers; None: 0.75 x P2*.
    pub pending_gap: Option<Duration>,
}

impl Default for Profile {
    fn default() -> Self {
        Profile {
            times: SessionTimes::DEFAULT,
            s3: Duration::from_secs(5),
            record_in_50: true,
            pending_gap: None,
        }
    }
}

impl Profile {
    /// The same, with a scale on every duration (a scaled profile: P2 20 ms, P2* 50 ms is `Profile::scaled(..)` of
    /// nothing: build the times directly).
    pub fn with_times(p2: Duration, p2_star: Duration, s3: Duration) -> Profile {
        Profile {
            times: SessionTimes { p2, p2_star },
            s3,
            ..Profile::default()
        }
    }
}

/// A service's answer, and how long the work took.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    pub data: Vec<u8>,
    pub busy: Duration,
}

impl Reply {
    pub fn now(data: Vec<u8>) -> Reply {
        Reply {
            data,
            busy: Duration::ZERO,
        }
    }
    pub fn after(data: Vec<u8>, busy: Duration) -> Reply {
        Reply { data, busy }
    }
    pub fn refuse(sid: u8, code: u8) -> Reply {
        Reply::now(vec![0x7F, sid, code])
    }
}

/// What a backend that keeps its own sessions, lock and boot mode (`Backend::whole`) does with a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Whole {
    /// It keeps none of its own: the timed module's are used.
    NotMine,
    /// It says nothing.
    Silent,
    Answer(Reply),
}

/// The services the timed module hands on: the work behind 31, 34, 35, 36, 37 and the like.
pub trait Backend {
    fn handle(&mut self, request: &[u8]) -> Reply;
    /// Every request at its virtual time, for a backend that is a whole module (`progecu::ProgEcu`): the timed module then
    /// only keeps the clock (the answer after half of P2, "response pending" and "busy" while it works).
    fn whole(&mut self, _now: Duration, _request: &[u8]) -> Whole {
        Whole::NotMine
    }
    /// The session was dropped by S3 (or by a change to the default session).
    fn session_dropped(&mut self) {}
    /// Services that need the extended session (the identity reads, 22, do not).
    fn needs_session(&self, _sid: u8) -> bool {
        true
    }
    /// Services that need the extended session and a security unlock first.
    fn needs_unlock(&self, sid: u8) -> bool {
        matches!(sid, 0x2E | 0x31 | 0x34 | 0x35 | 0x36 | 0x37)
    }
}

/// A backend with nothing behind it.
pub struct Nothing;

impl Backend for Nothing {
    fn handle(&mut self, request: &[u8]) -> Reply {
        Reply::refuse(request[0], 0x11)
    }
}

/// One answer, to be released at a virtual time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub at: Duration,
    pub data: Vec<u8>,
}

/// The security key this simulation accepts for a seed: each byte inverted.
pub fn key_for(seed: &[u8]) -> Vec<u8> {
    seed.iter().map(|b| b ^ 0xFF).collect()
}

/// The seed it gives.
pub const SEED: [u8; 2] = [0x5A, 0xC3];

/// A module with a clock.
pub struct TimedEcu {
    pub profile: Profile,
    backend: Box<dyn Backend + Send>,
    extended: bool,
    unlocked: bool,
    last_rx: Duration,
    busy_until: Duration,
    queue: Vec<Release>,
    /// Every request that reached it, with the virtual time.
    pub received: Vec<(Duration, Vec<u8>)>,
    /// How many times S3 dropped the session.
    pub s3_drops: usize,
}

impl TimedEcu {
    pub fn new(profile: Profile) -> TimedEcu {
        TimedEcu::with_backend(profile, Box::new(Nothing))
    }

    pub fn with_backend(profile: Profile, backend: Box<dyn Backend + Send>) -> TimedEcu {
        TimedEcu {
            profile,
            backend,
            extended: false,
            unlocked: false,
            last_rx: Duration::ZERO,
            busy_until: Duration::ZERO,
            queue: Vec::new(),
            received: Vec::new(),
            s3_drops: 0,
        }
    }

    /// Power cycled at virtual time `now`: the session and the lock gone, nothing queued, nothing busy.
    pub fn reset(&mut self, now: Duration) {
        self.drop_session();
        self.queue.clear();
        self.busy_until = Duration::ZERO;
        self.last_rx = now;
    }

    /// In the extended session now (as of the last request).
    pub fn extended(&self) -> bool {
        self.extended
    }

    /// Unlocked now (as of the last request).
    pub fn unlocked(&self) -> bool {
        self.unlocked
    }

    /// The backend, to look at.
    pub fn backend_mut(&mut self) -> &mut dyn Backend {
        &mut *self.backend
    }

    fn drop_session(&mut self) {
        if self.extended || self.unlocked {
            self.extended = false;
            self.unlocked = false;
            self.backend.session_dropped();
        }
    }

    fn put(&mut self, at: Duration, data: Vec<u8>) {
        self.queue.push(Release { at, data });
    }

    /// A request arrives at virtual time `now`. Its answers are queued (`poll`).
    pub fn handle(&mut self, now: Duration, req: &[u8]) {
        if self.extended && now > self.last_rx + self.profile.s3 {
            self.s3_drops += 1;
            self.drop_session();
        }
        self.last_rx = now;
        self.received.push((now, req.to_vec()));
        let Some(&sid) = req.first() else { return };
        let quick = now + self.profile.times.p2 / 2;
        // a module at work answers a tester present, and tells any other request it is busy (21)
        if now < self.busy_until && sid != 0x3E {
            self.put(quick, vec![0x7F, sid, 0x21]);
            return;
        }
        match self.backend.whole(now, req) {
            Whole::NotMine => {}
            Whole::Silent => return,
            Whole::Answer(r) => return self.answer(now, sid, r),
        }
        match sid {
            0x10 => {
                let sub = req.get(1).copied().unwrap_or(0) & 0x7F;
                match sub {
                    1 | 3 => {
                        if sub == 1 {
                            self.drop_session();
                        } else {
                            self.extended = true;
                        }
                        let mut a = vec![0x50, sub];
                        if self.profile.record_in_50 {
                            a.extend(self.profile.times.record());
                        }
                        self.put(quick, a);
                    }
                    _ => self.put(quick, vec![0x7F, 0x10, 0x12]),
                }
            }
            0x3E => {
                let sub = req.get(1).copied().unwrap_or(0);
                if sub & 0x80 == 0 {
                    self.put(quick, vec![0x7E, sub]);
                }
            }
            0x27 if !self.extended => self.put(quick, vec![0x7F, 0x27, 0x7F]),
            0x27 => match req.get(1).copied() {
                Some(1) => {
                    let mut a = vec![0x67, 1];
                    a.extend(SEED);
                    self.put(quick, a);
                }
                Some(2) if req[2..] == key_for(&SEED)[..] => {
                    self.unlocked = true;
                    self.put(quick, vec![0x67, 2]);
                }
                Some(2) => self.put(quick, vec![0x7F, 0x27, 0x35]),
                _ => self.put(quick, vec![0x7F, 0x27, 0x12]),
            },
            _ if !self.extended && self.backend.needs_session(sid) => {
                self.put(quick, vec![0x7F, sid, 0x7F])
            }
            _ if !self.unlocked && self.backend.needs_unlock(sid) => {
                self.put(quick, vec![0x7F, sid, 0x33])
            }
            _ => {
                let r = self.backend.handle(req);
                self.answer(now, sid, r);
            }
        }
    }

    /// Queues a service's answer, with "response pending" while the work goes on.
    fn answer(&mut self, now: Duration, sid: u8, r: Reply) {
        let first = now + self.profile.times.p2 / 2;
        let done = now + r.busy.max(self.profile.times.p2 / 2);
        if done > first {
            let gap = self
                .profile
                .pending_gap
                .unwrap_or(self.profile.times.p2_star.mul_f64(0.75))
                .max(Duration::from_millis(1));
            let mut t = first;
            // a busy of hours at a 1 ms gap would queue millions of entries: a request gets at most MAX_PENDING
            let mut n = 0;
            while t < done && n < MAX_PENDING {
                self.put(t, vec![0x7F, sid, 0x78]);
                t += gap;
                n += 1;
            }
        }
        self.busy_until = done;
        // work that never ends has no last answer
        if !r.data.is_empty() {
            self.put(done, r.data);
        }
    }

    /// The earliest answer due at or before `until`, taken.
    pub fn poll(&mut self, until: Duration) -> Option<Release> {
        let i = self
            .queue
            .iter()
            .enumerate()
            .filter(|(_, r)| r.at <= until)
            .min_by_key(|(i, r)| (r.at, *i))?
            .0;
        Some(self.queue.remove(i))
    }

    /// When the next answer is due.
    pub fn next_due(&self) -> Option<Duration> {
        self.queue.iter().map(|r| r.at).min()
    }
}

/// A `TimedEcu` on a link at a scale of real time (`SimBus::with_timed`, `SimPassThru::with_timed`): requests to `tx` go to
/// it, its answers come from `rx` when `release_at` has come: virtual time times `scale` after the start.
pub struct Timed {
    pub tx: u32,
    pub rx: u32,
    pub ecu: TimedEcu,
    scale: f64,
    start: Instant,
    due: VecDeque<(Instant, Vec<u8>)>,
}

impl Timed {
    /// `scale` is kept to 1e-6 ... 1e6 (0, a negative or a non-number would divide by zero or panic in `Duration`); a
    /// non-number is 1.
    pub fn new(tx: u32, rx: u32, ecu: TimedEcu, scale: f64) -> Timed {
        let scale = if scale.is_finite() {
            scale.clamp(1e-6, 1e6)
        } else {
            1.0
        };
        Timed {
            tx,
            rx,
            ecu,
            scale,
            start: Instant::now(),
            due: VecDeque::new(),
        }
    }

    fn virtual_now(&self) -> Duration {
        self.start.elapsed().div_f64(self.scale)
    }

    /// A request to the module.
    pub fn request(&mut self, data: &[u8]) {
        let now = self.virtual_now();
        self.ecu.handle(now, data);
        while let Some(r) = self.ecu.poll(Duration::MAX) {
            let at = self.start + r.at.mul_f64(self.scale);
            let pos = self.due.partition_point(|d| d.0 <= at);
            self.due.insert(pos, (at, r.data));
        }
    }

    /// The next answer, waiting up to `timeout` for one to come due; None when none did (a silent module still takes
    /// the whole `timeout`, as a real bus does). The time it was released, in seconds from the start, comes with it.
    pub fn next(&mut self, timeout: Duration) -> Option<(f64, Vec<u8>)> {
        let limit = Instant::now() + timeout;
        match self.due.front() {
            Some((at, _)) if *at <= limit => {
                let at = *at;
                if let Some(wait) = at.checked_duration_since(Instant::now()) {
                    std::thread::sleep(wait);
                }
                let (at, data) = self.due.pop_front()?;
                Some((at.duration_since(self.start).as_secs_f64(), data))
            }
            _ => {
                std::thread::sleep(timeout);
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    struct Slow(Duration);
    impl Backend for Slow {
        fn handle(&mut self, req: &[u8]) -> Reply {
            Reply::after(vec![req[0] + 0x40, req[1]], self.0)
        }
    }

    fn open(e: &mut TimedEcu, at: u64) {
        e.handle(ms(at), &[0x10, 0x03]);
        e.handle(ms(at + 1), &[0x27, 0x01]);
        e.handle(ms(at + 2), &[0x27, 0x02, 0xA5, 0x3C]);
    }

    #[test]
    fn a_busy_service_repeats_pending_about_every_three_quarters_of_p2_star_then_answers() {
        let mut e = TimedEcu::with_backend(
            Profile::with_times(ms(20), ms(50), ms(500)),
            Box::new(Slow(ms(200))),
        );
        open(&mut e, 0);
        while e.poll(Duration::MAX).is_some() {}
        e.handle(ms(10), &[0x31, 0x01]);
        let mut got = Vec::new();
        while let Some(r) = e.poll(Duration::MAX) {
            got.push(r);
        }
        let pend: Vec<_> = got
            .iter()
            .filter(|r| r.data == [0x7F, 0x31, 0x78])
            .collect();
        assert!(pend.len() >= 4, "{got:?}");
        assert_eq!(pend[0].at, ms(20), "the first inside P2");
        assert_eq!(pend[1].at - pend[0].at, ms(37) + Duration::from_micros(500));
        let last = got.last().unwrap();
        assert_eq!(last.data, [0x71, 0x01]);
        assert_eq!(last.at, ms(210));
    }

    #[test]
    fn s3_silence_drops_the_session_and_relocks() {
        let mut e = TimedEcu::new(Profile::with_times(ms(20), ms(50), ms(100)));
        open(&mut e, 0);
        assert!(e.extended() && e.unlocked());
        e.handle(ms(50), &[0x3E, 0x80]);
        e.handle(ms(140), &[0x3E, 0x80]);
        assert!(e.extended(), "tester present kept it");
        e.handle(ms(300), &[0x3E, 0x80]);
        assert!(!e.extended() && !e.unlocked());
        assert_eq!(e.s3_drops, 1);
    }

    #[test]
    fn the_session_answer_carries_the_record_by_default_and_can_leave_it_out() {
        let mut e = TimedEcu::new(Profile::default());
        e.handle(ms(0), &[0x10, 0x03]);
        assert_eq!(
            e.poll(Duration::MAX).unwrap().data,
            [0x50, 0x03, 0x00, 0x32, 0x01, 0xF4]
        );
        let mut e = TimedEcu::new(Profile {
            record_in_50: false,
            ..Profile::default()
        });
        e.handle(ms(0), &[0x10, 0x03]);
        assert_eq!(e.poll(Duration::MAX).unwrap().data, [0x50, 0x03]);
    }

    #[test]
    fn a_request_while_busy_is_told_so_and_a_locked_service_is_refused() {
        let mut e = TimedEcu::with_backend(
            Profile::with_times(ms(20), ms(50), ms(1000)),
            Box::new(Slow(ms(300))),
        );
        e.handle(ms(0), &[0x10, 0x03]);
        e.handle(ms(1), &[0x31, 0x01]);
        let all: Vec<_> = std::iter::from_fn(|| e.poll(Duration::MAX)).collect();
        assert!(all.iter().any(|r| r.data == [0x7F, 0x31, 0x33]), "{all:?}");
        open(&mut e, 10);
        let _: Vec<_> = std::iter::from_fn(|| e.poll(Duration::MAX)).collect();
        e.handle(ms(20), &[0x31, 0x01]);
        e.handle(ms(30), &[0x31, 0x01]);
        let all: Vec<_> = std::iter::from_fn(|| e.poll(Duration::MAX)).collect();
        assert!(all.iter().any(|r| r.data == [0x7F, 0x31, 0x21]), "{all:?}");
    }

    // ---- over the links (ICA-152): real waits at a scale ----

    use crate::canlink::{CanLink, SimBus};
    use crate::link::Link;
    use crate::passthru::{PassThruLink, SimPassThru};
    use crate::sim::SimCar;
    use crate::timing::Policy;

    const TX: u32 = 0x7E2;
    const RX: u32 = 0x7EA;

    fn can(profile: Profile, busy: Duration, scale: f64) -> CanLink<SimBus> {
        let ecu = TimedEcu::with_backend(profile, Box::new(Slow(busy)));
        let bus = SimBus::new(SimCar::new()).with_timed(Timed::new(TX, RX, ecu, scale));
        CanLink::connect(bus, "vcan0").unwrap()
    }

    fn pass(profile: Profile, busy: Duration, scale: f64) -> PassThruLink<SimPassThru> {
        let ecu = TimedEcu::with_backend(profile, Box::new(Slow(busy)));
        let dev = SimPassThru::new(SimCar::new()).with_timed(Timed::new(TX, RX, ecu, scale));
        PassThruLink::connect(dev).unwrap()
    }

    /// Opens the extended session and unlocks, over `ask`; returns the session answer.
    type Ask<'a> = dyn FnMut(&[u8]) -> Result<Vec<u8>, crate::elm::ObdError> + 'a;

    fn unlock(ask: &mut Ask) -> Vec<u8> {
        let a = ask(&[0x10, 0x03]).unwrap();
        assert_eq!(ask(&[0x27, 0x01]).unwrap()[..2], [0x67, 0x01]);
        assert_eq!(ask(&[0x27, 0x02, 0xA5, 0x3C]).unwrap(), [0x67, 0x02]);
        a
    }

    fn can_ask(
        l: &mut CanLink<SimBus>,
    ) -> impl FnMut(&[u8]) -> Result<Vec<u8>, crate::elm::ObdError> + '_ {
        move |d| l.request_to(TX, RX, d).map(|a| a[0].data.clone())
    }

    fn pass_ask(
        l: &mut PassThruLink<SimPassThru>,
    ) -> impl FnMut(&[u8]) -> Result<Vec<u8>, crate::elm::ObdError> + '_ {
        move |d| l.request_to(TX, RX, d).map(|a| a[0].data.clone())
    }

    fn scaled() -> Profile {
        Profile::with_times(ms(20), ms(50), ms(5000))
    }

    /// An erase longer than P2* sends several 78s, then the answer, and the tester waits it out.
    #[test]
    fn an_erase_longer_than_p2_star_is_waited_out_over_canlink_and_passthru() {
        let mut l = can(scaled(), ms(200), 1.0);
        let rec = unlock(&mut can_ask(&mut l));
        l.note_session_answer(&rec, &Policy::default());
        let a = l.request_to(TX, RX, &[0x31, 0x01]).unwrap();
        assert_eq!(a[0].data, [0x71, 0x01]);
        let t = l.frames_mut().timed().unwrap();
        assert_eq!(t.ecu.received.len(), 4, "the erase went once");
        let mut p = pass(scaled(), ms(200), 1.0);
        let rec = unlock(&mut pass_ask(&mut p));
        let wait = p.note_session_answer(&rec, &Policy::default());
        assert_eq!(wait, ms(300), "P2* 50 ms plus the 250 ms margin");
        let a = p.request_to(TX, RX, &[0x31, 0x01]).unwrap();
        assert_eq!(a[0].data, [0x71, 0x01]);
        assert_eq!(
            p.device().timed().unwrap().ecu.received.len(),
            4,
            "the request went once: no re-send after a pending answer"
        );
    }

    /// A module silent past P2* is reported as timed out (no answer).
    #[test]
    fn a_module_silent_past_p2_star_times_out_over_both_links() {
        let profile = Profile {
            pending_gap: Some(Duration::from_secs(2)),
            ..scaled()
        };
        let policy = Policy {
            margin: ms(10),
            ..Policy::default()
        };
        let mut l = can(profile, Duration::from_secs(5), 1.0);
        let rec = unlock(&mut can_ask(&mut l));
        l.note_session_answer(&rec, &policy);
        let t0 = std::time::Instant::now();
        let e = l.request_to(TX, RX, &[0x31, 0x01]).unwrap_err();
        assert!(matches!(e, crate::elm::ObdError::NoData), "{e:?}");
        assert!(
            t0.elapsed() < ms(1500),
            "gave up after P2*, not the 2 s gap"
        );
        let mut p = pass(profile, Duration::from_secs(5), 1.0);
        let rec = unlock(&mut pass_ask(&mut p));
        p.note_session_answer(&rec, &policy);
        let e = p.request_to(TX, RX, &[0x31, 0x01]).unwrap_err();
        assert!(matches!(e, crate::elm::ObdError::NoData), "{e:?}");
    }

    /// A scaled S3 gap drops the session and re-locks.
    #[test]
    fn a_scaled_s3_gap_drops_the_session_and_relocks_over_canlink() {
        let mut l = can(Profile::with_times(ms(20), ms(50), ms(100)), ms(0), 1.0);
        unlock(&mut can_ask(&mut l));
        std::thread::sleep(ms(200));
        let a = l.request_to(TX, RX, &[0x31, 0x01]).unwrap();
        assert_eq!(a[0].data, [0x7F, 0x31, 0x7F], "extended session gone");
        let t = l.frames_mut().timed().unwrap();
        assert_eq!(t.ecu.s3_drops, 1);
        assert!(!t.ecu.unlocked());
    }

    /// A bench ECU declaring P2* of 10 s with 78s about 8 s apart is waited out over both links (time scaled 1:200, the
    /// client's waits too); a client that kept the 5 s default would have given up.
    #[test]
    fn p2_star_of_ten_seconds_with_78s_eight_seconds_apart_is_waited_out() {
        let scale = 0.005;
        let profile = Profile {
            times: SessionTimes {
                p2: ms(50),
                p2_star: Duration::from_secs(10),
            },
            s3: Duration::from_secs(600),
            record_in_50: true,
            pending_gap: Some(Duration::from_secs(8)),
        };
        let policy = Policy {
            scale,
            ..Policy::default()
        };
        let busy = Duration::from_secs(20);
        let mut l = can(profile, busy, scale);
        let rec = unlock(&mut can_ask(&mut l));
        assert_eq!(
            l.note_session_answer(&rec, &policy),
            Duration::from_micros(51_250)
        );
        let a = l.request_to(TX, RX, &[0x31, 0x01]).unwrap();
        assert_eq!(a[0].data, [0x71, 0x01]);
        let mut p = pass(profile, busy, scale);
        let rec = unlock(&mut pass_ask(&mut p));
        p.note_session_answer(&rec, &policy);
        let a = p.request_to(TX, RX, &[0x31, 0x01]).unwrap();
        assert_eq!(a[0].data, [0x71, 0x01]);
        // without the record the wait is the 5 s default (scaled: 25 ms), shorter than the 40 ms gap
        let mut l = can(profile, busy, scale);
        unlock(&mut can_ask(&mut l));
        let w = l.note_session_answer(&[0x50, 0x03], &policy);
        assert_eq!(w, Duration::from_secs(5).mul_f64(scale));
        let e = l.request_to(TX, RX, &[0x31, 0x01]).unwrap_err();
        assert!(matches!(e, crate::elm::ObdError::NoData), "{e:?}");
    }

    /// The client itself reads the session answer's P2* record: no caller has to call `note_session_answer`.
    #[test]
    fn the_links_take_p2_star_from_the_session_answer_themselves() {
        let profile = Profile {
            times: SessionTimes {
                p2: ms(50),
                p2_star: Duration::from_secs(10),
            },
            ..scaled()
        };
        let mut l = can(profile, ms(0), 1.0);
        assert_eq!(l.learned_wait(TX, RX), None);
        unlock(&mut can_ask(&mut l));
        assert_eq!(l.learned_wait(TX, RX), Some(ms(10_250)));
        assert_eq!(
            l.learned_wait(TX + 1, RX),
            None,
            "other modules are not touched"
        );
        assert_eq!(
            l.timing.pending,
            Duration::from_secs(5),
            "the link's own is not changed"
        );
        let mut p = pass(profile, ms(0), 1.0);
        assert_eq!(p.learned_wait(TX, RX), None);
        unlock(&mut pass_ask(&mut p));
        assert_eq!(p.learned_wait(TX, RX), Some(ms(10_250)));
        assert_eq!(p.timing.pending, Duration::from_secs(5));
    }

    /// P2* of 0 never shortens the wait below 5 s, and a short session answer learns nothing (ICA-152 review).
    #[test]
    fn a_zero_p2_star_does_not_lower_the_wait_and_a_short_answer_learns_nothing() {
        let profile = Profile {
            times: SessionTimes {
                p2: ms(50),
                p2_star: Duration::ZERO,
            },
            ..scaled()
        };
        let mut l = can(profile, ms(0), 1.0);
        unlock(&mut can_ask(&mut l));
        assert_eq!(l.learned_wait(TX, RX), Some(Duration::from_secs(5)));
        let mut p = pass(profile, ms(0), 1.0);
        unlock(&mut pass_ask(&mut p));
        assert_eq!(p.learned_wait(TX, RX), Some(Duration::from_secs(5)));
        // a module that gives no record: nothing learned, a custom Timing stays
        let none = Profile {
            record_in_50: false,
            ..scaled()
        };
        let t = crate::canlink::Timing {
            pending: ms(70),
            ..Default::default()
        };
        let ecu = TimedEcu::with_backend(none, Box::new(Slow(ms(0))));
        let bus = SimBus::new(SimCar::new()).with_timed(Timed::new(TX, RX, ecu, 1.0));
        let mut l = CanLink::with_timing(bus, "vcan0", t).unwrap();
        unlock(&mut can_ask(&mut l));
        assert_eq!(l.learned_wait(TX, RX), None);
        assert_eq!(l.timing.pending, ms(70));
    }

    /// A large P2* declared by one module lengthens that module's waits only.
    #[test]
    fn a_large_p2_star_on_one_module_does_not_touch_another() {
        let profile = Profile {
            times: SessionTimes {
                p2: ms(50),
                p2_star: Duration::from_secs(50),
            },
            ..scaled()
        };
        let mut l = can(profile, ms(0), 1.0);
        unlock(&mut can_ask(&mut l));
        assert_eq!(l.learned_wait(TX, RX), Some(ms(50_250)));
        assert_eq!(l.learned_wait(0x7E1, 0x7E9), None);
        assert_eq!(l.timing.pending, Duration::from_secs(5));
    }

    /// A busy of hours queues a bounded number of pending answers, and a scale of 0 does not panic.
    #[test]
    fn a_busy_of_hours_and_a_zero_scale_are_bounded() {
        let mut e = TimedEcu::with_backend(
            Profile {
                pending_gap: Some(ms(0)),
                ..scaled()
            },
            Box::new(Slow(Duration::from_secs(36_000))),
        );
        open(&mut e, 0);
        e.handle(ms(10), &[0x31, 0x01]);
        assert!(e.queue.len() <= MAX_PENDING + 8, "{}", e.queue.len());
        for scale in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            let ecu = TimedEcu::new(scaled());
            let mut t = Timed::new(TX, RX, ecu, scale);
            t.request(&[0x10, 0x03]);
        }
    }

    /// Frames of the timed bus carry the time they were released.
    #[test]
    fn simbus_frames_carry_their_release_time() {
        use crate::canlink::Frames;
        let ecu = TimedEcu::new(scaled());
        let mut bus = SimBus::new(SimCar::new()).with_timed(Timed::new(TX, RX, ecu, 1.0));
        let f = |d: &[u8]| crate::bus::Frame {
            id: TX,
            ext: false,
            data: [&[d.len() as u8][..], d].concat(),
            at: 0.0,
        };
        std::thread::sleep(ms(30));
        bus.send(&f(&[0x10, 0x01])).unwrap();
        let r = bus.recv(ms(500)).unwrap().unwrap();
        assert_eq!(r.id, RX);
        assert!(r.at >= 0.03, "released at {}", r.at);
    }
}
