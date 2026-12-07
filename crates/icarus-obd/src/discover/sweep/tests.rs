use super::*;
use crate::elm::Elm;
use crate::sim::recording::Recorder;
use crate::sim::SimCar;
use std::cell::Cell;
use std::collections::VecDeque;

thread_local! {
    static CLOCK: Cell<Duration> = const { Cell::new(Duration::ZERO) };
}
fn fake_now() -> Instant {
    static BASE: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *BASE.get_or_init(Instant::now) + CLOCK.with(|c| c.get())
}
fn fake_sleep(d: Duration) {
    CLOCK.with(|c| c.set(c.get() + d));
}
fn never() -> Option<String> {
    None
}
fn pacer() -> Pacer {
    Pacer::new(fake_now, fake_sleep, never)
}

fn addr(tx: u32, name: &str) -> ModuleAddr {
    ModuleAddr {
        tx,
        rx: None,
        name: name.into(),
        ext: None,
        bus: None,
        kind: String::new(),
        checked: false,
        source: String::new(),
        same_as: None,
    }
}

type Answerer = Box<dyn FnMut(usize, &[u8]) -> Option<Vec<u8>>>;

/// A made-up module and vehicle: `answer` gets the count of module requests so far and the request.
struct Fake {
    sent: Vec<Vec<u8>>,
    broadcast: Vec<Vec<u8>>,
    volts: Option<f64>,
    pid42: Option<f64>,
    answer: Answerer,
}

fn plain(_: usize, d: &[u8]) -> Option<Vec<u8>> {
    match d {
        [0x22, 0xF1, lo] if matches!(lo, 0x87 | 0x88 | 0x89 | 0x8A | 0x91 | 0x97) => {
            Some(vec![0x62, 0xF1, *lo, b'I', b'C', b'A'])
        }
        [0x22, 0x1F, 0x06] => Some(vec![0x62, 0x1F, 0x06, 1, 2, 3]),
        [s, ..] => Some(vec![0x7F, *s, 0x31]),
        [] => None,
    }
}

impl Fake {
    fn new(answer: impl FnMut(usize, &[u8]) -> Option<Vec<u8>> + 'static) -> Fake {
        Fake {
            sent: vec![],
            broadcast: vec![],
            volts: Some(13.0),
            pid42: None,
            answer: Box::new(answer),
        }
    }
    fn count(&self, req: &[u8]) -> usize {
        self.sent.iter().filter(|r| r.as_slice() == req).count()
    }
}

impl Link for Fake {
    fn request(&mut self, d: &[u8]) -> Result<Vec<Answer>, ObdError> {
        self.broadcast.push(d.to_vec());
        match (d, self.pid42) {
            ([0x01, 0x42], Some(v)) => {
                let mv = (v * 1000.0) as u16;
                let [a, b] = mv.to_be_bytes();
                Ok(vec![Answer {
                    from: "7E8".into(),
                    data: vec![0x41, 0x42, a, b],
                }])
            }
            _ => Err(ObdError::NoData),
        }
    }
    fn request_to(&mut self, _: u32, rx: u32, d: &[u8]) -> Result<Vec<Answer>, ObdError> {
        self.sent.push(d.to_vec());
        let n = self.sent.len();
        match (self.answer)(n, d) {
            Some(data) => Ok(vec![Answer {
                from: format!("{rx:03X}"),
                data,
            }]),
            None => Err(ObdError::NoData),
        }
    }
    fn protocol(&self) -> Protocol {
        Protocol::Can11At500
    }
    fn adapter(&self) -> String {
        "a made-up vehicle".into()
    }
    fn voltage(&mut self) -> Option<f64> {
        self.volts
    }
}

