//! ICA-157 and ICA-152 end to end, on the simulated bench ECU: the never-brick rules, the restore gate, the outside tool's
//! before-and-after check and the timing of the loop. Everything is made up: the VINs (an I in each, which no real VIN has),
//! the label numbers, the calibration IDs.

use super::*;
use crate::backup::{import_in, load_in, Identity, Import};
use crate::TestDir;
use std::cell::RefCell;
use std::rc::Rc;

const DONOR: &str = "5TFICARUSBENCH001";
const OTHER_VIN: &str = "5TFICARUSBENCH002";
const PART: &str = "89661-0SIM1";
const MCU: &str = "SIMMCU-A";

fn profile() -> Profile {
    Profile::with_times(
        Duration::from_millis(20),
        Duration::from_millis(50),
        Duration::from_secs(5),
    )
}

fn stock_cal() -> Vec<u8> {
    sim_cal(
        PART,
        "BENCH-CAL-MAIN01",
        [0xBE, 0x4C, 0, 1],
        "BENCH-CAL-SUB01",
        [0xBE, 0x4C, 0, 2],
        3,
    )
}

fn tuned_cal() -> Vec<u8> {
    made_from(
        sim_cal(
            PART,
            "BENCH-CAL-TUNE01",
            [0xBE, 0x4C, 0, 9],
            "BENCH-CAL-SUB01",
            [0xBE, 0x4C, 0, 2],
            5,
        ),
        "BENCH-CAL-MAIN01",
    )
}

fn hex(b: [u8; 4]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect()
}

/// A vault with one verified whole backup (two reads each of the main flash and the EEPROM), as ICA-156 keeps them.
struct Vault {
    _dir: TestDir,
    backup: Backup,
    main: Vec<u8>,
    eeprom: Vec<u8>,
}

fn vault(label: &str, bench: Option<&str>, vin: &str, part: &str, mcu: &str) -> Vault {
    let dir = TestDir::new("flash");
    let main = sim_main(&stock_cal(), 1);
    let eeprom = sim_eeprom(vin, 7);
    let mut parts = Vec::new();
    for (i, (p, bytes)) in [
        (Part::Main, &main),
        (Part::Main, &main),
        (Part::Eeprom, &eeprom),
        (Part::Eeprom, &eeprom),
    ]
    .into_iter()
    .enumerate()
    {
        let f = dir.join(format!("dump{i}.bin"));
        std::fs::write(&f, bytes).unwrap();
        parts.push((p, f));
    }
    let lib = dir.join("vault");
    let st = import_in(
        &lib,
        &Import {
            label: label.into(),
            tool: "fixture-tool".into(),
            tool_version: None,
            parts,
            identity: Identity {
                part_number: Some(part.into()),
                main_calibration_id: Some("BENCH-CAL-MAIN01".into()),
                main_cvn: Some(hex([0xBE, 0x4C, 0, 1])),
                sub_calibration_id: Some("BENCH-CAL-SUB01".into()),
                sub_cvn: Some(hex([0xBE, 0x4C, 0, 2])),
                vin: Some(vin.into()),
                mcu_marking: Some(mcu.into()),
                bench_label: bench.map(str::to_string),
                ..Identity::default()
            },
        },
    )
    .unwrap();
    assert!(st.verified, "{st:?}");
    Vault {
        backup: load_in(&lib, label).unwrap(),
        _dir: dir,
        main,
        eeprom,
    }
}

fn ecu_of(v: &Vault) -> FlashEcu {
    FlashEcu::new(v.main.clone(), v.eeprom.clone(), PART, MCU)
}

fn session(who: &str) -> Session {
    let mut s = Session::new(sim_base(DONOR, PART), who, Box::new(|| Reading::Got(13.5)));
    s.way_back_tested = true;
    s
}

struct Fx {
    v: Vault,
    link: SimLink,
    s: Session,
}

fn fx() -> Fx {
    let v = vault("spare-1", Some("spare-1"), DONOR, PART, MCU);
    let link = SimLink::new(ecu_of(&v), profile());
    Fx {
        v,
        link,
        s: session("spare-1"),
    }
}

fn nothing_written(f: &Fx) -> bool {
    f.link.ecu().touched.is_empty()
}

