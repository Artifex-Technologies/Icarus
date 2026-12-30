//! The whole read against the simulated bench ECM, over each kind of link; the refusals, losses and the battery.

use super::*;
use crate::canlink::{CanLink, SimBus};
use crate::elm::Elm;
use crate::link::Reach;
use crate::passthru::{PassThruLink, SimPassThru};
use crate::sim::SimCar;
use crate::simecu::{flash_byte, Bench, Memory, ReadFault, Supply};
use crate::TestDir;

const SIZE: u32 = 40_000;

fn bench(fault: ReadFault) -> Bench {
    Bench {
        obdlink: true,
        memory: Some(Memory { size: SIZE, fault }),
        ..Bench::default()
    }
}

fn elm(b: Bench) -> Elm {
    Elm::connect(Box::new(SimCar::bench(b))).unwrap()
}

fn plan(module: Module) -> Plan {
    Plan::new(module, SIZE).unwrap()
}

fn no_nap(_: Duration) {}

fn run(link: &mut dyn Link, module: Module) -> Result<Got, String> {
    read(link, &plan(module), no_nap, &mut || false, &mut |_| {})
}

fn flash(main: bool) -> Vec<u8> {
    (0..SIZE).map(|o| flash_byte(main, o)).collect()
}

/// A link that keeps every request to a module, and gives the battery from a list (the last one again and again), the
/// link's own when the list is empty. It says it is the simulated vehicle: `CanLink` does not say so of `SimBus`.
struct Watched {
    inner: Box<dyn Link>,
    sent: Vec<Vec<u8>>,
    volts: Vec<f64>,
    real: bool,
}

impl Watched {
    fn over(inner: Box<dyn Link>, volts: Vec<f64>) -> Watched {
        Watched {
            inner,
            sent: vec![],
            volts,
            real: false,
        }
    }
    fn new(b: Bench) -> Watched {
        Watched::over(Box::new(elm(b)), vec![13.5])
    }
    fn reads(&self) -> usize {
        self.sent.iter().filter(|r| r[0] == 0x23).count()
    }
}

impl Link for Watched {
    fn request(&mut self, data: &[u8]) -> Result<Vec<crate::elm::Answer>, ObdError> {
        self.inner.request(data)
    }
    fn request_to(
        &mut self,
        tx: u32,
        rx: u32,
        data: &[u8],
    ) -> Result<Vec<crate::elm::Answer>, ObdError> {
        self.sent.push(data.to_vec());
        self.inner.request_to(tx, rx, data)
    }
    fn protocol(&self) -> crate::elm::Protocol {
        self.inner.protocol()
    }
    fn adapter(&self) -> String {
        self.inner.adapter()
    }
    fn voltage(&mut self) -> Option<f64> {
        if self.volts.len() > 1 {
            Some(self.volts.remove(0))
        } else {
            self.volts.first().copied().or_else(|| self.inner.voltage())
        }
    }
    fn stand_in(&self) -> Option<StandIn> {
        (!self.real).then_some(StandIn::Sim)
    }
    fn reach(&self) -> Reach {
        self.inner.reach()
    }
}

/// An OBDLink, a J2534 device and SocketCAN each read both CPUs' flash whole and the same twice.
#[test]
fn a_whole_flash_is_read_twice_over_every_kind_of_link() {
    let car = || SimCar::bench(bench(ReadFault::None));
    let links: Vec<(&str, Box<dyn Link>)> = vec![
        ("OBDLink", Box::new(elm(bench(ReadFault::None)))),
        (
            "J2534",
            Box::new(PassThruLink::connect(SimPassThru::new(car())).unwrap()),
        ),
        (
            "SocketCAN",
            Box::new(CanLink::connect(SimBus::new(car()), "vcan0").unwrap()),
        ),
    ];
    for (name, l) in links {
        let mut l = Watched::over(l, vec![]);
        for (module, main) in [(Module::Engine, true), (Module::Transmission, false)] {
            let got = run(&mut l, module).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(got.image.iter().all(|i| *i == flash(main)), "{name}");
            assert_eq!(got.asked_again, 0, "{name}");
            assert_eq!(
                got.identity.main_calibration_id.as_deref(),
                Some(crate::simecu::MAIN.id),
                "{name}"
            );
        }
    }
}

