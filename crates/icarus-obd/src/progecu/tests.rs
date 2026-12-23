//! The programming ECU against a scripted tester: whole sessions over the simulated CAN interface and J2534 device (real
//! waits), and the refusals and faults on a virtual clock (`Bench`), which never sleeps. The VINs are made up (an I in each).

use super::*;
use crate::canlink::{CanLink, SimBus};
use crate::link::Link;
use crate::passthru::{PassThruLink, SimPassThru};
use crate::sim::SimCar;
use crate::simtime::{Profile, Timed, TimedEcu};
use crate::TestDir;

const VIN: &str = "5TFICARUSBENCH001";
const TX: u32 = 0x7E2;
const RX: u32 = 0x7EA;
type Shared = Arc<Mutex<ProgEcu>>;

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn ecu() -> ProgEcu {
    let l = Layout::default();
    ProgEcu::new(
        made_up_image(VIN, 6000, 1),
        l.clone(),
        vec![made_up_checksum(&l)],
    )
    .unwrap()
}

/// The stock image with its limiter raised, its checksum put right.
fn edited(rpm: u16) -> Vec<u8> {
    made_up_image(VIN, rpm, 1)
}

fn profile() -> Profile {
    Profile::with_times(ms(20), ms(50), ms(5000))
}

fn timed(e: ProgEcu) -> (TimedEcu, Shared) {
    let s = Arc::new(Mutex::new(e));
    let t = TimedEcu::with_backend(profile(), Box::new(Handle(s.clone())));
    (t, s)
}

/// `service` and its bytes, then the address and length as 34 has them (four bytes each).
fn at(service: &[u8], r: &Range<usize>) -> Vec<u8> {
    let mut v = service.to_vec();
    v.push(0x44);
    v.extend((r.start as u32).to_be_bytes());
    v.extend((r.len() as u32).to_be_bytes());
    v
}

fn routine(id: u16) -> [u8; 4] {
    [0x31, 1, (id >> 8) as u8, id as u8]
}

fn key(seed: &[u8]) -> Vec<u8> {
    let k = InventedKey.key(seed.try_into().unwrap());
    [&[0x27, 2][..], &k].concat()
}

/// The tester's way to ask: the last answer, None when the ECU said nothing.
trait Ask {
    fn ask(&mut self, req: &[u8]) -> Option<Vec<u8>>;

    fn good(&mut self, req: &[u8]) -> Vec<u8> {
        let a = self
            .ask(req)
            .unwrap_or_else(|| panic!("silence to {:02X?}", &req[..req.len().min(8)]));
        assert_eq!(a[0], req[0] + 0x40, "{a:02X?}");
        a
    }
    fn refused(&mut self, req: &[u8], code: u8) {
        assert_eq!(
            self.ask(req).unwrap(),
            [0x7F, req[0], code],
            "to {:02X?}",
            &req[..req.len().min(12)]
        );
    }
    fn unlock(&mut self) {
        self.good(&[0x10, 3]);
        self.good(&[0x10, 2]);
        let seed = self.good(&[0x27, 1]);
        self.good(&key(&seed[2..]));
    }
    fn erase(&mut self, r: &Range<usize>) {
        self.good(&at(&routine(ERASE), r));
    }
    /// 34, every block, 37. Err: the block (from 0) that got no positive answer, and what it got.
    fn download(&mut self, start: usize, data: &[u8]) -> Result<(), (usize, Option<Vec<u8>>)> {
        let a = self.good(&at(&[0x34, 0], &(start..start + data.len())));
        let max = usize::from(u16::from_be_bytes([a[2], a[3]]));
        for (i, c) in data.chunks(max - 2).enumerate() {
            let counter = (i + 1) as u8;
            let a = self.ask(&[&[0x36, counter][..], c].concat());
            if a.as_deref() != Some(&[0x76, counter]) {
                return Err((i, a));
            }
        }
        self.good(&[0x37]);
        Ok(())
    }
    /// 35, every block, 37.
    fn upload(&mut self, r: &Range<usize>) -> Vec<u8> {
        self.good(&at(&[0x35, 0], r));
        let (mut out, mut counter) = (vec![], 1u8);
        while out.len() < r.len() {
            let a = self.good(&[0x36, counter]);
            assert_eq!(a[1], counter);
            out.extend(&a[2..]);
            counter = counter.wrapping_add(1);
        }
        self.good(&[0x37]);
        out
    }
    /// Read by address (23) in pieces.
    fn read(&mut self, r: &Range<usize>) -> Vec<u8> {
        let mut out = vec![];
        for s in r.clone().step_by(0x80) {
            out.extend(&self.good(&at(&[0x23], &(s..r.end.min(s + 0x80))))[1..]);
        }
        out
    }
    fn check(&mut self, cal: &[u8]) -> bool {
        self.good(&[&routine(CHECK_MEMORY)[..], &crc32(cal).to_be_bytes()].concat())[4] == 0
    }
    /// Erase, download and check the calibration area of `image`.
    fn program(&mut self, image: &[u8]) -> bool {
        let cal = Layout::default().cal;
        self.erase(&cal);
        self.download(cal.start, &image[cal.clone()]).unwrap();
        self.check(&image[cal])
    }
}