fn refused(r: Result<Outcome, FlashError>) -> String {
    match r {
        Err(FlashError::Refused(w)) => w,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

// ---- refusals first ----------------------------------------------------------------------------------------------

#[test]
fn the_write_path_refuses_every_real_adapter_type_and_a_non_simulated_target() {
    for spec in ["sim", "sim:bench", "sim:j2534"] {
        assert!(
            allowed_target(&Target::parse(spec).unwrap()).is_ok(),
            "{spec}"
        );
    }
    let real = [
        Target::Serial {
            path: "/dev/ttyUSB0".into(),
            baud: 115_200,
        },
        Target::Tcp("127.0.0.1:35000".into()),
        Target::Can("can0".into()),
        Target::Slcan {
            path: "/dev/ttyACM0".into(),
            baud: 115_200,
            bitrate: 500_000,
        },
        Target::Replay("/nowhere/capture.json".into()),
        Target::SimReplay("/nowhere/drive.csv".into()),
        Target::parse("openport").unwrap(),
        Target::parse("mongoose:/dev/ttyACM0").unwrap(),
        Target::parse("doip:127.0.0.1").unwrap(),
    ];
    for t in real {
        assert!(allowed_target(&t).is_err(), "{t:?}");
    }
    assert!(allowed_family("SIM").is_ok());
    for fam in ["", "sim", "2GR-FKS", "89661-04K50", "TOYOTA"] {
        assert!(allowed_family(fam).is_err(), "{fam:?}");
    }
}

#[test]
fn a_link_that_could_be_real_is_refused_before_any_frame() {
    let mut f = fx();
    f.link.pretend(LinkKind::Real);
    let new = tuned_cal();
    refuse_all(&mut f, &new);
    assert!(f.link.sent.is_empty(), "no frame was sent");
    assert!(f.s.log.iter().all(|l| l.contains("refused")));
}

fn refuse_all(f: &mut Fx, new: &[u8]) {
    let image = Image::from_vault(&f.v.backup).unwrap();
    let ctx = RestoreContext::default();
    assert!(
        refused(calibration_write(&mut f.link, &mut f.s, &f.v.backup, new)).contains("simulator")
    );
    assert!(refused(restore(
        &mut f.link,
        &mut f.s,
        &f.v.backup,
        &image,
        Some("spare-1"),
        &ctx,
        &Answers::default()
    ))
    .contains("simulator"));
    assert!(refused(recover(
        &mut f.link,
        &mut f.s,
        &f.v.backup,
        &ctx,
        &Answers::default(),
        Some("spare-1")
    ))
    .contains("simulator"));
}

#[test]
fn a_real_family_string_is_refused() {
    let mut f = fx();
    f.s.base.bench.family = "2GR-FKS".into();
    let w = refused(calibration_write(
        &mut f.link,
        &mut f.s,
        &f.v.backup,
        &tuned_cal(),
    ));
    assert!(w.contains("ICA-22"), "{w}");
    assert!(f.link.sent.is_empty());
}

#[test]
fn the_session_floor_refuses_a_write_before_a_frame() {
    let mut f = fx();
    crate::lock::hold_session_read_only();
    let w = refused(calibration_write(
        &mut f.link,
        &mut f.s,
        &f.v.backup,
        &tuned_cal(),
    ));
    assert!(w.to_lowercase().contains("read-only"), "{w}");
    assert!(f.link.sent.is_empty());
}

// ---- the ten rules ----------------------------------------------------------------------------------------------

/// A calibration write that goes right: read back equal, new identity, logged.
#[test]
fn a_calibration_write_reads_back_equal_and_is_logged_without_a_vin() {
    let mut f = fx();
    let out = calibration_write(&mut f.link, &mut f.s, &f.v.backup, &tuned_cal()).unwrap();
    let Outcome::Written { main_sha } = out else {
        panic!("{out:?}")
    };
    let mut want = f.v.main.clone();
    want[CAL.clone()].copy_from_slice(&tuned_cal());
    assert_eq!(main_sha, sha256_hex(&want));
    assert_eq!(f.link.ecu().main, want);
    let id = f.link.ecu().identity().unwrap();
    assert_eq!(
        (id.main_cal_id.as_str(), id.main_cvn.as_str()),
        ("BENCH-CAL-TUNE01", "BE4C0009")
    );
    // rule 9: each step is in the log; no VIN is
    for step in [
        "step=session",
        "step=double-read",
        "step=preflight",
        "step=erase",
        "step=write",
        "step=validate",
        "step=readback",
        "result=ok",
    ] {
        assert!(
            f.s.log.iter().any(|l| l.contains(step)),
            "{step}: {:?}",
            f.s.log
        );
    }
    assert!(f
        .s
        .log
        .iter()
        .all(|l| l.starts_with("flash-write ecu=spare-1") && !l.contains(DONOR)));
}

/// Rule 1: a mismatched double read stops before any erase.
#[test]
fn a_mismatched_double_read_stops_before_any_erase() {
    let mut f = fx();
    f.link.ecu().read_noise = Some(1);
    let w = refused(calibration_write(
        &mut f.link,
        &mut f.s,
        &f.v.backup,
        &tuned_cal(),
    ));
    assert!(w.contains("do not match"), "{w}");
    assert!(nothing_written(&f));
    assert!(
        !f.link.sent.iter().any(|r| r[0] == 0x31 || r[0] == 0x34),
        "no erase or download was asked"
    );
}

/// Rule 1 again: the backup has to be the ECU's own, and verified.
#[test]
fn a_backup_that_is_not_the_ecus_flash_stops_the_write() {
    let mut f = fx();
    f.link.ecu().main[2000] ^= 0x10;
    f.link.ecu().main[CAL.start + 5] ^= 0x01; // the calibration changed since the backup (and the checksum with it)
    let w = refused(calibration_write(
        &mut f.link,
        &mut f.s,
        &f.v.backup,
        &tuned_cal(),
    ));
    assert!(w.contains("backup"), "{w}");
    assert!(nothing_written(&f));
}

/// Rule 2: only an image made for this module.
#[test]
fn an_image_for_another_part_is_refused() {
    let mut f = fx();
    let other = sim_cal(
        "89661-0OTHR",
        "BENCH-CAL-MAIN01",
        [0xBE, 0x4C, 0, 1],
        "BENCH-CAL-SUB01",
        [0xBE, 0x4C, 0, 2],
        5,
    );
    let w = refused(calibration_write(
        &mut f.link,
        &mut f.s,
        &f.v.backup,
        &other,
    ));
    assert!(w.contains("identity"), "{w}");
    assert!(nothing_written(&f));
}

/// Rule 3: checksums right.
#[test]
fn an_image_with_a_bad_checksum_is_refused() {
    let mut f = fx();
    let mut bad = tuned_cal();
    bad[100] ^= 0x01;
    let w = refused(calibration_write(&mut f.link, &mut f.s, &f.v.backup, &bad));
    assert!(w.contains("checksums"), "{w}");
    assert!(nothing_written(&f));
}

/// Rule 4: steady power, before and during.
#[test]
fn a_low_battery_blocks_the_write_and_a_dip_between_blocks_stops_it_at_a_boundary() {
    let mut f = fx();
    f.s.base.power.window = Reading::Got(
        (0..6)
            .map(|i| preflight::VoltSample {
                at_ms: i * 1000,
                volts: 12.0,
            })
            .collect(),
    );
    let w = refused(calibration_write(
        &mut f.link,
        &mut f.s,
        &f.v.backup,
        &tuned_cal(),
    ));
    assert!(w.contains("battery") || w.contains("12.0"), "{w}");
    assert!(nothing_written(&f));
    // a dip during the transfer: the blocks already sent stay, the next one does not go
    let mut f = fx();
    let calls = Rc::new(RefCell::new(0));
    let c = calls.clone();
    f.s.volts = Box::new(move || {
        *c.borrow_mut() += 1;
        Reading::Got(if *c.borrow() > 4 { 12.0 } else { 13.5 })
    });
    let e = calibration_write(&mut f.link, &mut f.s, &f.v.backup, &tuned_cal()).unwrap_err();
    assert!(matches!(e, FlashError::Stopped(_)), "{e:?}");
    let blocks = f
        .link
        .sent
        .iter()
        .filter(|r| r[0] == 0x36 && r.len() > 2)
        .count();
    assert_eq!(blocks, 4, "the fifth block did not go");
    assert!(
        f.link.ecu().boot_mode(),
        "a half-written calibration area leaves boot mode"
    );
    // the supply back, the stock calibration written back
    f.s.volts = Box::new(|| Reading::Got(13.5));
    let a = Answers {
        boot_identity: true,
        ..Answers::default()
    };
    let out = recover(
        &mut f.link,
        &mut f.s,
        &f.v.backup,
        &RestoreContext::default(),
        &a,
        Some("spare-1"),
    )
    .unwrap();
    assert_eq!(out, Outcome::Recovered);
}

/// Rule 5: a wired link only.
#[test]
fn an_unwired_link_blocks_the_write() {
    let mut f = fx();
    f.s.base.link.wired = Reading::Got(false);
    let w = refused(calibration_write(
        &mut f.link,
        &mut f.s,
        &f.v.backup,
        &tuned_cal(),
    ));
    assert!(w.contains("wired"), "{w}");
    assert!(nothing_written(&f));
}

/// Rule 6: the calibration area only; the boot loader and the EEPROM and immobilizer region never.
#[test]
fn a_calibration_write_touches_the_calibration_area_and_nothing_else() {
    let mut f = fx();
    calibration_write(&mut f.link, &mut f.s, &f.v.backup, &tuned_cal()).unwrap();
    let ecu = f.link.ecu();
    assert!(!ecu.touched.is_empty());
    for t in &ecu.touched {
        assert_eq!(t.space, Space::Main, "{t:?}");
        assert!(t.start >= CAL.start && t.end <= CAL.end, "{t:?}");
    }
    assert_eq!(
        ecu.eeprom, f.v.eeprom,
        "the EEPROM is byte for byte as it was"
    );
    assert_eq!(ecu.main[BOOT.clone()], f.v.main[BOOT.clone()]);
    drop(ecu);
    // and the code itself will not ask for more: nothing is sent
    let before = f.link.sent.len();
    open(&mut f.link, &mut f.s).unwrap();
    let n = f.link.sent.len();
    for (addr, len) in [
        (EEPROM_BASE, EEPROM_LEN),
        (0, SECTOR),
        (CAL.start - 1, 10),
        (CAL.end - 4, 8),
    ] {
        assert!(erase_region(&mut f.link, &mut f.s, Scope::Calibration, addr, len).is_err());
        assert!(write_region(
            &mut f.link,
            &mut f.s,
            Scope::Calibration,
            addr,
            &vec![0; len]
        )
        .is_err());
    }
    assert_eq!(f.link.sent.len(), n, "{before}");
    // not even a whole restore writes the boot loader
    assert!(
        !Scope::Whole.allows(0, 16)
            && !Scope::Whole.allows(SECTOR - 1, 2)
            && Scope::Whole.allows(SECTOR, 16)
    );
    // and the ECU refuses it too
    f.link
        .send(&[0x31, 0x01, 0xFF, 0x00, 0, 0, 0x01, 0x00])
        .unwrap();
    let r = f.link.recv(Duration::from_secs(1)).unwrap().unwrap();
    assert_eq!(r, [0x7F, 0x31, 0x31]);
}

/// Rule 7: read back and compare; on any doubt, the backup is written back.
#[test]
fn a_corrupt_read_back_leads_to_the_backup_being_written_back() {
    let mut f = fx();
    f.link.ecu().corrupt_block = Some(2);
    let out = calibration_write(&mut f.link, &mut f.s, &f.v.backup, &tuned_cal()).unwrap();
    assert!(matches!(out, Outcome::RolledBack { .. }), "{out:?}");
    assert_eq!(
        f.link.ecu().main,
        f.v.main,
        "the stock image is back, byte for byte"
    );
    assert!(f.link.ecu().identity().is_some());
    assert!(f
        .s
        .log
        .iter()
        .any(|l| l.contains("step=rollback result=ok")));
}

/// Rule 8: the truck needs bench passes first.
#[test]
fn the_truck_needs_bench_passes_first() {
    let mut f = fx();
    f.s.base.subject = preflight::Subject::Truck {
        vin: DONOR.into(),
        serial: "SN1".into(),
    };
    let w = refused(calibration_write(
        &mut f.link,
        &mut f.s,
        &f.v.backup,
        &tuned_cal(),
    ));
    assert!(w.contains("bench passes"), "{w}");
    assert!(nothing_written(&f));
}

/// Rule 10: Read-Only, the vehicle's switch.
#[test]
fn the_read_only_switch_blocks_the_write() {
    let mut f = fx();
    f.s.base.link.read_only = Reading::Got(preflight::ReadOnlyState {
        session_floor: false,
        vehicle_switch: true,
    });
    let w = refused(calibration_write(
        &mut f.link,
        &mut f.s,
        &f.v.backup,
        &tuned_cal(),
    ));
    assert!(w.to_lowercase().contains("read-only"), "{w}");
    assert!(nothing_written(&f));
}

/// A link dropped or power lost mid-write leaves boot mode; recovery writes the stock image and brings the ECU back.
#[test]
fn a_dropped_link_or_lost_power_leaves_boot_mode_and_recovery_brings_the_ecu_back() {
    for power in [false, true] {
        let mut f = fx();
        f.link.fault = if power {
            Fault::PowerLoss { at_block: 6 }
        } else {
            Fault::LinkDrop { at_block: 6 }
        };
        let e = calibration_write(&mut f.link, &mut f.s, &f.v.backup, &tuned_cal()).unwrap_err();
        assert!(matches!(e, FlashError::Link(_)), "{e:?}");
        assert!(f.link.ecu().boot_mode(), "power={power}");
        assert!(
            f.link.ecu().identity().is_none(),
            "no identity in boot mode"
        );
        // it cannot be written to while it is down; with the power back it can
        let ctx = RestoreContext::default();
        let mut a = Answers::default();
        if power {
            assert!(matches!(
                recover(
                    &mut f.link,
                    &mut f.s,
                    &f.v.backup,
                    &ctx,
                    &a,
                    Some("spare-1")
                ),
                Err(FlashError::Link(_))
            ));
            f.link.restore_power();
        }
        // matched by the identity recorded before the interrupted write, and my confirmation
        let out = recover(
            &mut f.link,
            &mut f.s,
            &f.v.backup,
            &ctx,
            &a,
            Some("spare-1"),
        )
        .unwrap();
        assert!(matches!(out, Outcome::NeedsConfirmation(_)), "{out:?}");
        assert!(
            f.link.ecu().boot_mode(),
            "nothing was written before my yes"
        );
        a.boot_identity = true;
        assert_eq!(
            recover(
                &mut f.link,
                &mut f.s,
                &f.v.backup,
                &ctx,
                &a,
                Some("spare-1")
            )
            .unwrap(),
            Outcome::Recovered
        );
        assert_eq!(f.link.ecu().main, f.v.main);
        assert_eq!(f.link.ecu().eeprom, f.v.eeprom);
        assert_eq!(f.link.ecu().identity(), f.s.pre_identity);
    }
}

// ---- the restore gate ---------------------------------------------------------------------------------------------

fn identity_of(v: &Vault) -> EcuIdentity {
    ecu_of(v).identity().unwrap()
}

fn facts<'a>(
    v: &'a Vault,
    image: &'a Image,
    target: Option<&'a EcuIdentity>,
    label: Option<&'a str>,
) -> Facts<'a> {
    Facts {
        backup: &v.backup,
        image,
        target,
        pre_identity: None,
        target_label: label,
        garage_vins: &[],
        family_confirmed: false,
        rehearsal_proven: false,
        rehearsal_yes: false,
        target_backup_verified: false,
        log: &[],
    }
}