/// Scripted conditions.
struct Vit {
    volts: Option<f64>,
    speeds: VecDeque<Option<f64>>,
    speed_default: Option<f64>,
    codes: VecDeque<Option<BTreeSet<String>>>,
    speed_reads: usize,
}
fn set(c: &[&str]) -> Option<BTreeSet<String>> {
    Some(c.iter().map(|s| s.to_string()).collect())
}
impl Vit {
    fn calm() -> Vit {
        Vit {
            volts: Some(13.2),
            speeds: VecDeque::new(),
            speed_default: Some(0.0),
            codes: VecDeque::new(),
            speed_reads: 0,
        }
    }
}
impl Vitals for Vit {
    fn volts(&mut self, _: &mut dyn Link) -> Option<f64> {
        self.volts
    }
    fn speed_kmh(&mut self, _: &mut dyn Link) -> Option<f64> {
        self.speed_reads += 1;
        self.speeds.pop_front().unwrap_or(self.speed_default)
    }
    fn codes(&mut self, _: &mut dyn Link) -> Option<BTreeSet<String>> {
        if self.codes.len() > 1 {
            self.codes.pop_front().unwrap()
        } else {
            self.codes.front().cloned().unwrap_or_else(|| set(&[]))
        }
    }
}

fn toyota() -> (Vec<Profile>, Fence) {
    (crate::vehicles::builtin(), Fence::default())
}
fn vehicle<'a>(p: &'a [Profile], f: &'a Fence) -> Vehicle<'a> {
    Vehicle {
        profiles: p,
        make: Some("toyota"),
        also: None,
        set: None,
        fence: f,
        vin: None,
    }
}
fn opts(mode: Mode, range: Option<RangeInclusive<u16>>) -> Options {
    Options {
        range,
        ..Options::new(mode)
    }
}
const IDENTITY_REQS: [[u8; 3]; 6] = [
    [0x22, 0xF1, 0x87],
    [0x22, 0xF1, 0x88],
    [0x22, 0xF1, 0x89],
    [0x22, 0xF1, 0x8A],
    [0x22, 0xF1, 0x91],
    [0x22, 0xF1, 0x97],
];
const ENGINE: u32 = 0x7E0;

fn go(link: &mut Fake, vit: &mut Vit, o: &Options, rec: &Record, m: &ModuleAddr) -> Report {
    let (p, f) = toyota();
    let v = vehicle(&p, &f);
    run(link, &mut pacer(), vit, &v, std::slice::from_ref(m), o, rec)
}

#[test]
fn the_skip_lists_and_the_swept_allow_list_hold() {
    for did in [
        0xFA00u16, 0xFA7F, 0xFAFF, 0xF200, 0xF2FF, 0xF3FF, 0xF190, 0xF18C, 0xF198, 0xF19A,
    ] {
        assert!(never_swept(did), "{did:04X}");
        let b = did.to_be_bytes();
        assert!(allowed(To::Swept, &[0x22, b[0], b[1]]).is_err());
    }
    assert!(data_ids().all(|d| !never_swept(d)));
    assert!(allowed(To::Swept, &[0x22, 0x01, 0x00]).is_ok());
    assert!(
        allowed(To::One, &[0x22, 0x01, 0x00]).is_err(),
        "ICA-125's own list is as it was"
    );
    for req in [
        &[0x04][..],
        &[0x14, 0xFF, 0xFF, 0xFF],
        &[0x10, 0x03],
        &[0x27, 0x01],
        &[0x2E, 0x01, 0x00, 0x00],
        &[0x31, 0x01, 0x00, 0x00],
        &[0x23, 0x00],
        &[0x22, 0x01],
    ] {
        assert!(allowed(To::Swept, req).is_err(), "{req:02X?}");
    }
    // by priority: the Toyota-seen high bytes first, then the rest
    let ids: Vec<u16> = data_ids().collect();
    assert_eq!(ids[0], 0x0100);
    assert_eq!(ids[256], 0x1000);
    let at = |hi: u16| ids.iter().position(|d| d >> 8 == hi).unwrap();
    assert!(at(0x2B) < at(0x00) && at(0x2B) < at(0x02) && at(0x1F) < at(0x03));
    assert!(ids.contains(&0x0000) && !ids.iter().any(|d| d >> 8 == 0xFA));
}