impl Ask for CanLink<SimBus> {
    fn ask(&mut self, req: &[u8]) -> Option<Vec<u8>> {
        self.request_to(TX, RX, req).ok().map(|a| a[0].data.clone())
    }
}
impl Ask for PassThruLink<SimPassThru> {
    fn ask(&mut self, req: &[u8]) -> Option<Vec<u8>> {
        self.request_to(TX, RX, req).ok().map(|a| a[0].data.clone())
    }
}

/// The ECU on a virtual clock.
struct Bench {
    t: TimedEcu,
    e: Shared,
    now: Duration,
    pending: usize,
}

impl Bench {
    fn new(e: ProgEcu) -> Bench {
        let (t, e) = timed(e);
        Bench {
            t,
            e,
            now: ms(1),
            pending: 0,
        }
    }
    fn open(e: ProgEcu) -> Bench {
        let mut b = Bench::new(e);
        b.unlock();
        b
    }
    fn ecu(&self) -> std::sync::MutexGuard<'_, ProgEcu> {
        self.e.lock().unwrap()
    }
    fn power_cycle(&mut self) {
        self.t.reset(self.now);
        self.ecu().power_on();
    }
    fn reset(&mut self) {
        self.good(&[0x11, 1]);
        let wait = self.ecu().reset_time;
        self.now += wait;
    }
}

impl Ask for Bench {
    fn ask(&mut self, req: &[u8]) -> Option<Vec<u8>> {
        self.now += ms(1);
        self.t.handle(self.now, req);
        self.pending = 0;
        // a tester gives up on a module that is only ever pending
        while self.pending < 100 {
            let r = self.t.poll(self.now + ms(200))?;
            self.now = self.now.max(r.at);
            if r.data != [0x7F, req[0], 0x78] {
                return Some(r.data);
            }
            self.pending += 1;
        }
        None
    }
}

/// A whole session: the edited image written, checked, started and read back, everything else as it was.
fn whole_session(a: &mut impl Ask, e: &Shared) {
    let l = Layout::default();
    let stock = e.lock().unwrap().image.clone();
    let image = edited(6400);
    assert_eq!(e.lock().unwrap().engine_rpm(7000), 6000);
    a.unlock();
    assert!(a.program(&image));
    a.good(&[0x11, 1]);
    assert_eq!(a.ask(&[0x3E, 0]), None, "silent while it starts");
    std::thread::sleep(e.lock().unwrap().reset_time);
    assert_eq!(e.lock().unwrap().session(), Session::Default);
    assert!(!e.lock().unwrap().unlocked() && !e.lock().unwrap().in_boot_mode());
    a.refused(&at(&[0x34, 0], &l.cal), 0x7F);
    assert_eq!(&a.good(&[0x22, 0xF1, 0x88])[3..], b"BENCH-CAL-PROG01");
    assert_eq!(&a.good(&[0x22, 0xF1, 0x90])[3..], VIN.as_bytes());
    a.unlock();
    let back = a.read(&l.cal);
    assert_eq!(back, image[l.cal.clone()], "byte for byte");
    let changed: Vec<usize> = (l.cal.clone())
        .filter(|i| back[i - l.cal.start] != stock[*i])
        .collect();
    assert!(
        changed
            .iter()
            .all(|i| (l.limiter..l.limiter + 2).contains(i) || *i >= l.cal.end - 4),
        "only the limiter and the checksum differ: {changed:?}"
    );
    let e = e.lock().unwrap();
    assert_eq!(e.image[..l.cal.start], stock[..l.cal.start]);
    assert_eq!(e.image[l.cal.end..], stock[l.cal.end..]);
    assert_eq!(e.engine_rpm(7000), 6400, "the engine cuts at the new limit");
}

