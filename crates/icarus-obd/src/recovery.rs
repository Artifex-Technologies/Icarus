//! The recovery ladder (ICA-196): `icarus ecu recover`, a read-only advisor that names the next rung from what the ECU
//! answers. [docs/RECOVERY.md](../../../docs/RECOVERY.md) has each rung and what it needs; this is the part that can be
//! tested without hardware. It sends only what `ecuswap::allowed` lets out (tester present, the identity reads, the
//! codes) and performs no rung: every rung above 0 is an act of mine, in Toyota's tool or an outside one.
//!
//! Rung 0 prevention. 1 an OBD retry, or Toyota's reflash with Techstream (T-SB-0134-16). 2 a restore of the ECU's own
//! backup (the tool that made it; checked before and after by ICA-157). 3 bench boot mode through BOOT (outside tools
//! only). 4 board level (none known for Gen2). 5 replacement, by Toyota's route or ICA-157's restore (b), once proven.
//!
//! What the advisor never names, whatever the state: a donor's image or EEPROM onto the truck, the truck's backup into
//! another vehicle, decoding or editing immobilizer or key data, anything that starts the truck without its registered
//! keys, bypasses the immobilizer or virginizes an ECU, creating a pairing or registering keys from scratch, or any
//! reverse-engineered immobilizer security.

use crate::ecuswap::ReadLink;
use crate::elm::ObdError;
use crate::j1979;

/// A rung of the ladder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rung {
    Prevention = 0,
    Retry = 1,
    Restore = 2,
    BenchBoot = 3,
    BoardLevel = 4,
    Replacement = 5,
}

impl Rung {
    pub fn number(self) -> u8 {
        self as u8
    }

    pub fn name(self) -> &'static str {
        match self {
            Rung::Prevention => "prevention",
            Rung::Retry => "an OBD retry, or Toyota's reflash with Techstream (T-SB-0134-16)",
            Rung::Restore => "a restore of the ECU's own backup, by the tool that made it",
            Rung::BenchBoot => "bench boot mode through BOOT, with outside tools only",
            Rung::BoardLevel => "board-level repair (none known for Gen2)",
            Rung::Replacement => {
                "a replacement ECM, by Toyota's route (or ICA-157's restore (b), once proven)"
            }
        }
    }

    /// What the rung needs, in short (RECOVERY.md has the whole).
    pub fn needs(self) -> &'static [&'static str] {
        match self {
            Rung::Prevention => &["the checks before any write: verified backup, steady supply, wired adapter"],
            Rung::Retry => &[
                "the supply held at 13.5 V, never below 11.8 V or above 16.0 V (T-SB-0134-16)",
                "Techstream, for Toyota's reflash",
            ],
            Rung::Restore => &[
                "a verified whole backup of this ECU (ICA-156's vault)",
                "the tool that made the backup: the restore is my act in that tool, checked before and after by ICA-157",
            ],
            Rung::BenchBoot => &[
                "the ECU out of the truck, on a bench harness with a BOOT wire (outside tools only: PCMflash 49; BitBox reads only; Autotuner advertises Gen2 bench recovery, vendor-listed and untested)",
                "ICA-161 closed",
            ],
            Rung::BoardLevel => &["none known for Gen2"],
            Rung::Replacement => &[
                "Toyota's route: the VIN written with Techstream, the ECU communication ID registered per TIS, B2799 cleared",
                "the truck's registered keys (Procedure F: start with a registered key, engine running more than 3 s)",
            ],
        }
    }
}

/// What the ECU answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answers {
    /// Nothing, to the tester present or to anything else.
    Silent,
    /// Tester present only: a state waiting for a programming session.
    ProgrammingOnly,
    /// Its identity and codes.
    Running,
}

/// How what it gives compares with what was expected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Identity {
    Matches,
    /// The VIN is not the one expected (another ECM, or a replacement not written yet).
    VinDiffers,
    /// A calibration ID is not the one expected.
    CalibrationDiffers,
    /// Nothing was expected to compare with.
    Unknown,
}

/// What `observe` saw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Observation {
    /// The link to the adapter failed (a dropped link: the ECU's state is not known).
    pub link_lost: bool,
    pub answers: Answers,
    pub identity: Identity,
    pub codes: Vec<String>,
}