#[test]
fn an_unlisted_module_and_a_fenced_one_get_identity_reads_only() {
    // 7A5 is named by no profile; 780 is Toyota's airbag module
    for (tx, word) in [(0x7A5, "not known"), (0x780, "airbag")] {
        let mut link = Fake::new(plain);
        let r = go(
            &mut link,
            &mut Vit::calm(),
            &opts(Mode::Discover, None),
            &Record::default(),
            &addr(tx, "m"),
        );
        assert!(
            matches!(&r.modules[0].end, End::IdentityOnly(w) if w.contains(word)),
            "{:?}",
            r.modules[0].end
        );
        assert!(!link.sent.is_empty());
        for s in &link.sent {
            assert!(
                IDENTITY_REQS.iter().any(|i| i[..] == s[..]),
                "{s:02X?} is no identity read"
            );
        }
        assert!(link.broadcast.is_empty(), "no conditions read for it");
    }
}

#[test]
fn a_module_with_a_kind_in_the_chosen_set_counts_as_listed() {
    let (p, f) = toyota();
    let files = vec![
        (
            "set.toml".to_string(),
            "format = 1\nname = \"test\"\nmake = \"toyota\"\n\n[source]\nfrom = \"hand\"\n"
                .to_string(),
        ),
        (
            "m.toml".to_string(),
            "format = 1\n\n[module]\nname = \"body\"\ntx = 0x7A5\nkind = \"body\"\n".to_string(),
        ),
    ];
    let set = moddata::load_files(&files, "test", &p)
        .unwrap()
        .on_vehicle(&p, Some("toyota"));
    let v = Vehicle {
        set: Some(&set),
        ..vehicle(&p, &f)
    };
    let mut link = Fake::new(plain);
    let r = run(
        &mut link,
        &mut pacer(),
        &mut Vit::calm(),
        &v,
        &[addr(0x7A5, "body")],
        &opts(Mode::Discover, Some(0x1F00..=0x1F0F)),
        &Record::default(),
    );
    assert_eq!(r.modules[0].end, End::Finished, "{:?}", r.modules[0]);
    assert!(link.count(&[0x22, 0x1F, 0x06]) >= 1);
    assert_eq!(r.modules[0].found.len(), 1);
}

#[test]
fn a_sweep_resumes_from_the_record() {
    let mut rec = Record::default();
    for (req, got, code) in [
        ("221F06", "data", None),
        ("221F01", "refused", Some(0x31)),
        ("221F02", "silent", None),
    ] {
        rec.requests.insert(
            format!("7E0 {req}"),
            record::Entry {
                module: "7E0".into(),
                request: req.into(),
                got: got.into(),
                code,
                count: 1,
                ..Default::default()
            },
        );
    }
    assert_eq!(done_in(&rec, 0x7E0, None).len(), 2);
    let mut link = Fake::new(plain);
    let r = go(
        &mut link,
        &mut Vit::calm(),
        &opts(Mode::Discover, Some(0x1F00..=0x1F0F)),
        &rec,
        &addr(ENGINE, "engine"),
    );
    assert_eq!(link.count(&[0x22, 0x1F, 0x06]), 0);
    assert_eq!(link.count(&[0x22, 0x1F, 0x01]), 0);
    assert!(
        link.count(&[0x22, 0x1F, 0x02]) >= 1,
        "went unanswered: asked again"
    );
    assert_eq!(r.modules[0].resumed, 2);
}

#[test]
fn a_new_code_stops_the_sweep_and_is_kept() {
    let mut vit = Vit::calm();
    vit.codes = VecDeque::from([
        set(&["7E8 P0100"]),
        set(&["7E8 P0100"]),
        set(&["7E8 P0100", "7E8 U0100"]),
    ]);
    let mut link = Fake::new(plain);
    let o = Options {
        check_every: 10,
        ..opts(Mode::Discover, None)
    };
    let r = go(
        &mut link,
        &mut vit,
        &o,
        &Record::default(),
        &addr(ENGINE, "engine"),
    );
    assert!(matches!(&r.modules[0].end, End::Stopped(w) if w.contains("new trouble code")));
    assert_eq!(r.new_codes, ["7E8 U0100"]);
    assert!(r.ended.is_some());
    assert!(link.sent.len() < 6 + 40, "{}", link.sent.len());
}