fn quick() -> ProgEcu {
    let mut e = ecu();
    e.reset_time = ms(300);
    e.erase_per_sector = ms(6);
    e
}

#[test]
fn a_whole_session_over_the_simulated_can_interface() {
    let (t, e) = timed(quick());
    let bus = SimBus::new(SimCar::new()).with_timed(Timed::new(TX, RX, t, 1.0));
    whole_session(&mut CanLink::connect(bus, "vcan0").unwrap(), &e);
}

#[test]
fn a_whole_session_over_the_simulated_j2534_device() {
    let (t, e) = timed(quick());
    let dev = SimPassThru::new(SimCar::new()).with_timed(Timed::new(TX, RX, t, 1.0));
    whole_session(&mut PassThruLink::connect(dev).unwrap(), &e);
}

#[test]
fn each_wrong_step_gets_its_refusal() {
    let cal = Layout::default().cal;
    let start = at(&[0x34, 0], &cal);
    let mut b = Bench::new(ecu());
    b.refused(&[0x10], 0x13);
    b.refused(&[0x10, 5], 0x12);
    b.refused(&[0x10, 3, 0], 0x13);
    b.refused(&[0x99], 0x11);
    b.refused(&[0x10, 2], 0x7E); // only from the extended session
    b.refused(&start, 0x7F);
    b.good(&[0x10, 3]);
    b.refused(&start, 0x7F);
    b.good(&[0x10, 2]);
    b.refused(&start, 0x33);
    b.refused(&at(&[0x23], &cal), 0x33);
    b.unlock();
    b.refused(&[0x36, 1, 0], 0x24);
    b.refused(&[0x37], 0x24);
    b.refused(&at(&[0x34, 0x11], &cal), 0x31); // compressed
    b.refused(&[0x34, 0, 0x55, 0, 0], 0x31); // a format of five-byte numbers
    b.refused(&start[..9], 0x13);
    b.refused(&at(&[0x34, 0], &(0x7FFF_0000..0x7FFF_0100)), 0x31);
    b.refused(&at(&[0x34, 0], &(0..0x100)), 0x31); // the boot area
    let huge = [&[0x34, 0, 0x44, 0, 0, 0x10, 0][..], &[0xFF; 4]].concat();
    b.refused(&huge, 0x70);
    assert!(!b.ecu().transferring(), "nothing was set up for it");
    b.refused(&at(&routine(ERASE), &(0x1010..0x1110)), 0x31); // not on a sector
    b.refused(&routine(0x0999), 0x31);
    b.refused(&[0x31, 3, 2, 0xE1], 0x12);
    b.refused(&at(&[0x23], &(0x1000..0x1200)), 0x14);
    b.refused(&[0x22, 0xF1, 0x99], 0x31);
    b.refused(&[0x22, 0xF1, 0x90, 0xF1], 0x13);

    // only the first sector is erased
    b.erase(&(0x1000..0x1100));
    b.good(&start);
    b.refused(&start, 0x22);
    b.refused(&at(&routine(ERASE), &cal), 0x22);
    b.refused(&[&[0x36, 1][..], &[0; 0x101]].concat(), 0x13);
    b.refused(&[0x36, 1], 0x13);
    b.refused(&[0x36, 2, 0], 0x73);
    assert_eq!(b.good(&[&[0x36, 1][..], &[0; 0x100]].concat()), [0x76, 1]);
    b.refused(&[0x36, 3, 0], 0x73);
    b.refused(&[0x36, 2, 0], 0x72); // the second sector was not erased
    b.refused(&[0x37], 0x24); // not all there yet
}