/// What I know and the ECU cannot say, typed, never assumed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Context {
    /// The ECU is out of the truck, on a bench harness.
    pub on_bench: bool,
    /// BOOT is asserted (a wire or a jumper left on it), when I know.
    pub boot_asserted: Option<bool>,
    /// A verified whole backup of this ECU is in the vault.
    pub backup_verified: bool,
    /// Rung 3 was tried and the ECU is still not running.
    pub bench_tried: bool,
    /// This ECU was put in by a swap (a `--swap` record of mine says so): a registration left to do is then Toyota's.
    pub after_swap: bool,
}

/// The advisor's answer: a rung, why, and what to do and have.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Advice {
    pub rung: Rung,
    pub why: String,
    pub steps: Vec<String>,
}

impl Advice {
    pub fn lines(&self) -> Vec<String> {
        let mut l = vec![format!(
            "Next rung: {} ({})",
            self.rung.number(),
            self.rung.name()
        )];
        l.push(format!("  why: {}", self.why));
        for s in &self.steps {
            l.push(format!("  do: {s}"));
        }
        for n in self.rung.needs() {
            l.push(format!("  needs: {n}"));
        }
        l.push(
            "  Icarus performs none of this: it only read. It never uses a donor's image or EEPROM, moves a backup to \
             another vehicle, edits immobilizer or key data, or starts the truck without its registered keys."
                .into(),
        );
        l
    }
}

/// Names the next rung from what the ECU answers and what I told it.
pub fn advise(obs: &Observation, ctx: &Context) -> Advice {
    let advice = |rung, why: &str, steps: &[&str]| Advice {
        rung,
        why: why.to_string(),
        steps: steps.iter().map(|s| s.to_string()).collect(),
    };
    if obs.link_lost {
        return advice(
            Rung::Retry,
            "the link to the adapter dropped, so the ECU's state is not known",
            &[
                "restore the link (a cable, the supply steady), then read again before anything else",
                "if a write was running, ICA-157's recovery tests say where it stopped: Toyota's reflash with Techstream finishes it",
            ],
        );
    }
    match (obs.answers, obs.identity) {
        (Answers::Running, Identity::Matches | Identity::Unknown) => {
            let immo: Vec<&String> = obs
                .codes
                .iter()
                .filter(|c| {
                    crate::ecuswap::IMMOBILIZER_CODES
                        .iter()
                        .any(|i| c.starts_with(i))
                })
                .collect();
            if immo.is_empty() || (obs.identity == Identity::Matches && !ctx.after_swap) {
                if !immo.is_empty() {
                    return advice(
                        Rung::Prevention,
                        "the ECU answers with the identity expected (the truck's own) and stores an immobilizer-related code: nothing to recover from the ECU's side",
                        &[
                            "read the code's freeze frame and conditions for diagnosis (a stale B2799 on the truck's own ECM is a diagnosis, not a recovery)",
                            "if this ECM was put in by a swap, say so with --swap after the swap record: Toyota's registration (rung 5) is then what is left",
                        ],
                    );
                }
                advice(
                    Rung::Prevention,
                    "the ECU answers with the identity expected: nothing to recover",
                    &["keep the verified backup current; read the codes (they are for diagnosis, not recovery)"],
                )
            } else {
                advice(
                    Rung::Replacement,
                    "the ECU runs but reports an immobilizer-related code: after a replacement that is Toyota's registration to do",
                    &[
                        "Toyota's route: the VIN written with Techstream, the ECU communication ID registered per TIS, B2799 cleared",
                        "start with a registered key, engine running more than 3 s (Procedure F)",
                    ],
                )
            }
        }
        (Answers::Running, Identity::VinDiffers) => advice(
            Rung::Replacement,
            "the ECU runs but carries another VIN, or none: a replacement not written to the truck yet",
            &["Toyota's route: the VIN written with Techstream, the ECU communication ID registered per TIS, B2799 cleared"],
        ),
        (Answers::Running, Identity::CalibrationDiffers) if ctx.backup_verified => advice(
            Rung::Restore,
            "the ECU runs but not as the truck's (a calibration ID differs), and a verified backup of this ECU exists",
            &[
                "restore the ECU's own backup with the tool that made it, my act in that tool; ICA-157 checks identity before and after",
            ],
        ),
        (Answers::Running, Identity::CalibrationDiffers) => advice(
            Rung::Replacement,
            "the ECU runs but not as the truck's, and there is no verified backup of it to restore",
            &[
                "take no write on a guess: a replacement by Toyota's route is the way (VIN write, ECU communication ID registration per TIS, B2799 cleared)",
            ],
        ),
        (Answers::ProgrammingOnly, _) => advice(
            Rung::Retry,
            "the ECU answers tester present only: a programming-only state, as after an interrupted reflash",
            &[
                "hold the supply at 13.5 V (never below 11.8 V, never above 16.0 V) with a charger, then run Toyota's reflash again with Techstream (T-SB-0134-16)",
            ],
        ),
        (Answers::Silent, _) if !ctx.on_bench => advice(
            Rung::Retry,
            "the ECU is silent in the truck",
            &[
                "an OBD retry first: ignition on, the adapter's link, the supply, the fuses; then read again",
                "still silent with the supply and wiring good: the ECU comes out for the bench (rung 3)",
            ],
        ),
        (Answers::Silent, _) if ctx.bench_tried => advice(
            Rung::BoardLevel,
            "the ECU is silent on the bench and rung 3 was tried",
            &["no board-level recovery is known for Gen2: rung 5, a replacement by Toyota's route"],
        ),
        (Answers::Silent, _) if ctx.boot_asserted == Some(true) => advice(
            Rung::BenchBoot,
            "the ECU is silent on the bench and BOOT is asserted: it comes up in boot mode, not running",
            &[
                "release BOOT, power the ECU down and up again, then read again",
                "if it still does not run, the bench tool's main-flash read or restore of its own backup (rung 3)",
            ],
        ),
        (Answers::Silent, _) => advice(
            Rung::BenchBoot,
            "the ECU is silent on the bench: a bench read cut short can leave it not running until it is read again",
            &[
                "with the bench tool through BOOT, read the main flash again; check that BOOT is released afterwards",
            ],
        ),
    }
}