fn why(v: Verdict) -> String {
    match v {
        Verdict::Refused(w) => w,
        other => panic!("expected a refusal: {other:?}"),
    }
}

#[test]
fn a_restore_to_the_same_bench_ecu_needs_no_garage_vehicle() {
    let v = vault("spare-1", Some("spare-1"), DONOR, PART, MCU);
    let img = Image::from_vault(&v.backup).unwrap();
    let t = identity_of(&v);
    let r = restore_gate(
        &facts(&v, &img, Some(&t), Some("spare-1")),
        &Answers::default(),
    );
    assert!(
        matches!(
            r,
            Verdict::Go {
                route: Route::SameEcu,
                ..
            }
        ),
        "{r:?}"
    );
}

#[test]
fn a_bench_restore_reads_back_hash_equal_and_writes_the_protected_region_unchanged() {
    let mut f = fx();
    // damage the calibration (an experiment), then restore the whole backup
    f.link.ecu().main[CAL.start + 200] = 0;
    let img = Image::from_vault(&f.v.backup).unwrap();
    f.link.ecu().main[CAL.start + 200] = f.v.main[CAL.start + 200] ^ 0x55; // (a different byte, not the checksum's)
    let out = restore(
        &mut f.link,
        &mut f.s,
        &f.v.backup,
        &img,
        Some("spare-1"),
        &RestoreContext::default(),
        &Answers::default(),
    );
    // the ECU's calibration is unsound now, so it is in boot mode and reports no identity, and none was recorded before:
    // it cannot be matched, so nothing is written
    assert!(refused(out).contains("cannot be matched"));
    assert!(nothing_written(&f));
    // a healthy ECU restores at once
    let mut f = fx();
    f.link.ecu().main[3000] ^= 0xFF; // flash outside the calibration area changed
    let out = restore(
        &mut f.link,
        &mut f.s,
        &f.v.backup,
        &img,
        Some("spare-1"),
        &RestoreContext::default(),
        &Answers::default(),
    )
    .unwrap();
    let Outcome::Restored { route, main_sha } = out else {
        panic!("{out:?}")
    };
    assert_eq!(route, Route::SameEcu);
    assert_eq!(Some(main_sha), f.v.backup.stored_sha(Part::Main));
    assert_eq!(f.link.ecu().main, f.v.main);
    assert_eq!(
        f.link.ecu().eeprom,
        f.v.eeprom,
        "the immobilizer bytes went back unchanged"
    );
    // the hash sent equals the hash stored, the EEPROM's too
    let sent = |addr: usize| {
        f.s.sent
            .iter()
            .find(|s| s.0 == addr)
            .map(|s| s.1.clone())
            .unwrap()
    };
    assert_eq!(sent(BOOT.end), sha256_hex(&f.v.main[BOOT.end..]));
    assert_eq!(
        sent(EEPROM_BASE),
        f.v.backup.stored_sha(Part::Eeprom).unwrap()
    );
    assert!(f
        .link
        .ecu()
        .touched
        .iter()
        .any(|t| t.space == Space::Eeprom && !t.erase));
    assert!(
        f.link
            .ecu()
            .touched
            .iter()
            .all(|t| t.space == Space::Eeprom || t.start >= BOOT.end),
        "the boot loader was not touched"
    );
    assert!(f.s.log.iter().all(|l| !l.contains(DONOR)));
}

