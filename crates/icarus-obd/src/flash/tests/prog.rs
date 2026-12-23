//! ICA-267: a calibration write, a rollback and a recovery on the fuller simulated ECU (`progecu::ProgEcu`), with each of
//! its faults at every kind of request it acts on, and with both readings of what an ECU does with a repeated block counter. Whatever
//! happens, the end is an ECU that runs on an image read back whole: the new one, or the stock one.

use super::*;
use crate::progecu::{self, Fault as F, Grant, Repeat};
use crate::simecu::Act;

const PROG_PART: &str = "BENCH-PART-00001";
const BENCH: &str = "spare-9";

/// The requests a fault can act on.
type On = fn(&[u8]) -> bool;
const ERASE: On = |r| r.starts_with(progecu::MODULE.erase);
const WRITTEN: On = |r| r[0] == 0x36 && r.len() > 2;
const READ: On = |r| r[0] == 0x36 && r.len() == 2;
const PART_READ: On = |r| r == [0x22, 0xF1, 0x87];

/// Each fault, meant for the next block, erase or identity.
const FAULTS: [(&str, On, ArmFault); 12] = [
    ("power lost at a block", WRITTEN, |e| {
        F::PowerLostAtBlock(e.blocks_written())
    }),
    ("power lost in an erase", ERASE, |_| F::PowerLostMidErase),
    ("cable out after a block", WRITTEN, |e| {
        F::LinkDropAfterBlock(e.blocks_written())
    }),
    ("an erase that never ends", ERASE, |_| F::EndlessPending),
    ("silent after an erase", ERASE, |_| F::SilentAfterErase),
    ("a dip in the supply", WRITTEN, |e| {
        F::VoltageDip(e.blocks_written())
    }),
    ("a supply that sags", WRITTEN, |e| {
        F::SupplySag(e.blocks_written())
    }),
    ("another identity", PART_READ, |_| F::WrongIdentity),
    ("a bit stored wrong", WRITTEN, |e| {
        F::BitFlip(e.blocks_written())
    }),
    ("a bit read wrong", READ, |e| {
        F::CorruptRead(e.blocks_read())
    }),
    ("a block refused", WRITTEN, |e| {
        F::ProgrammingFailure(e.blocks_written())
    }),
    ("a read cut short", READ, |e| {
        F::ReadCutShort(e.blocks_read())
    }),
];

struct Px {
    v: Vault,
    tuned: Vec<u8>,
    link: ProgLink,
    s: Session,
}

fn px(repeat: Repeat) -> Px {
    let l = progecu::Layout::default();
    let specs = [progecu::made_up_checksum(&l)];
    let main = progecu::made_up_image(DONOR, 5800, 1);
    let mut tuned = main.clone();
    tuned[l.limiter..l.limiter + 2].copy_from_slice(&6200u16.to_be_bytes());
    progecu::reseal(&mut tuned, &specs);
    let text = |b: &[u8]| Some(String::from_utf8_lossy(b).to_string());
    let identity = Identity {
        part_number: Some(PROG_PART.into()),
        main_calibration_id: Some("BENCH-CAL-PROG01".into()),
        main_cvn: Some(hex(progecu::crc32(&main[l.cal.clone()]).to_be_bytes())),
        sub_calibration_id: text(progecu::SUB_CAL_ID),
        sub_cvn: Some(hex(progecu::SUB_CVN)),
        vin: Some(DONOR.into()),
        mcu_marking: text(progecu::MCU),
        bench_label: Some(BENCH.into()),
        ..Identity::default()
    };
    let eeprom = main[l.protected.clone()].to_vec();
    let mut ecu = ProgEcu::new(main.clone(), l, specs.to_vec()).unwrap();
    // the flow reads the whole flash; the ECU still takes writes to the calibration area only
    ecu.grant = Grant::WholeBackup;
    ecu.repeat = repeat;
    let mut s = Session::new(
        sim_base(DONOR, PROG_PART),
        BENCH,
        Box::new(|| Reading::Got(13.5)),
    );
    s.way_back_tested = true;
    s.module = &progecu::MODULE;
    Px {
        v: vault_with(BENCH, identity, main, eeprom),
        tuned,
        link: ProgLink::new(ecu, profile()),
        s,
    }
}