#[test]
fn security_access_takes_one_key_a_seed_and_locks_out_after_three() {
    let mut b = Bench::new(ecu());
    b.refused(&[0x27, 1], 0x7F);
    b.good(&[0x10, 3]);
    b.refused(&key(&[1, 2, 3, 4]), 0x24);
    let seed = b.good(&[0x27, 1]);
    assert_eq!(
        b.good(&[0x27, 1]),
        seed,
        "the same one while it waits for its key"
    );
    b.refused(&[0x27, 2, 0], 0x13);
    b.refused(&[0x27, 2, 0, 0, 0, 0], 0x35);
    b.refused(&key(&seed[2..]), 0x24); // the seed is spent
    assert_ne!(b.good(&[0x27, 1]), seed);
    b.refused(&[0x27, 2, 0, 0, 0, 0], 0x35);
    b.good(&[0x27, 1]);
    b.refused(&[0x27, 2, 0, 0, 0, 0], 0x36);
    b.refused(&[0x27, 1], 0x37);
    // a reset does not end the lockout
    b.reset();
    b.good(&[0x10, 3]);
    b.refused(&[0x27, 1], 0x37);
    let wait = b.ecu().lockout;
    b.now += wait;
    b.unlock();
    assert_eq!(
        b.good(&[0x27, 1]),
        [0x67, 1, 0, 0, 0, 0],
        "already unlocked"
    );
}

#[test]
fn a_repeated_counter_is_answered_again_and_written_once_or_refused() {
    let cal = Layout::default().cal;
    let mut b = Bench::open(ecu());
    b.erase(&cal);
    b.good(&at(&[0x34, 0], &(cal.start..cal.start + 4)));
    b.good(&[0x36, 1, 1, 2]);
    b.refused(&[0x36, 0, 9, 9], 0x73);
    assert_eq!(b.good(&[0x36, 1, 9, 9]), [0x76, 1]);
    b.good(&[0x36, 2, 3, 4]);
    assert_eq!(b.good(&[0x36, 2, 3, 4]), [0x76, 2], "the last block too");
    b.refused(&[0x36, 3, 5], 0x24); // everything is there
    b.good(&[0x37]);
    assert_eq!(b.ecu().image[cal.start..cal.start + 4], [1, 2, 3, 4]);
    assert_eq!(b.ecu().blocks_written(), 2);
    // a read gives the same data again
    b.good(&at(&[0x35, 0], &cal));
    assert_eq!(b.good(&[0x36, 1]), b.good(&[0x36, 1]));

    let mut e = ecu();
    e.repeat = Repeat::Refuse;
    let mut b = Bench::open(e);
    b.erase(&cal);
    b.good(&at(&[0x34, 0], &cal));
    b.good(&[0x36, 1, 1]);
    b.refused(&[0x36, 1, 1], 0x73);
}

#[test]
fn the_block_counter_goes_from_ff_to_00() {
    let mut e = ecu();
    e.max_block = 10;
    let mut b = Bench::open(e);
    assert!(b.program(&edited(6400)), "512 blocks of 8 bytes");
}

#[test]
fn silence_drops_the_session_and_a_tester_present_keeps_it() {
    let mut b = Bench::open(ecu());
    for _ in 0..3 {
        b.now += ms(4000);
        assert_eq!(b.ask(&[0x3E, 0x80]), None, "nothing said, as asked");
    }
    assert!(b.ecu().unlocked());
    b.now += ms(6000);
    b.refused(&[0x37], 0x7F);
    assert!(!b.ecu().unlocked());
    // a session change locks it again as well
    b.unlock();
    b.good(&[0x10, 2]);
    b.refused(&[0x37], 0x33);
}

#[test]
fn an_interrupted_write_or_a_wrong_checksum_comes_up_in_boot_mode() {
    let cal = Layout::default().cal;
    // interrupted after the erase
    let mut b = Bench::open(ecu());
    b.erase(&cal);
    b.reset();
    assert!(b.ecu().in_boot_mode() && b.ecu().incomplete());
    assert_eq!(b.ecu().engine_rpm(3000), 0, "no program, no engine");
    for sid in [0x22, 0x23, 0x35] {
        b.refused(&[sid, 0xF1, 0x90], 0x11);
    }
    for s in SERVICES.iter().map(|s| s.sid) {
        let known = b.ask(&[s]).unwrap() != [0x7F, s, 0x11];
        assert_eq!(known, BOOT_SERVICES.contains(&s), "{s:02X}");
    }
    // every byte there and never checked: still incomplete
    b.unlock();
    b.erase(&cal);
    b.download(cal.start, &edited(6400)[cal.clone()]).unwrap();
    b.reset();
    assert!(b.ecu().in_boot_mode());
    // an image whose own checksum is wrong passes check-memory (it is what was sent) and does not start
    let mut bad = edited(6400);
    bad[0x1500] ^= 0x10;
    b.unlock();
    assert!(b.program(&bad));
    assert!(!b.ecu().incomplete());
    b.reset();
    assert!(b.ecu().in_boot_mode());
    // a good one does
    b.unlock();
    assert!(b.program(&edited(6400)));
    b.reset();
    assert!(!b.ecu().in_boot_mode());
    assert_eq!(b.ecu().cut_rpm(), Some(6400));
}