#[test]
fn a_backup_with_another_vin_a_one_byte_change_and_a_hardware_mismatch_are_each_refused() {
    let v = vault("spare-1", Some("spare-1"), DONOR, PART, MCU);
    let img = Image::from_vault(&v.backup).unwrap();
    let t = identity_of(&v);
    // another VIN
    let other = EcuIdentity {
        vin: OTHER_VIN.into(),
        ..t.clone()
    };
    let w = why(restore_gate(
        &facts(&v, &img, Some(&other), Some("spare-1")),
        &Answers::default(),
    ));
    assert!(w.contains("only its own backup"), "{w}");
    // a one-byte change in the image
    let mut edited = img.clone();
    edited.main[1234] ^= 1;
    let w = why(restore_gate(
        &facts(&v, &edited, Some(&t), Some("spare-1")),
        &Answers::default(),
    ));
    assert!(w.contains("edited") || w.contains("unmodified"), "{w}");
    let mut edited = img.clone();
    edited.eeprom[40] ^= 1;
    assert!(why(restore_gate(
        &facts(&v, &edited, Some(&t), Some("spare-1")),
        &Answers::default()
    ))
    .contains("unmodified"));
    // another part, another MCU
    let hw = EcuIdentity {
        part: "89661-0OTHR".into(),
        mcu: "SIMMCU-B".into(),
        ..t.clone()
    };
    let w = why(restore_gate(
        &facts(&v, &img, Some(&hw), Some("spare-1")),
        &Answers::default(),
    ));
    assert!(w.contains("hardware mismatch"), "{w}");
    // the same VIN and part on another MCU marking is not the same ECU either
    let mcu = EcuIdentity {
        mcu: "SIMMCU-B".into(),
        ..t.clone()
    };
    assert!(why(restore_gate(
        &facts(&v, &img, Some(&mcu), Some("spare-1")),
        &Answers::default()
    ))
    .contains("only its own backup"));
}