impl Px {
    fn write(&mut self) -> Result<Outcome, FlashError> {
        let cal = &self.tuned[progecu::MODULE.cal.clone()];
        calibration_write(&mut self.link, &mut self.s, &self.v.backup, cal)
    }

    fn recover(&mut self) -> Result<Outcome, FlashError> {
        let a = Answers {
            boot_identity: true,
            ..Answers::default()
        };
        recover(
            &mut self.link,
            &mut self.s,
            &self.v.backup,
            &RestoreContext::default(),
            &a,
            Some(BENCH),
        )
    }

    fn answers(&mut self) -> bool {
        self.link.reconnect().unwrap();
        self.link.send(&[0x3E, 0x00]).unwrap();
        let r = self.link.recv(Duration::from_secs(1)).unwrap();
        r == Some(vec![0x7E, 0x00])
    }

    /// What I would do at the bench: the cable back in and the supply right, the flash read again after a read that was cut
    /// short, and the power cycled only when the ECU still says nothing.
    fn put_right(&mut self) {
        {
            let mut e = self.link.ecu();
            e.link_up();
            e.supply = 13.5;
        }
        if !self.answers() {
            let _ = self.link.ecu().act(Act::ReadMainFlash);
        }
        if !self.answers() {
            self.link.ecu().power_on();
        }
        assert!(self.answers(), "the ECU is there again");
    }

    fn erased(&self) -> bool {
        let erase = progecu::MODULE.erase;
        self.link.sent.iter().any(|r| r.starts_with(erase))
    }

    /// The end of a flow, put right by hand where it ended in an error: the ECU runs, on `tuned` where the flow said it was
    /// written and on the stock image in every other case.
    fn settle(&mut self, out: Result<Outcome, FlashError>, case: &str) {
        let written = matches!(out, Ok(Outcome::Written { .. }));
        if out.is_err() {
            self.put_right();
            let (mut end, erased) = (Err(FlashError::Refused(String::new())), self.erased());
            for _ in 0..3 {
                end = self.recover();
                if end.is_ok() {
                    break;
                }
                self.put_right();
            }
            let want = if erased {
                Outcome::Recovered
            } else {
                Outcome::NothingToRecover
            };
            assert_eq!(end, Ok(want), "{case}: after {out:?}\n{:#?}", self.s.log);
        }
        let e = self.link.ecu();
        let want = if written { &self.tuned } else { &self.v.main };
        assert!(
            e.image == *want,
            "{case}: {out:?}, the image is not the one it should be"
        );
        assert!(!e.in_boot_mode() && !e.incomplete(), "{case}: {out:?}");
        drop(e);
        // no block goes out twice: each transfer's counters go up by one
        let mut last: Option<u8> = None;
        for r in &self.link.sent {
            match r[0] {
                0x34 | 0x35 => last = Some(0),
                0x36 => {
                    assert_eq!(Some(r[1]), last.map(|c| c.wrapping_add(1)), "{case}");
                    last = Some(r[1]);
                }
                _ => {}
            }
        }
    }
}

/// The requests to arm a fault at: the first, the middle and the last of every run of those it acts on. (Armed any earlier
/// it would wait for the same one.)
fn steps(sent: &[Vec<u8>], from: usize, on: On) -> Vec<usize> {
    let mut v = Vec::new();
    let mut i = from;
    while i < sent.len() {
        let n = sent[i..].iter().take_while(|r| on(r)).count();
        if n > 0 {
            v.extend([i, i + n / 2, i + n - 1]);
        }
        i += n.max(1);
    }
    v.dedup();
    v
}