#[test]
fn motion_or_an_unreadable_speed_pauses_it() {
    // above 0 for a while, then parked: it goes on
    let mut vit = Vit::calm();
    vit.speeds = VecDeque::from([Some(30.0), Some(30.0), Some(0.0)]);
    let mut link = Fake::new(plain);
    let o = Options {
        check_every: 5,
        ..opts(Mode::Discover, Some(0x1F00..=0x1F1F))
    };
    let r = go(
        &mut link,
        &mut vit,
        &o,
        &Record::default(),
        &addr(ENGINE, "engine"),
    );
    assert_eq!(r.modules[0].end, End::Finished);
    assert!(vit.speed_reads >= 3);
    // unreadable: paused, resumable, and nothing more asked
    let mut vit = Vit::calm();
    vit.speed_default = None;
    let mut link = Fake::new(plain);
    let r = go(
        &mut link,
        &mut vit,
        &o,
        &Record::default(),
        &addr(ENGINE, "engine"),
    );
    assert!(matches!(&r.modules[0].end, End::Paused(w) if w.contains("could not be read")));
    assert!(
        link.sent.len() <= IDENTITY_REQS.len() + 5,
        "{}",
        link.sent.len()
    );
    // above 0 for good: paused too
    let mut vit = Vit::calm();
    vit.speed_default = Some(12.0);
    let mut link = Fake::new(plain);
    let r = go(
        &mut link,
        &mut vit,
        &o,
        &Record::default(),
        &addr(ENGINE, "engine"),
    );
    assert!(matches!(&r.modules[0].end, End::Paused(w) if w.contains("above 0")));
}

#[test]
fn a_silent_module_stops_its_sweep() {
    let mut link = Fake::new(|n, d| {
        if n > IDENTITY_REQS.len() + 10 {
            None
        } else {
            plain(n, d)
        }
    });
    let r = go(
        &mut link,
        &mut Vit::calm(),
        &opts(Mode::Discover, None),
        &Record::default(),
        &addr(ENGINE, "engine"),
    );
    assert!(
        matches!(&r.modules[0].end, End::Stopped(w) if w.contains("unanswered")),
        "{:?}",
        r.modules[0].end
    );
    assert!(link.sent.len() < IDENTITY_REQS.len() + 20);
}

#[test]
fn a_module_that_reset_stops_its_sweep() {
    let mut link = Fake::new(|n, d| {
        if n > 150 && d == [0x22, 0xF1, 0x88] {
            return Some(vec![0x62, 0xF1, 0x88, b'N', b'E', b'W']);
        }
        plain(n, d)
    });
    let o = Options {
        identity_every: 50,
        ..opts(Mode::Discover, None)
    };
    let r = go(
        &mut link,
        &mut Vit::calm(),
        &o,
        &Record::default(),
        &addr(ENGINE, "engine"),
    );
    assert!(
        matches!(&r.modules[0].end, End::Stopped(w) if w.contains("reset")),
        "{:?}",
        r.modules[0].end
    );
}

#[test]
fn the_voltage_comes_from_pid_42_when_the_link_gives_none() {
    let mut link = Fake::new(plain);
    link.volts = None;
    link.pid42 = Some(13.4);
    let mut v = StandardVitals;
    assert_eq!(v.volts(&mut link), Some(13.4));
    assert_eq!(link.broadcast, [vec![0x01, 0x42]]);
    // below 12.2 it does not start
    link.pid42 = Some(11.9);
    let (p, f) = toyota();
    let veh = vehicle(&p, &f);
    let r = run(
        &mut link,
        &mut pacer(),
        &mut StandardVitals,
        &veh,
        &[addr(ENGINE, "engine")],
        &opts(Mode::Discover, Some(0x1F00..=0x1F0F)),
        &Record::default(),
    );
    assert!(
        matches!(&r.modules[0].end, End::NotStarted(w) if w.contains("11.9")),
        "{:?}",
        r.modules[0].end
    );
    assert_eq!(link.sent.len(), IDENTITY_REQS.len());
}