fn go(route: Route) -> Verdict {
    Verdict::Go {
        route,
        notes: vec![],
    }
}

#[test]
fn the_protected_area_is_only_backed_up_whole_and_restored_unchanged() {
    let l = Layout::default();
    let stock = ecu().image;
    let kept = &stock[l.protected.clone()];
    let mut b = Bench::open(ecu());
    // a calibration write, and a restore of the calibration area, cannot reach it
    b.refused(&at(&[0x23], &(0x3000..0x3010)), 0x31);
    b.refused(&at(&[0x35, 0], &l.protected), 0x31);
    b.refused(&at(&[0x34, 0], &l.protected), 0x31);
    b.refused(&at(&routine(ERASE), &l.protected), 0x31);
    b.refused(&at(&[0x35, 0], &(0x1F00..0x3100)), 0x31);
    assert!(b.program(&edited(6400)) && b.program(&stock));
    assert_eq!(b.ecu().image, stock);
    // a whole backup reads it, and writes nothing more than before
    b.ecu().grant = Grant::WholeBackup;
    let backup = b.upload(&(0..stock.len()));
    assert_eq!(backup, stock);
    b.refused(&at(&routine(ERASE), &l.protected), 0x31);
    // a whole restore only on the gate's own yes
    for v in [
        go(Route::BenchRehearsal),
        Verdict::NeedsConfirmation(vec![]),
        Verdict::Refused("another vehicle's".into()),
    ] {
        assert!(Grant::whole_restore(&v, kept).is_err());
    }
    // to the ECU it came from, and to a second one of the same hardware
    let other = made_up_image("5TFICARUSBENCH002", 5500, 9);
    let second = ProgEcu::new(other, l.clone(), vec![made_up_checksum(&l)]).unwrap();
    for (e, route) in [
        (ecu(), Route::SameEcu),
        (second, Route::SamePartReplacement),
    ] {
        let mut b = Bench::open(e);
        b.ecu().grant = Grant::whole_restore(&go(route), &backup[l.protected.clone()]).unwrap();
        b.refused(&at(&routine(ERASE), &(0..0x100)), 0x31); // never the boot area
        b.erase(&l.protected);
        // changed by one bit: refused, and the ECU stays incomplete
        let mut changed = kept.to_vec();
        changed[20] ^= 1;
        let (block, a) = b.download(l.protected.start, &changed).unwrap_err();
        assert_eq!((block, a.unwrap()), (0, vec![0x7F, 0x36, 0x72]));
        // the same block, unchanged, is still taken
        b.good(&[&[0x36, 1][..], kept].concat());
        b.good(&[0x37]);
        assert!(b.program(&backup));
        b.reset();
        assert!(!b.ecu().in_boot_mode());
        assert_eq!(b.ecu().image[l.protected.clone()], *kept);
        assert_eq!(b.ecu().image[l.cal.clone()], backup[l.cal.clone()]);
    }
    assert!(!format!("{:?}", Grant::whole_restore(&go(Route::SameEcu), kept)).contains('['));
}

/// A session with `f` armed, as far as the erase.
fn erased(f: Fault) -> Bench {
    let mut b = Bench::open(ecu());
    b.erase(&Layout::default().cal);
    b.ecu().fault = Some(f);
    b
}

#[test]
fn lost_power_leaves_half_a_block_or_half_an_erase_and_boot_mode() {
    let cal = Layout::default().cal;
    let new = edited(6400);
    let mut b = erased(Fault::PowerLostAtBlock(3));
    assert_eq!(b.download(cal.start, &new[cal.clone()]), Err((3, None)));
    assert_eq!(b.ask(&[0x3E, 0]), None, "off");
    let half = cal.start + 3 * 0x100 + 0x80;
    assert_eq!(b.ecu().image[cal.start..half], new[cal.start..half]);
    assert!(b.ecu().image[half..cal.end].iter().all(|x| *x == 0xFF));

    let mut m = Bench::open(ecu());
    m.ecu().fault = Some(Fault::PowerLostMidErase);
    assert_eq!(m.ask(&at(&routine(ERASE), &cal)), None);
    assert_eq!(m.ecu().image[0x17FF], 0xFF);
    assert_eq!(m.ecu().image[0x1800..0x2000], ecu().image[0x1800..0x2000]);

    for mut b in [b, m] {
        b.power_cycle();
        assert!(b.ecu().in_boot_mode());
        b.unlock();
        assert!(b.program(&new), "a second try brings it back");
        b.reset();
        assert!(!b.ecu().in_boot_mode());
    }
}