/// `begin` sets a flow up, `flow` runs it: once without a second fault, then with each fault at each step.
fn rehearse(
    begin: impl Fn(Repeat) -> Px,
    flow: impl Fn(&mut Px) -> Result<Outcome, FlashError>,
    clean: fn(&Outcome) -> bool,
) {
    for repeat in [Repeat::AnswerAgain, Repeat::Refuse] {
        let mut p = begin(repeat);
        let from = p.link.sent.len();
        let out = flow(&mut p);
        assert!(out.as_ref().is_ok_and(clean), "{out:?}\n{:#?}", p.s.log);
        p.settle(out, "no fault");
        for (name, on, fault) in FAULTS {
            let mut hit = 0;
            for at in steps(&p.link.sent, from, on) {
                let mut q = begin(repeat);
                q.link.arm = Some((at, fault));
                let out = flow(&mut q);
                assert!(q.link.arm.is_none(), "{name}: never armed");
                hit += usize::from(!out.as_ref().is_ok_and(clean));
                q.settle(out, &format!("{name} at request {at} ({repeat:?})"));
            }
            assert!(hit > 0, "{name}: never changed the flow");
        }
    }
}

#[test]
fn a_calibration_write_ends_well_under_every_fault() {
    rehearse(px, Px::write, |o| matches!(o, Outcome::Written { .. }));
}

/// The rollback of a write whose first block was stored wrong.
#[test]
fn a_rollback_ends_well_under_every_fault() {
    let begin = |repeat| {
        let p = px(repeat);
        p.link.ecu().fault = Some(F::BitFlip(0));
        p
    };
    rehearse(begin, Px::write, |o| {
        matches!(o, Outcome::RolledBack { .. })
    });
}

/// The recovery after the power went in the middle of a write.
#[test]
fn a_recovery_ends_well_under_every_fault() {
    let begin = |repeat| {
        let mut p = px(repeat);
        p.link.ecu().fault = Some(F::PowerLostAtBlock(5));
        let e = p.write().unwrap_err();
        assert_eq!(e, FlashError::TimedOut { service: 0x36 });
        p.put_right();
        assert!(p.link.ecu().in_boot_mode());
        p
    };
    rehearse(begin, Px::recover, |o| *o == Outcome::Recovered);
}

/// A cable that comes out leaves an ECU that goes on running, and reporting its identity, with half a calibration in it.
#[test]
fn an_ecu_that_still_runs_after_a_cut_write_is_not_called_fine() {
    let mut p = px(Repeat::AnswerAgain);
    p.link.ecu().fault = Some(F::LinkDropAfterBlock(5));
    p.write().unwrap_err();
    p.put_right();
    assert!(!p.link.ecu().in_boot_mode() && p.link.ecu().incomplete());
    assert_eq!(p.recover(), Ok(Outcome::Recovered));
    assert_eq!(p.recover(), Ok(Outcome::NothingToRecover));
}

/// A refused block leaves its transfer open, and an ECU erases nothing then: the rollback opens a new session first.
#[test]
fn a_refused_block_is_rolled_back_at_once() {
    for fault in [F::ProgrammingFailure(3), F::VoltageDip(3)] {
        let mut p = px(Repeat::AnswerAgain);
        p.link.ecu().fault = Some(fault);
        let out = p.write();
        assert!(matches!(out, Ok(Outcome::RolledBack { .. })), "{out:?}");
        assert!(p.link.ecu().image == p.v.main);
    }
}

/// The module's own check says "failed" in a positive answer: that is no pass.
#[test]
fn a_failed_memory_check_is_not_taken_for_a_pass() {
    let mut p = px(Repeat::AnswerAgain);
    p.link.ecu().fault = Some(F::BitFlip(3));
    let out = p.write();
    assert!(matches!(out, Ok(Outcome::RolledBack { .. })), "{out:?}");
    assert!(p
        .s
        .log
        .iter()
        .any(|l| l.contains("step=validate result=FAILED")));
}

/// A whole restore has not been rehearsed on it, and is refused before anything is erased.
#[test]
fn a_whole_restore_of_the_programming_ecu_is_refused() {
    let mut p = px(Repeat::AnswerAgain);
    let image = Image::from_vault(&p.v.backup).unwrap();
    let w = refused(restore(
        &mut p.link,
        &mut p.s,
        &p.v.backup,
        &image,
        Some(BENCH),
        &RestoreContext::default(),
        &Answers::default(),
    ));
    assert!(w.contains("outside what a whole restore may touch"), "{w}");
    assert!(!p.erased());
}