#[test]
fn a_low_battery_mid_sweep_stops_it() {
    struct Sag(usize);
    impl Vitals for Sag {
        fn volts(&mut self, _: &mut dyn Link) -> Option<f64> {
            self.0 += 1;
            Some(if self.0 > 3 { 12.0 } else { 13.0 })
        }
        fn speed_kmh(&mut self, _: &mut dyn Link) -> Option<f64> {
            Some(0.0)
        }
        fn codes(&mut self, _: &mut dyn Link) -> Option<BTreeSet<String>> {
            Some(BTreeSet::new())
        }
    }
    let (p, f) = toyota();
    let v = vehicle(&p, &f);
    let mut link = Fake::new(plain);
    let r = run(
        &mut link,
        &mut pacer(),
        &mut Sag(0),
        &v,
        &[addr(ENGINE, "e")],
        &opts(Mode::Discover, None),
        &Record::default(),
    );
    assert!(
        matches!(&r.modules[0].end, End::Stopped(w) if w.contains("12.0 V")),
        "{:?}",
        r.modules[0].end
    );
}

#[test]
fn with_no_voltage_at_all_a_charger_allows_fifteen_minutes_and_none_does_not_start() {
    let mut vit = Vit::calm();
    vit.volts = None;
    let mut link = Fake::new(plain);
    let r = go(
        &mut link,
        &mut vit,
        &opts(Mode::Discover, None),
        &Record::default(),
        &addr(ENGINE, "engine"),
    );
    assert!(matches!(&r.modules[0].end, End::NotStarted(w) if w.contains("charger")));
    assert_eq!(
        link.sent.len(),
        IDENTITY_REQS.len(),
        "nothing but the identity read was sent"
    );
    // attested: it runs, and ends at 15 minutes
    let mut vit = Vit::calm();
    vit.volts = None;
    let mut link = Fake::new(plain);
    let o = Options {
        charger: true,
        ..opts(Mode::Discover, None)
    };
    let r = go(
        &mut link,
        &mut vit,
        &o,
        &Record::default(),
        &addr(ENGINE, "engine"),
    );
    assert!(
        matches!(&r.modules[0].end, End::Stopped(w) if w.contains("15 minutes")),
        "{:?}",
        r.modules[0].end
    );
    assert!(
        r.elapsed >= UNATTENDED && r.elapsed < UNATTENDED + Duration::from_secs(30),
        "{:?}",
        r.elapsed
    );
    assert!(
        r.log.iter().any(|l| l.contains("charger")),
        "the attestation is logged"
    );
}

#[test]
fn the_session_cap_holds_and_a_maintainer_is_needed_past_fifteen_minutes() {
    let mut link = Fake::new(plain);
    let o = Options {
        charger: true,
        ..opts(Mode::Discover, None)
    };
    let r = go(
        &mut link,
        &mut Vit::calm(),
        &o,
        &Record::default(),
        &addr(ENGINE, "engine"),
    );
    assert!(
        matches!(&r.modules[0].end, End::Stopped(w) if w.contains("30 minutes")),
        "{:?}",
        r.modules[0].end
    );
    assert!(r.elapsed >= SESSION_CAP && r.elapsed < SESSION_CAP + Duration::from_secs(30));
    // without one it ends at 15
    let mut link = Fake::new(plain);
    let r = go(
        &mut link,
        &mut Vit::calm(),
        &opts(Mode::Discover, None),
        &Record::default(),
        &addr(ENGINE, "engine"),
    );
    assert!(
        matches!(&r.modules[0].end, End::Stopped(w) if w.contains("15 minutes")),
        "{:?}",
        r.modules[0].end
    );
}

#[test]
fn a_lasting_refusal_is_asked_again_only_after_a_silence() {
    let silenced = std::rc::Rc::new(Cell::new(false));
    let s2 = silenced.clone();
    let mut link = Fake::new(move |n, d| {
        if d == [0x22, 0x1F, 0x01] && !s2.replace(true) {
            return None;
        }
        plain(n, d)
    });
    let o = opts(Mode::Discover, Some(0x1F00..=0x1F05));
    let r = go(
        &mut link,
        &mut Vit::calm(),
        &o,
        &Record::default(),
        &addr(ENGINE, "engine"),
    );
    assert_eq!(r.modules[0].end, End::Finished);
    // after a real answer: once
    assert_eq!(link.count(&[0x22, 0x1F, 0x03]), 1);
    assert_eq!(link.count(&[0x22, 0x1F, 0x04]), 1);
    // 1F02 follows the silent 1F01: its refusal is asked once more
    assert_eq!(link.count(&[0x22, 0x1F, 0x02]), 2);
}