#[test]
fn a_changed_cvn_is_shown_and_waits_for_my_confirmation() {
    let v = vault("spare-1", Some("spare-1"), DONOR, PART, MCU);
    let img = Image::from_vault(&v.backup).unwrap();
    let t = EcuIdentity {
        main_cal_id: "BENCH-CAL-TUNE01".into(),
        main_cvn: "BE4C0009".into(),
        ..identity_of(&v)
    };
    // no recorded write explains it: refused
    let w = why(restore_gate(
        &facts(&v, &img, Some(&t), Some("spare-1")),
        &Answers::default(),
    ));
    assert!(w.contains("no recorded write"), "{w}");
    // a write the action log recorded
    let log =
        vec!["2026-12-06 10:00:00 flash-write ecu=spare-1 result=ok cvn=be4c0009".to_string()];
    let mut f = facts(&v, &img, Some(&t), Some("spare-1"));
    f.log = &log;
    let Verdict::NeedsConfirmation(lines) = restore_gate(&f, &Answers::default()) else {
        panic!("expected a confirmation")
    };
    assert!(
        lines[0].contains("BENCH-CAL-TUNE01")
            && lines[0].contains("BE4C0009")
            && lines[0].contains("BE4C0001")
    );
    let yes = Answers {
        cvn_change: true,
        ..Answers::default()
    };
    assert!(matches!(
        restore_gate(&f, &yes),
        Verdict::Go {
            route: Route::SameEcu,
            ..
        }
    ));
    // the same through the whole flow: a write, then a restore that waits, then goes
    let mut fx = fx();
    calibration_write(&mut fx.link, &mut fx.s, &fx.v.backup, &tuned_cal()).unwrap();
    let ctx = RestoreContext {
        log: fx.s.log.clone(),
        ..RestoreContext::default()
    };
    let img = Image::from_vault(&fx.v.backup).unwrap();
    let out = restore(
        &mut fx.link,
        &mut fx.s,
        &fx.v.backup,
        &img,
        Some("spare-1"),
        &ctx,
        &Answers::default(),
    )
    .unwrap();
    assert!(matches!(out, Outcome::NeedsConfirmation(_)), "{out:?}");
    assert_eq!(
        fx.link.ecu().identity().unwrap().main_cvn,
        "BE4C0009",
        "nothing was written before my yes"
    );
    let out = restore(
        &mut fx.link,
        &mut fx.s,
        &fx.v.backup,
        &img,
        Some("spare-1"),
        &ctx,
        &yes,
    )
    .unwrap();
    assert!(matches!(out, Outcome::Restored { .. }), "{out:?}");
    assert_eq!(fx.link.ecu().main, fx.v.main);
}