/// A plain ELM327 sends one frame, and this request needs two: said, with nothing read.
#[test]
fn a_plain_elm327_cannot_send_the_request_and_says_so() {
    let mut e = elm(Bench {
        obdlink: false,
        ..bench(ReadFault::None)
    });
    let why = run(&mut e, Module::Engine).unwrap_err();
    assert!(why.contains("STN chip"), "{why}");
}

/// The session first, then reads inside the image alone, and 10 01 last.
#[test]
fn only_the_session_and_reads_inside_the_image_go_out() {
    let mut l = Watched::new(bench(ReadFault::None));
    run(&mut l, Module::Engine).unwrap();
    assert_eq!(l.sent.first().unwrap(), &[0x10, 0x03]);
    assert_eq!(l.sent.last().unwrap(), &[0x10, 0x01]);
    let blocks: usize = BLOCKS.iter().map(|b| (SIZE as usize).div_ceil(*b)).sum();
    assert_eq!(l.reads(), blocks);
    assert_eq!(l.sent.len(), blocks + 2);
    let p = plan(Module::Engine);
    assert!(l.sent.iter().all(|r| p.check(r).is_ok()));
    let end = SIZE.to_be_bytes();
    for bad in [
        &[0x10, 0x02][..],
        &[0x27, 0x01],
        &[0x3E, 0x80],
        &[0x23, 0x15, 0x02, 0, 0, 0, 0, 16],
        &[0x23, 0x14, 0x01, 0, 0, 0, 16],
        &[0x23, 0x15, 0x01, 0, 0, 0, 0, 0],
        &[0x23, 0x15, 0x01, 0, 0, 0, 0, 251],
        &[0x23, 0x15, 0x01, end[0], end[1], end[2], end[3], 1],
        &[0x23, 0x15, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 250],
        &[0x3D, 0x15, 0x01, 0, 0, 0, 0, 1],
        &[0x35, 0x00, 0x44],
        &[0x2E, 0xF1, 0x90],
        &[0x11, 0x01],
        &[],
    ] {
        assert!(p.check(bad).is_err(), "{bad:02X?}");
    }
    assert!(Plan::new(Module::Engine, 0).is_err() && Plan::new(Module::Engine, u32::MAX).is_err());
}

/// A link to anything but the simulated vehicle gets nothing at all.
#[test]
fn a_real_link_is_refused_before_anything_is_sent() {
    let mut l = Watched::new(bench(ReadFault::None));
    l.real = true;
    let why = run(&mut l, Module::Engine).unwrap_err();
    assert!(why.contains("simulated"), "{why}");
    assert!(l.sent.is_empty());
}

#[test]
fn a_refusal_a_lost_answer_and_a_low_battery_each_stop_it_in_10_01() {
    let mut refused = Watched::new(bench(ReadFault::Refused(12_345)));
    let mut lost = Watched::new(bench(ReadFault::Lost(12_345, 99)));
    let mut low = Watched::new(bench(ReadFault::None));
    low.volts = vec![13.5, 13.4, 13.3, 11.9];
    for (l, says) in [
        (&mut refused, "7F 23 31"),
        (&mut lost, "was lost 3 times"),
        (&mut low, "11.90 V"),
    ] {
        let why = run(l, Module::Engine).unwrap_err();
        assert!(why.contains(says), "{why}");
        assert!(l.reads() > 40 && l.reads() < 200, "{says}: {}", l.reads());
        assert_eq!(l.sent.last().unwrap(), &[0x10, 0x01], "{says}");
    }
    // the battery already low: no session is opened
    let mut l = Watched::new(bench(ReadFault::None));
    l.volts = vec![12.1];
    assert!(run(&mut l, Module::Engine)
        .unwrap_err()
        .starts_with("not started"));
    assert!(l.sent.is_empty());
    // the simulated supply itself, sagging
    let mut e = elm(Bench {
        supply: Supply::Sagging,
        ..bench(ReadFault::None)
    });
    assert!(run(&mut e, Module::Engine).unwrap_err().contains("battery"));
}