#[test]
fn no_clear_or_other_change_is_ever_sent() {
    let mut link = Fake::new(plain);
    let o = Options {
        charger: true,
        ..opts(Mode::Discover, None)
    };
    go(
        &mut link,
        &mut Vit::calm(),
        &o,
        &Record::default(),
        &addr(ENGINE, "engine"),
    );
    let mut link2 = Fake::new(plain);
    go(
        &mut link2,
        &mut Vit::calm(),
        &opts(Mode::Find, None),
        &Record::default(),
        &addr(ENGINE, "engine"),
    );
    for s in link.sent.iter().chain(&link2.sent) {
        assert!(matches!(s[0], 0x21 | 0x22 | 0x19), "{s:02X?}");
        assert!(!crate::lock::changes_vehicle(s), "{s:02X?}");
    }
    assert!(link
        .broadcast
        .iter()
        .all(|b| matches!(b[0], 0x01 | 0x03 | 0x07)));
}

#[test]
fn find_on_the_simulated_vehicle_finds_exactly_its_local_identifiers() {
    let (rec, sent) = Recorder::new(SimCar::new());
    let mut elm = Elm::connect(Box::new(rec)).unwrap();
    sent.lock().unwrap().clear();
    let (p, f) = toyota();
    let v = vehicle(&p, &f);
    let r = run(
        &mut elm,
        &mut pacer(),
        &mut Vit::calm(),
        &v,
        &[addr(ENGINE, "engine (ECM)")],
        &opts(Mode::Find, None),
        &Record::default(),
    );
    let m = &r.modules[0];
    assert_eq!(m.end, End::Finished, "{m:?}");
    let ids: Vec<u16> = m.found.iter().map(|f| f.ident).collect();
    assert_eq!(ids, [0x03, 0x04, 0x05, 0x25, 0xA7, 0xC2]);
    assert_eq!(m.locked, [(0x21, 0x26)]);
    assert_eq!(m.maps.len(), 6, "the maps at 20 to C0 are maps, not values");
    assert!(m.found.iter().all(|f| f.service == 0x21));
    // placeholders: unnamed, unverified
    let def = placeholders(&addr(ENGINE, "engine (ECM)"), &m.found).unwrap();
    assert_eq!(def.requests.len(), 6);
    assert!(def
        .requests
        .iter()
        .all(|q| q.values[0].note.contains("not named, not checked")
            && q.unverified == vec![[0, 9999]]));
    let imp = set_of(
        &set_name(Some("toyota")),
        Some("toyota"),
        "2026-12-06",
        None,
        vec![def],
    );
    assert!(icarus_core::moddata::set_files(imp.set.as_ref().unwrap(), &imp.modules).len() >= 2);
}

#[test]
fn discover_walks_the_maps_first_on_the_simulated_engine() {
    let (rec, _sent) = Recorder::new(SimCar::new());
    let mut elm = Elm::connect(Box::new(rec)).unwrap();
    let (p, f) = toyota();
    let v = vehicle(&p, &f);
    let r = run(
        &mut elm,
        &mut pacer(),
        &mut Vit::calm(),
        &v,
        &[addr(ENGINE, "engine (ECM)")],
        &opts(Mode::Discover, Some(0x1F00..=0x1F0F)),
        &Record::default(),
    );
    let m = &r.modules[0];
    assert_eq!(m.maps.len(), 7);
    let ids: Vec<u16> = m
        .found
        .iter()
        .filter(|f| f.service == 0x21)
        .map(|f| f.ident)
        .collect();
    assert_eq!(ids, [0x03, 0x05, 0x25, 0xA7, 0xC2]);
}