#[test]
fn a_restore_whose_read_back_hash_differs_is_a_failure() {
    let mut f = fx();
    f.link.ecu().corrupt_block = Some(40); // one of the main flash's blocks is stored wrong
    f.link.ecu().main[3000] ^= 0xFF;
    let img = Image::from_vault(&f.v.backup).unwrap();
    let e = restore(
        &mut f.link,
        &mut f.s,
        &f.v.backup,
        &img,
        Some("spare-1"),
        &RestoreContext::default(),
        &Answers::default(),
    )
    .unwrap_err();
    assert!(
        matches!(e, FlashError::Mismatch(ref w) if w.contains("vault")),
        "{e:?}"
    );
    assert!(f.s.log.iter().any(|l| l.contains("FAILED")));
}

#[test]
fn a_donor_bench_backup_never_goes_onto_the_truck_and_one_bench_label_never_onto_another() {
    let truck = crate::sim::VIN.to_string();
    let garage = vec![truck.clone()];
    // a donor bench backup onto the truck's ECU
    let v = vault("spare-1", Some("spare-1"), DONOR, PART, MCU);
    let img = Image::from_vault(&v.backup).unwrap();
    let on_truck = EcuIdentity {
        vin: truck.clone(),
        ..identity_of(&v)
    };
    let mut f = facts(&v, &img, Some(&on_truck), None);
    f.garage_vins = &garage;
    f.rehearsal_proven = true;
    let yes = Answers {
        garage_vin: Some(truck.clone()),
        ..Answers::default()
    };
    assert!(why(restore_gate(&f, &yes)).contains("donor bench backup"));
    // one bench label's backup onto another bench label's ECU
    let t2 = EcuIdentity {
        vin: OTHER_VIN.into(),
        ..identity_of(&v)
    };
    let f = facts(&v, &img, Some(&t2), Some("spare-2"));
    assert!(why(restore_gate(&f, &Answers::default())).contains("another bench label"));
}

#[test]
fn the_rehearsal_exception_needs_my_yes_the_same_hardware_no_garage_vin_and_the_targets_own_backup()
{
    let v = vault("spare-1", Some("spare-1"), DONOR, PART, MCU);
    let img = Image::from_vault(&v.backup).unwrap();
    let t2 = EcuIdentity {
        vin: OTHER_VIN.into(),
        ..identity_of(&v)
    };
    let go = |tweak: &dyn Fn(&mut Facts)| {
        let mut f = facts(&v, &img, Some(&t2), Some("spare-2"));
        f.rehearsal_yes = true;
        f.target_backup_verified = true;
        tweak(&mut f);
        restore_gate(&f, &Answers::default())
    };
    assert!(matches!(
        go(&|_| {}),
        Verdict::Go {
            route: Route::BenchRehearsal,
            ..
        }
    ));
    assert!(matches!(
        go(&|f| f.rehearsal_yes = false),
        Verdict::Refused(_)
    ));
    assert!(matches!(
        go(&|f| f.target_backup_verified = false),
        Verdict::Refused(_)
    ));
    let g = vec![OTHER_VIN.to_string()];
    let mut f = facts(&v, &img, Some(&t2), Some("spare-2"));
    f.rehearsal_yes = true;
    f.target_backup_verified = true;
    f.garage_vins = &g;
    assert!(matches!(
        restore_gate(&f, &Answers::default()),
        Verdict::Refused(_)
    ));
    // other hardware
    let mut hw = t2.clone();
    hw.part = "89661-0OTHR".into();
    let mut f = facts(&v, &img, Some(&hw), Some("spare-2"));
    f.rehearsal_yes = true;
    f.target_backup_verified = true;
    assert!(matches!(
        restore_gate(&f, &Answers::default()),
        Verdict::Refused(_)
    ));
    // and a vehicle's ECU never takes it
    let mut f = facts(&v, &img, Some(&t2), None);
    f.rehearsal_yes = true;
    f.target_backup_verified = true;
    assert!(why(restore_gate(&f, &Answers::default())).contains("donor bench backup"));
}