/// An answer lost once is asked again after a tester present, and the image is still right.
#[test]
fn a_block_lost_once_is_asked_again() {
    let mut l = Watched::new(bench(ReadFault::Lost(12_345, 1)));
    let got = run(&mut l, Module::Engine).unwrap();
    assert_eq!(got.asked_again, 1);
    assert_eq!(got.image[0], flash(true));
    let at = l.sent.iter().position(|r| r == &[0x3E, 0x00]).unwrap();
    assert_eq!(l.sent[at - 1], l.sent[at + 1]);
}

#[test]
fn reads_that_differ_or_say_nothing_are_not_given_back() {
    let why = run(&mut elm(bench(ReadFault::Changes(999))), Module::Engine).unwrap_err();
    assert!(
        why.contains("differ in 1 byte(s), the first at offset 3E7"),
        "{why}"
    );
    let why = run(&mut elm(bench(ReadFault::Blank)), Module::Engine).unwrap_err();
    assert!(why.contains("every byte reads FF"), "{why}");
}

#[test]
fn a_stop_ends_in_10_01() {
    let mut l = Watched::new(bench(ReadFault::None));
    let mut n = 0;
    let why = read(
        &mut l,
        &plan(Module::Engine),
        no_nap,
        &mut || {
            n += 1;
            n > 5
        },
        &mut |_| {},
    )
    .unwrap_err();
    assert!(why.contains("stopped"), "{why}");
    assert_eq!(l.reads(), 5);
    assert_eq!(l.sent.last().unwrap(), &[0x10, 0x01]);
}

/// A running engine: not started.
#[test]
fn a_running_engine_stops_it_before_the_session() {
    let mut e = Elm::connect(Box::new(SimCar::new())).unwrap();
    let why = run(&mut e, Module::Engine).unwrap_err();
    assert!(why.contains("the engine is running"), "{why}");
}

/// Both reads are kept as one verified backup, in the folder named; never in my own vault.
#[test]
fn both_reads_are_kept_as_a_verified_backup() {
    let dir = TestDir::new("memread");
    let got = run(&mut elm(bench(ReadFault::None)), Module::Engine).unwrap();
    let p = plan(Module::Engine);
    let lib = dir.join("vault");
    let st = keep(&lib, "spare", &p, &got).unwrap();
    assert!(st.verified && st.warnings.is_empty(), "{st:?}");
    let b = crate::backup::load_in(&lib, "spare").unwrap();
    assert_eq!(b.bytes_of(Part::Main).unwrap(), flash(true));
    let names: Vec<_> = std::fs::read_dir(&lib)
        .unwrap()
        .map(|f| f.unwrap().file_name())
        .collect();
    assert_eq!(names, ["spare"], "nothing else is left there");
    assert!(keep(&crate::backup::library(), "spare", &p, &got).is_err());
    assert!(keep(&crate::backup::library().join("x"), "spare", &p, &got).is_err());
}

/// ICA-164: the same with my vault reached through a link: a folder in it that is not made yet was taken for one
/// elsewhere (found on Windows, whose real paths are always written another way).
#[cfg(unix)]
#[test]
fn a_link_does_not_lead_into_my_own_vault() {
    let dir = TestDir::new("memread-link");
    let own = crate::backup::library();
    std::fs::create_dir_all(&own).unwrap();
    let link = dir.join("link");
    std::os::unix::fs::symlink(&own, &link).unwrap();
    let got = run(&mut elm(bench(ReadFault::None)), Module::Engine).unwrap();
    let p = plan(Module::Engine);
    for at in [
        link.clone(),
        link.join("x"),
        link.join("x/y"),
        dir.join("no/../link/x"),
    ] {
        let why = keep(&at, "spare", &p, &got).unwrap_err();
        assert!(why.contains("vault of real backups"), "{at:?}: {why}");
        assert!(!own.join("x").exists());
    }
}