/// What the ECU is expected to give: the truck's, from its before-record or its backup.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Expected {
    pub vin: Option<String>,
    pub calibration_ids: Vec<String>,
}

/// Looks at the ECU through `link` (a `ReadLink`: tester present, the VIN, the calibration IDs and the codes, nothing
/// else) and compares it with `expected`.
pub fn observe(link: &mut ReadLink, expected: &Expected) -> Observation {
    // Io is a dead link. A Timeout (no prompt from the adapter) is a dead link only when the adapter then does not answer
    // a question of its own (its supply voltage): a silent ECM behind an adapter that still answers is silence.
    let timed_out = std::cell::Cell::new(false);
    let lost = |e: &ObdError| match e {
        ObdError::Io(_) => true,
        ObdError::Timeout(_) => {
            timed_out.set(true);
            false
        }
        _ => false,
    };
    let mut obs = Observation {
        link_lost: false,
        answers: Answers::Silent,
        identity: Identity::Unknown,
        codes: Vec::new(),
    };
    macro_rules! tried {
        ($e:expr, $or:expr) => {
            match $e {
                Ok(v) => v,
                Err(e) => {
                    obs.link_lost |= lost(&e);
                    $or
                }
            }
        };
    }
    let alive = tried!(crate::uds::present(link, 0x7E0, 0x7E8), false);
    let vin = tried!(j1979::vin(link), None);
    let cals: Vec<String> = tried!(j1979::calibration_ids(link), vec![])
        .into_iter()
        .flat_map(|(_, _, ids)| ids)
        .collect();
    if timed_out.get() && !obs.link_lost && crate::link::Link::voltage(link).is_none() {
        obs.link_lost = true;
    }
    if obs.link_lost {
        return obs;
    }
    if vin.is_none() && cals.is_empty() {
        obs.answers = if alive {
            Answers::ProgrammingOnly
        } else {
            Answers::Silent
        };
        return obs;
    }
    obs.answers = Answers::Running;
    obs.identity = match (&expected.vin, &vin) {
        (Some(a), Some(b)) if a != b => Identity::VinDiffers,
        // a VIN was expected and the ECM gives none (blank): not the truck's
        (Some(_), None) => Identity::VinDiffers,
        _ if !expected.calibration_ids.is_empty()
            && !expected.calibration_ids.iter().all(|e| cals.contains(e)) =>
        {
            Identity::CalibrationDiffers
        }
        (None, _) if expected.calibration_ids.is_empty() => Identity::Unknown,
        _ => Identity::Matches,
    };
    for kind in [
        j1979::DtcKind::Stored,
        j1979::DtcKind::Pending,
        j1979::DtcKind::Permanent,
    ] {
        for (_, _, list) in tried!(j1979::dtcs(link, kind), vec![]) {
            obs.codes.extend(list);
        }
    }
    if let Ok(Ok(c)) = crate::uds::module_dtcs(link, 0x7E0, 0x7E8) {
        obs.codes.extend(c.codes.into_iter().map(|d| d.code));
    }
    obs.codes.sort();
    obs.codes.dedup();
    obs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::Elm;
    use crate::sim::SimCar;
    use crate::simecu::{Act, Bench, Condition, EcuState, MAIN, SUB, TRUCK_VIN};
    use std::sync::{Arc, Mutex};

    /// A simulated truck ECM left in `fault` by a failed task, and its state handle.
    fn rig(fault: &str) -> (ReadLink, Arc<Mutex<EcuState>>) {
        let setup = Bench::parse(&format!("vin=truck,codes=none,{fault}")).unwrap();
        let car = SimCar::bench(setup);
        let state = car.bench_state().unwrap();
        let link = ReadLink::new(Box::new(Elm::bench(Box::new(car)).unwrap()), &[]);
        (link, state)
    }

    fn expected() -> Expected {
        Expected {
            vin: Some(TRUCK_VIN.into()),
            calibration_ids: vec![MAIN.id.into(), SUB.id.into()],
        }
    }

    fn bench_ctx() -> Context {
        Context {
            on_bench: true,
            backup_verified: true,
            ..Context::default()
        }
    }

    /// The rehearsal: the ECM is in the state, the advisor names `rung`, `acts` are done in order (each one an outside
    /// tool's or my act), and the ECM then runs with the identity expected and the advisor says nothing to recover.
    fn rehearse(fault: &str, ctx: Context, rung: Rung, acts: &[Act]) {
        let (mut link, state) = rig(fault);
        let obs = observe(&mut link, &expected());
        let advice = advise(&obs, &ctx);
        assert_eq!(advice.rung, rung, "{fault}: {obs:?} {advice:?}");
        for act in acts {
            state.lock().unwrap().act(*act).unwrap();
        }
        let now = observe(&mut link, &expected());
        assert_eq!(now.answers, Answers::Running, "{fault}: {now:?}");
        assert_eq!(now.identity, Identity::Matches, "{fault}: {now:?}");
        assert_eq!(advise(&now, &ctx).rung, Rung::Prevention, "{fault}");
        assert_eq!(state.lock().unwrap().condition, Condition::Running);
        // everything sent was a read the guard lets out
        assert!(link.sent().iter().all(|(_, d)| crate::ecuswap::allowed(d)));
    }

    #[test]
    fn a_supply_sag_below_11_8_v_is_recovered_by_a_steady_supply_and_a_reflash() {
        // the reflash stops while the supply is still low
        let (_, state) = rig("fault=sag");
        let why = state.lock().unwrap().act(Act::Reflash).unwrap_err();
        assert!(why.contains("11.8 V"), "{why}");
        rehearse(
            "fault=sag",
            bench_ctx(),
            Rung::Retry,
            &[Act::RestoreSupply, Act::Reflash],
        );
        // Toyota's reflash is rung 1 in the truck as well
        rehearse(
            "fault=sag",
            Context {
                on_bench: false,
                ..bench_ctx()
            },
            Rung::Retry,
            &[Act::RestoreSupply, Act::Reflash],
        );
    }

    #[test]
    fn an_interrupted_bench_read_is_recovered_by_reading_again() {
        rehearse(
            "fault=interrupted-read",
            bench_ctx(),
            Rung::BenchBoot,
            &[Act::ReadMainFlash],
        );
    }

    #[test]
    fn an_eeprom_task_that_needs_a_main_flash_reread_is_recovered_by_it() {
        // the ECU runs but as another calibration; with a verified backup the ladder says rung 2
        rehearse(
            "fault=eeprom",
            bench_ctx(),
            Rung::Restore,
            &[Act::ReadMainFlash],
        );
        // with none, nothing is written on a guess
        let (mut link, _) = rig("fault=eeprom");
        let obs = observe(&mut link, &expected());
        assert_eq!(obs.identity, Identity::CalibrationDiffers);
        let a = advise(
            &obs,
            &Context {
                backup_verified: false,
                ..bench_ctx()
            },
        );
        assert_eq!(a.rung, Rung::Replacement, "{a:?}");
    }

    #[test]
    fn boot_left_asserted_is_recovered_by_releasing_it() {
        let ctx = Context {
            boot_asserted: Some(true),
            ..bench_ctx()
        };
        rehearse("fault=boot", ctx, Rung::BenchBoot, &[Act::ReleaseBoot]);
        let (_, state) = rig("fault=boot");
        assert!(state.lock().unwrap().act(Act::Reflash).is_err());
        assert!(state.lock().unwrap().act(Act::ReadMainFlash).is_err());
        let a = advise(
            &Observation {
                link_lost: false,
                answers: Answers::Silent,
                identity: Identity::Unknown,
                codes: vec![],
            },
            &Context {
                boot_asserted: Some(true),
                ..bench_ctx()
            },
        );
        assert!(a.steps[0].contains("release BOOT"), "{a:?}");
    }

    #[test]
    fn the_advisor_names_the_expected_rung_for_each_state() {
        let obs = |answers, identity, codes: &[&str]| Observation {
            link_lost: false,
            answers,
            identity,
            codes: codes.iter().map(|c| c.to_string()).collect(),
        };
        let rung = |o: &Observation, c: &Context| advise(o, c).rung;
        let truck = Context::default();
        // ICA-157's two cases: an interrupted write at block N (the ECU waits for a programming session) and a link drop
        assert_eq!(
            rung(
                &obs(Answers::ProgrammingOnly, Identity::Unknown, &[]),
                &truck
            ),
            Rung::Retry
        );
        let dropped = Observation {
            link_lost: true,
            ..obs(Answers::Silent, Identity::Unknown, &[])
        };
        assert_eq!(rung(&dropped, &truck), Rung::Retry);
        // healthy, with a code for diagnosis
        assert_eq!(
            rung(
                &obs(Answers::Running, Identity::Matches, &["P0113 (7E8)"]),
                &truck
            ),
            Rung::Prevention
        );
        // silent in the truck: an OBD retry; on the bench: BOOT; on the bench after rung 3: board level
        assert_eq!(
            rung(&obs(Answers::Silent, Identity::Unknown, &[]), &truck),
            Rung::Retry
        );
        assert_eq!(
            rung(&obs(Answers::Silent, Identity::Unknown, &[]), &bench_ctx()),
            Rung::BenchBoot
        );
        let tried = Context {
            bench_tried: true,
            ..bench_ctx()
        };
        let board = advise(&obs(Answers::Silent, Identity::Unknown, &[]), &tried);
        assert_eq!(board.rung, Rung::BoardLevel);
        assert!(
            board.steps[0].contains("none is known for Gen2")
                || board.steps[0].contains("no board-level"),
            "{board:?}"
        );
        // a replacement: another VIN, or B2799, is Toyota's route
        assert_eq!(
            rung(
                &obs(Answers::Running, Identity::VinDiffers, &["B2799 (7E0)"]),
                &truck
            ),
            Rung::Replacement
        );
        // the truck's own ECM with a stale B2799 is a diagnosis; after a swap it is Toyota's registration
        assert_eq!(
            rung(
                &obs(Answers::Running, Identity::Matches, &["B2799 (7E0)"]),
                &truck
            ),
            Rung::Prevention
        );
        assert_eq!(
            rung(
                &obs(Answers::Running, Identity::Matches, &["B2799 (7E0)"]),
                &Context {
                    after_swap: true,
                    ..truck
                }
            ),
            Rung::Replacement
        );
        let said = advise(&obs(Answers::Running, Identity::VinDiffers, &[]), &truck)
            .lines()
            .join("\n");
        assert!(
            said.contains("Procedure F") || said.contains("registered keys"),
            "{said}"
        );
    }

    /// A stand-in adapter whose ECM never answers: every request times out, and the adapter answers its own voltage
    /// (`alive`) or not.
    struct Mute {
        alive: bool,
    }

    impl crate::link::Link for Mute {
        fn request(&mut self, _: &[u8]) -> Result<Vec<crate::elm::Answer>, ObdError> {
            Err(ObdError::Timeout("0100".into()))
        }
        fn request_to(
            &mut self,
            _: u32,
            _: u32,
            _: &[u8],
        ) -> Result<Vec<crate::elm::Answer>, ObdError> {
            Err(ObdError::Timeout("ATSH7E0".into()))
        }
        fn protocol(&self) -> crate::elm::Protocol {
            crate::elm::Protocol::Can11At500
        }
        fn adapter(&self) -> String {
            "mute".into()
        }
        fn voltage(&mut self) -> Option<f64> {
            self.alive.then_some(12.6)
        }
    }

    #[test]
    fn a_timeout_with_an_adapter_that_still_answers_is_a_silent_ecu_not_a_dropped_link() {
        let mut l = ReadLink::new(Box::new(Mute { alive: true }), &[]);
        let obs = observe(&mut l, &expected());
        assert!(!obs.link_lost, "{obs:?}");
        assert_eq!(obs.answers, Answers::Silent);
        assert_eq!(advise(&obs, &bench_ctx()).rung, Rung::BenchBoot);
        let mut l = ReadLink::new(Box::new(Mute { alive: false }), &[]);
        assert!(observe(&mut l, &expected()).link_lost);
    }

    #[test]
    fn an_ecm_with_a_blank_vin_is_not_the_trucks() {
        let (mut link, _) = rig("vin=blank");
        // calibration IDs come back but no VIN: with a VIN expected that is not a match
        let obs = observe(&mut link, &expected());
        assert_eq!(obs.answers, Answers::Running, "{obs:?}");
        assert_eq!(obs.identity, Identity::VinDiffers, "{obs:?}");
        // with no VIN expected, there is nothing to compare it with
        let want = Expected {
            vin: None,
            ..expected()
        };
        assert_eq!(observe(&mut link, &want).identity, Identity::Matches);
    }

    #[test]
    fn the_advice_never_names_what_is_never_done() {
        use Answers::*;
        let mut all = String::new();
        for answers in [Silent, ProgrammingOnly, Running] {
            for identity in [
                Identity::Matches,
                Identity::VinDiffers,
                Identity::CalibrationDiffers,
                Identity::Unknown,
            ] {
                for ctx in [
                    Context::default(),
                    bench_ctx(),
                    Context {
                        bench_tried: true,
                        ..bench_ctx()
                    },
                ] {
                    let o = Observation {
                        link_lost: false,
                        answers,
                        identity,
                        codes: vec!["B2799 (7E0)".into()],
                    };
                    all += &advise(&o, &ctx).lines().join("\n");
                }
            }
        }
        let all = all.to_lowercase();
        for banned in [
            "virginiz",
            "bypass the immobilizer",
            "donor's image",
            "immobilizer data",
            "key learning",
        ] {
            // the closing sentence says what is never done; a step never tells me to do it
            for line in all.lines().filter(|l| l.contains("  do:")) {
                assert!(!line.contains(banned), "{line}");
            }
        }
    }

    #[test]
    fn the_advisor_sends_only_reads() {
        let (mut link, _) = rig("fault=sag");
        let _ = observe(&mut link, &expected());
        assert!(!link.sent().is_empty());
        for (_, d) in link.sent() {
            assert!(crate::ecuswap::allowed(d), "{d:02X?}");
            assert!(!crate::lock::changes_vehicle(d), "{d:02X?}");
        }
        // a working link is not one that dropped
        let mut l = ReadLink::new(
            Box::new(Elm::connect(Box::new(SimCar::bench(Bench::default()))).unwrap()),
            &[],
        );
        assert!(!observe(&mut l, &expected()).link_lost);
    }
}