/// (b) and (a) on a vehicle: the garage vehicle named and confirmed, the same hardware, and a rehearsal that proved it.
#[test]
fn a_restore_onto_a_vehicle_needs_the_garage_vehicle_the_same_hardware_and_my_confirmation() {
    let truck = crate::sim::VIN;
    let garage = vec![truck.to_string()];
    let own = vault("truck-ecm", None, truck, PART, MCU);
    let img = Image::from_vault(&own.backup).unwrap();
    let yes = Answers {
        garage_vin: Some(truck.into()),
        ..Answers::default()
    };
    // (a): the ECU it came from, in the truck
    let t = identity_of(&own);
    let mut f = facts(&own, &img, Some(&t), None);
    f.garage_vins = &garage;
    assert!(matches!(
        restore_gate(&f, &Answers::default()),
        Verdict::NeedsConfirmation(_)
    ));
    assert!(matches!(
        restore_gate(&f, &yes),
        Verdict::Go {
            route: Route::SameEcu,
            ..
        }
    ));
    let none: Vec<String> = vec![];
    f.garage_vins = &none;
    assert!(why(restore_gate(&f, &yes)).contains("garage"));
    // (b): a replacement carries its donor's VIN
    let donor = EcuIdentity {
        vin: DONOR.into(),
        ..t.clone()
    };
    let mut f = facts(&own, &img, Some(&donor), None);
    f.garage_vins = &garage;
    let w = why(restore_gate(&f, &yes));
    assert!(w.contains("unproven"), "{w}");
    f.rehearsal_proven = true;
    assert!(matches!(
        restore_gate(&f, &Answers::default()),
        Verdict::NeedsConfirmation(_)
    ));
    assert!(matches!(
        restore_gate(&f, &yes),
        Verdict::Go {
            route: Route::SamePartReplacement,
            ..
        }
    ));
    // another part number: not the same hardware while the family is unconfirmed (a neighbor on the family list is not enough)
    for part in ["89661-0OTHR", "89661-04K51"] {
        let other = EcuIdentity {
            part: part.into(),
            ..donor.clone()
        };
        let mut g = facts(&own, &img, Some(&other), None);
        g.garage_vins = &garage;
        g.rehearsal_proven = true;
        assert!(
            why(restore_gate(&g, &yes)).contains("hardware mismatch"),
            "{part}"
        );
    }
    // once the family is confirmed, a listed neighbor with the same MCU marking is
    let own2 = vault("truck-ecm", None, truck, "89661-04K50", MCU);
    let img2 = Image::from_vault(&own2.backup).unwrap();
    let neighbor = EcuIdentity {
        vin: DONOR.into(),
        part: "89661-04K51".into(),
        ..identity_of(&own2)
    };
    let mut g = facts(&own2, &img2, Some(&neighbor), None);
    g.garage_vins = &garage;
    g.rehearsal_proven = true;
    assert!(why(restore_gate(&g, &yes)).contains("hardware mismatch"));
    g.family_confirmed = true;
    assert!(matches!(
        restore_gate(&g, &yes),
        Verdict::Go {
            route: Route::SamePartReplacement,
            ..
        }
    ));
    let mut other_mcu = neighbor.clone();
    other_mcu.mcu = "SIMMCU-B".into();
    let mut g2 = facts(&own2, &img2, Some(&other_mcu), None);
    g2.garage_vins = &garage;
    g2.rehearsal_proven = true;
    g2.family_confirmed = true;
    assert!(why(restore_gate(&g2, &yes)).contains("hardware mismatch"));
    // another garage vehicle's ECU, or a backup that is no garage vehicle's
    let two = vec![truck.to_string(), crate::sim::VIN.replace("1", "2")];
    let other_truck = EcuIdentity {
        vin: two[1].clone(),
        ..donor.clone()
    };
    let mut g = facts(&own, &img, Some(&other_truck), None);
    g.garage_vins = &two;
    g.rehearsal_proven = true;
    assert!(why(restore_gate(&g, &yes)).contains("another garage vehicle"));
    let mut g = facts(&own, &img, Some(&donor), None);
    g.rehearsal_proven = true;
    assert!(why(restore_gate(&g, &yes)).contains("garage"));
}

#[test]
fn a_backup_that_is_not_verified_or_not_whole_is_never_restored() {
    let v = vault("spare-1", Some("spare-1"), DONOR, PART, MCU);
    let img = Image::from_vault(&v.backup).unwrap();
    let t = identity_of(&v);
    // damage a kept file: the vault's hash no longer matches
    let file = v.backup.dir.join("main-1.bin");
    let mut perm = std::fs::metadata(&file).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut perm, 0o600);
    std::fs::set_permissions(&file, perm).unwrap();
    std::fs::write(&file, b"x").unwrap();
    let w = why(restore_gate(
        &facts(&v, &img, Some(&t), Some("spare-1")),
        &Answers::default(),
    ));
    assert!(w.contains("not verified"), "{w}");
    assert!(Image::from_vault(&v.backup).is_err());
}

// ---- the outside tool's restore: before and after ---------------------------------------------------------------

#[test]
fn an_outside_tools_restore_is_checked_before_and_after() {
    let v = vault("spare-1", Some("spare-1"), DONOR, PART, MCU);
    let img = Image::from_vault(&v.backup).unwrap();
    let t = identity_of(&v);
    let plan = outside_before(
        &facts(&v, &img, Some(&t), Some("spare-1")),
        &Answers::default(),
    )
    .unwrap();
    let said = plan.join("\n");
    assert!(said.contains(&v.backup.stored_sha(Part::Main).unwrap()));
    assert!(
        !said.contains(&v.backup.stored_sha(Part::Eeprom).unwrap()),
        "the secret part's hash is not shown"
    );
    let other = EcuIdentity {
        vin: OTHER_VIN.into(),
        ..t.clone()
    };
    assert!(outside_before(
        &facts(&v, &img, Some(&other), Some("spare-1")),
        &Answers::default()
    )
    .is_err());
    // after: the tool's read-back hashes against the vault's
    let good = [
        (Part::Main, v.backup.stored_sha(Part::Main).unwrap()),
        (Part::Eeprom, v.backup.stored_sha(Part::Eeprom).unwrap()),
    ];
    let r = outside_after(&v.backup, Some(&t), &good);
    assert!(r.ok, "{:?}", r.lines);
    let mut bad = good.clone();
    bad[0].1 = sha256_hex(b"something else");
    let r = outside_after(&v.backup, Some(&t), &bad);
    assert!(
        !r.ok && r.lines.iter().any(|l| l.contains("FAILED")),
        "{:?}",
        r.lines
    );
    assert!(!outside_after(&v.backup, None, &good).ok);
    assert!(!outside_after(&v.backup, Some(&other), &good).ok);
    assert!(!outside_after(&v.backup, Some(&t), &good[..1]).ok);
}

#[test]
fn the_image_never_shows_its_secret_part() {
    let v = vault("spare-1", Some("spare-1"), DONOR, PART, MCU);
    let img = Image::from_vault(&v.backup).unwrap();
    let shown = format!("{img:?}");
    assert!(!shown.contains(&format!("{:?}", &img.eeprom[..4])) && shown.contains("kept"));
}