#[test]
fn a_lost_answer_is_repeated_in_time_or_the_session_is_gone() {
    let cal = Layout::default().cal;
    let new = edited(6400);
    for late in [false, true] {
        let mut b = erased(Fault::LinkDropAfterBlock(2));
        assert_eq!(b.download(cal.start, &new[cal.clone()]), Err((2, None)));
        assert_eq!(
            b.ecu().blocks_written(),
            3,
            "written, only the answer was lost"
        );
        assert_eq!(b.ask(&[0x3E, 0]), None);
        b.ecu().link_up();
        let third = [&[0x36, 3][..], &new[0x1200..0x1300]].concat();
        if late {
            b.now += ms(6000);
            b.refused(&third, 0x7F);
        } else {
            assert_eq!(b.good(&third), [0x76, 3]);
            assert_eq!(b.ecu().blocks_written(), 3);
            b.good(&[&[0x36, 4][..], &new[0x1300..0x1400]].concat());
        }
    }
}

#[test]
fn an_erase_that_never_answers_ends_with_a_power_cycle() {
    let cal = Layout::default().cal;
    let quiet = [0x31, 0x81, routine(ERASE)[2], routine(ERASE)[3]]; // "suppress positive response"
    for (f, erase, pending) in [
        (Fault::EndlessPending, routine(ERASE), 100),
        (Fault::EndlessPending, quiet, 100),
        (Fault::SilentAfterErase, routine(ERASE), 0),
    ] {
        let mut b = Bench::open(ecu());
        b.ecu().fault = Some(f);
        assert_eq!(b.ask(&at(&erase, &cal)), None);
        assert_eq!(b.pending, pending, "{f:?}");
        assert!(b.ecu().image[cal.clone()].iter().all(|x| *x == 0xFF));
        b.power_cycle();
        assert!(b.ecu().in_boot_mode());
        b.unlock();
        assert!(b.program(&edited(6400)));
    }
}

#[test]
fn a_low_supply_writes_nothing() {
    let cal = Layout::default().cal;
    let new = edited(6400);
    let block = |n: usize| {
        let s = cal.start + n * 0x100;
        [&[0x36, n as u8 + 1][..], &new[s..s + 0x100]].concat()
    };
    for (f, code) in [
        (Fault::VoltageDip(1), 0x93),
        (Fault::ProgrammingFailure(1), 0x72),
    ] {
        let mut b = erased(f);
        b.good(&at(&[0x34, 0], &cal));
        b.good(&block(0));
        b.refused(&block(1), code);
        assert_eq!(b.ecu().image[0x1100], 0xFF);
        b.good(&block(1)); // once
    }
    let mut b = erased(Fault::SupplySag(1));
    b.good(&at(&[0x34, 0], &cal));
    b.good(&block(0));
    b.refused(&block(1), 0x93);
    b.refused(&block(1), 0x93);
    assert!(b.ecu().supply < SUPPLY_FLOOR);
    b.ecu().supply = 13.5;
    b.good(&block(1));
}

#[test]
fn a_flipped_bit_is_found_by_the_check_and_a_bad_read_by_reading_twice() {
    let cal = Layout::default().cal;
    let new = edited(6400);
    let mut b = erased(Fault::BitFlip(5));
    b.download(cal.start, &new[cal.clone()]).unwrap();
    assert!(!b.check(&new[cal.clone()]));
    assert!(b.ecu().incomplete());
    assert!(b.program(&new));

    b.ecu().fault = Some(Fault::CorruptRead(2));
    let (one, two) = (b.upload(&cal), b.upload(&cal));
    assert_ne!(one, two);
    assert_eq!(one[0x200] ^ 1, two[0x200]);
    assert_eq!(two, new[cal]);
}

#[test]
fn a_wrong_identity_and_the_bench_faults_of_a_failed_task() {
    let mut b = Bench::open(ecu());
    let id = [0x22, 0xF1, 0x87, 0xF1, 0x88];
    let right = b.good(&id);
    b.ecu().fault = Some(Fault::WrongIdentity);
    let wrong = b.good(&id);
    assert_eq!(
        (&wrong[3..19], &wrong[21..]),
        (&WRONG_ID[..], &WRONG_ID[..])
    );
    assert_eq!(b.good(&id), right, "once");

    // a bench read cut off: not running until its main flash is read again
    b.ecu().grant = Grant::WholeBackup;
    b.ecu().fault = Some(Fault::ReadCutShort(1));
    b.good(&at(&[0x35, 0], &(0..0x4000)));
    b.good(&[0x36, 1]);
    assert_eq!(b.ask(&[0x36, 2]), None);
    b.power_cycle();
    assert_eq!(b.ask(&[0x3E, 0]), None, "a power cycle is not enough");
    assert_eq!(b.ecu().cut_rpm(), None);
    assert!(b.ecu().act(Act::ReleaseBoot).is_err());
    b.ecu().act(Act::ReadMainFlash).unwrap();
    assert_eq!(b.good(&id), right);

    // an EEPROM task: it runs as another calibration until the main flash is read again
    b.ecu().bench_fault(crate::simecu::Fault::EepromTask);
    let a = b.good(&id);
    assert_eq!((&a[3..19], &a[21..]), (&right[3..19], &WRONG_ID[..]));
    b.ecu().act(Act::ReadMainFlash).unwrap();
    assert_eq!(b.good(&id), right);

    // BOOT left asserted: silent until it is released
    b.ecu().bench_fault(crate::simecu::Fault::BootAsserted);
    assert_eq!(b.ask(&id), None);
    b.ecu().act(Act::ReleaseBoot).unwrap();
    assert_eq!(b.good(&id), right);
}

#[test]
fn my_own_image_and_checksum_file_go_through_the_same_session() {
    let dir = TestDir::new("progecu");
    // another layout, another checksum: 32 KiB, a 16-bit sum
    let layout = Layout {
        boot: 0..0x2000,
        cal: 0x4000..0x6000,
        protected: 0x7000..0x7200,
        sector: 0x200,
        part: 0x4000,
        cal_id: 0x4010,
        vin: 0x7000,
        limiter: 0x4100,
    };
    let text = "[[checksum]]\nname = \"cal\"\nalgorithm = \"sum16-be\"\nranges = [\"0x4000-0x5FFD\"]\nstore = \"0x5FFE\"\n";
    let (image, sums) = (dir.join("mine.img"), dir.join("mine.checksums.toml"));
    let mut mine: Vec<u8> = (0..0x8000u32).map(|i| (i * 7) as u8).collect();
    mine[0x4100..0x4102].copy_from_slice(&6500u16.to_be_bytes());
    let specs = checksum::parse(text, mine.len()).unwrap();
    reseal(&mut mine, &specs);
    std::fs::write(&image, &mine).unwrap();
    std::fs::write(&sums, text).unwrap();

    let mut b = Bench::open(ProgEcu::load(&image, &sums, layout.clone()).unwrap());
    assert_eq!(b.ecu().cut_rpm(), Some(6500));
    let mut new = mine.clone();
    new[0x4100..0x4102].copy_from_slice(&6700u16.to_be_bytes());
    reseal(&mut new, &specs);
    let cal = layout.cal.clone();
    b.erase(&cal);
    b.download(cal.start, &new[cal.clone()]).unwrap();
    assert!(b.check(&new[cal.clone()]));
    b.reset();
    assert_eq!(b.ecu().cut_rpm(), Some(6700));
    b.unlock();
    assert_eq!(b.read(&cal), new[cal]);
    assert_eq!(std::fs::read(&image).unwrap(), mine, "my file is only read");

    // refused: a missing file, a folder, no checksum described, a layout past the end
    assert!(ProgEcu::load(&dir.join("none"), &sums, layout.clone()).is_err());
    assert!(ProgEcu::load(&dir.join(""), &sums, layout.clone()).is_err());
    std::fs::write(&sums, "").unwrap();
    assert!(ProgEcu::load(&image, &sums, layout.clone()).is_err());
    let past = Layout {
        protected: 0x7F00..0x9000,
        ..layout
    };
    assert!(ProgEcu::new(mine, past, vec![]).is_err());
}