// ---- timing (ICA-152) ---------------------------------------------------------------------------------------------

fn blocks_received(f: &Fx) -> Vec<Vec<u8>> {
    f.link
        .timed()
        .received
        .iter()
        .filter(|r| r.1[0] == 0x36 && r.1.len() > 2)
        .map(|r| r.1.clone())
        .collect()
}

/// An erase longer than P2* sends several 78s, then the answer; the loop waits it out and never sends a 36 again.
#[test]
fn an_erase_longer_than_p2_star_is_waited_out_and_no_block_is_sent_twice() {
    let mut f = fx();
    f.link.ecu().erase_per_sector = Duration::from_millis(60); // 240 ms for the calibration area, P2* is 50 ms
    f.link.ecu().block_time = Duration::from_millis(80); // each block longer than P2* too
    calibration_write(&mut f.link, &mut f.s, &f.v.backup, &tuned_cal()).unwrap();
    let sent = blocks_received(&f);
    assert_eq!(sent.len(), CAL.len() / BLOCK);
    let mut seqs: Vec<u8> = sent.iter().map(|b| b[1]).collect();
    seqs.sort();
    seqs.dedup();
    assert_eq!(seqs.len(), sent.len(), "every block counter once");
    // the module said "pending" more than once during the erase, which the loop took without sending again
    assert!(f.link.now() > Duration::from_millis(240));
    assert_eq!(
        f.link
            .timed()
            .received
            .iter()
            .filter(|r| r.1[0] == 0x31)
            .count(),
        2,
        "erase and validate, once each"
    );
}

/// A flash with Icarus's TesterPresent survives an erase longer than S3; without one the session is gone.
#[test]
fn a_tester_present_keeps_the_session_through_an_erase_longer_than_s3() {
    let slow = |f: &mut Fx| {
        f.link.ecu().erase_per_sector = Duration::from_millis(60);
    };
    let mut f = Fx {
        link: SimLink::new(
            ecu_of(&fx().v),
            Profile::with_times(
                Duration::from_millis(20),
                Duration::from_millis(50),
                Duration::from_millis(100),
            ),
        ),
        ..fx()
    };
    slow(&mut f);
    f.s.tp_every = Duration::from_millis(40);
    calibration_write(&mut f.link, &mut f.s, &f.v.backup, &tuned_cal()).unwrap();
    assert_eq!(f.link.timed().s3_drops, 0);
    assert!(
        f.link.timed().received.iter().any(|r| r.1 == [0x3E, 0x80]),
        "a tester present went out"
    );
    // without one
    let mut f = Fx {
        link: SimLink::new(
            ecu_of(&fx().v),
            Profile::with_times(
                Duration::from_millis(20),
                Duration::from_millis(50),
                Duration::from_millis(100),
            ),
        ),
        ..fx()
    };
    slow(&mut f);
    f.s.tp_every = Duration::from_secs(3600);
    let e = calibration_write(&mut f.link, &mut f.s, &f.v.backup, &tuned_cal()).unwrap_err();
    assert!(
        matches!(e, FlashError::Negative { code: 0x7F, .. }),
        "{e:?}"
    );
    assert!(f.link.timed().s3_drops >= 1);
}

/// A module silent past P2* is reported as timed out, and the request is not sent again.
#[test]
fn a_module_silent_past_p2_star_is_reported_as_timed_out() {
    let mut f = Fx {
        link: SimLink::new(
            ecu_of(&fx().v),
            Profile {
                pending_gap: Some(Duration::from_secs(2)),
                ..profile()
            },
        ),
        ..fx()
    };
    f.link.ecu().erase_per_sector = Duration::from_secs(1);
    let e = calibration_write(&mut f.link, &mut f.s, &f.v.backup, &tuned_cal()).unwrap_err();
    assert_eq!(e, FlashError::TimedOut { service: 0x31 });
    assert_eq!(
        f.link
            .timed()
            .received
            .iter()
            .filter(|r| r.1[0] == 0x31)
            .count(),
        1,
        "never sent again"
    );
}

/// A bench ECU declaring P2* of 10 s with 78s about 8 s apart is waited out; one that gave no record gets 5 s.
#[test]
fn p2_star_of_ten_seconds_with_78s_eight_seconds_apart_is_waited_out_and_without_the_record_it_is_five(
) {
    let declared = Profile {
        times: SessionTimes {
            p2: Duration::from_millis(50),
            p2_star: Duration::from_secs(10),
        },
        s3: Duration::from_secs(600),
        record_in_50: true,
        pending_gap: Some(Duration::from_secs(8)),
    };
    let mut f = Fx {
        link: SimLink::new(ecu_of(&fx().v), declared),
        ..fx()
    };
    f.link.ecu().erase_per_sector = Duration::from_secs(6);
    f.s.tp_every = Duration::from_secs(300);
    calibration_write(&mut f.link, &mut f.s, &f.v.backup, &tuned_cal()).unwrap();
    assert!(
        f.link.now() > Duration::from_secs(24),
        "the erase took 24 s of the module's own time"
    );
    let mut f = Fx {
        link: SimLink::new(
            ecu_of(&fx().v),
            Profile {
                record_in_50: false,
                ..declared
            },
        ),
        ..fx()
    };
    f.link.ecu().erase_per_sector = Duration::from_secs(6);
    f.s.tp_every = Duration::from_secs(300);
    let e = calibration_write(&mut f.link, &mut f.s, &f.v.backup, &tuned_cal()).unwrap_err();
    assert_eq!(
        e,
        FlashError::TimedOut { service: 0x31 },
        "5 s default is shorter than the 8 s between 78s"
    );
}
