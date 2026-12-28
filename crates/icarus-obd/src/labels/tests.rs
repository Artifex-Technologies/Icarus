use super::*;
use crate::TestDir;

const DT: f64 = 0.2;
const N: usize = 600;

/// A simulated drive of two minutes: the engine is off for the first ten seconds, then idles and is revved; the vehicle
/// pulls away after thirty. Everything a field below is made from is known.
struct Drive {
    t: Vec<f64>,
    rpm: Vec<f64>,
    kmh: Vec<f64>,
    coolant: Vec<f64>,
    volts: Vec<f64>,
    load: Vec<f64>,
    map: Vec<f64>,
}

fn drive() -> Drive {
    let t: Vec<f64> = (0..N).map(|i| i as f64 * DT).collect();
    let rpm = t
        .iter()
        .map(|t| {
            if *t < 10.0 {
                0.0
            } else {
                800.0 + 1200.0 * (t / 7.0).sin().powi(2) + 20.0 * (t * 3.1).sin()
            }
        })
        .collect();
    let kmh = t
        .iter()
        .map(|t| {
            if *t < 30.0 {
                0.0
            } else {
                ((t - 30.0) * 1.1).min(90.0)
            }
        })
        .collect();
    let coolant = t.iter().map(|t| 55.0 + 35.0 * (t / 120.0)).collect();
    let volts = t
        .iter()
        .map(|t| {
            if *t < 10.0 {
                12.4
            } else {
                13.8 + 0.4 * (t / 5.0).sin()
            }
        })
        .collect();
    let load = t
        .iter()
        .map(|t| 20.0 + 40.0 * (t / 9.0).sin().abs())
        .collect();
    let map = t
        .iter()
        .map(|t| 35.0 + 60.0 * (t / 11.0).sin().abs())
        .collect();
    Drive {
        t,
        rpm,
        kmh,
        coolant,
        volts,
        load,
        map,
    }
}

impl Drive {
    fn series(&self, v: &[f64]) -> Series {
        Series {
            t: self.t.clone(),
            v: v.to_vec(),
        }
    }
    fn refs(&self) -> Vec<(u8, Series)> {
        vec![
            (0x0C, self.series(&self.rpm)),
            (0x0D, self.series(&self.kmh)),
            (0x05, self.series(&self.coolant)),
            (0x42, self.series(&self.volts)),
            (0x11, self.series(&self.load)),
            (0x0B, self.series(&self.map)),
        ]
    }
    fn field(&self, f: impl Fn(usize) -> f64) -> Series {
        Series {
            t: self.t.clone(),
            v: (0..N).map(f).collect(),
        }
    }
}

fn first(raw: &Series, d: &Drive) -> ScalingGuess {
    let g = guess_scalings(raw, &d.refs());
    assert!(!g.is_empty(), "no scaling fits");
    g[0].clone()
}

#[test]
fn counters_totals_constants_and_engine_linked_fields_get_their_kind() {
    let d = drive();
    let rpm = d.series(&d.rpm);
    let kind = |s: &Series| features(s, Some(&rpm), None).unwrap();
    // a counter that wraps at 16, changing by 1 every sample
    let counter = d.field(|i| (i % 16) as f64);
    let f = kind(&counter);
    assert_eq!(f.kind(), Kind::Counter { wraps: true });
    assert_eq!(f.counter.unwrap().step, 1.0);
    // a counter that does not wrap in the time seen
    let short = d.field(|i| (i / 10) as f64);
    assert_eq!(kind(&short).kind(), Kind::Counter { wraps: false });
    // a total: only rises, by uneven steps
    let total = d.field(|i| (i * i) as f64 / 50.0);
    assert_eq!(kind(&total).kind(), Kind::Total(Way::Rising));
    assert_eq!(kind(&total).monotone, Some(Way::Rising));
    // a constant
    assert_eq!(kind(&d.field(|_| 7.0)).kind(), Kind::Constant);
    // zero with the engine off, and moving once it runs
    let linked = d.field(|i| d.rpm[i] / 25.0);
    let f = kind(&linked);
    assert_eq!(f.zero_when_off, Some(true));
    assert_eq!(f.kind(), Kind::EngineLinked);
    // the road speed is zero with the engine off too, and at every stop: not that
    let speed = d.field(|i| d.kmh[i]);
    assert_eq!(kind(&speed).zero_when_off, Some(false));
    // a field the engine off leaves alone is not that
    let steady = d.field(|i| 40.0 + (i as f64 / 9.0).sin() * 5.0);
    assert_eq!(kind(&steady).zero_when_off, Some(false));
    // too few samples say nothing
    assert!(features(&Series::new(&[(0.0, 1.0); 5]), None, None).is_none());
}

#[test]
fn the_lag_at_which_a_field_follows_a_standard_value_is_found() {
    let d = drive();
    // the field is engine speed, 0.4 s late
    let late = d.field(|i| if i >= 2 { d.rpm[i - 2] / 2.0 } else { 0.0 });
    let f = features(&late, None, Some(&d.series(&d.rpm))).unwrap();
    let l = f.lagged.unwrap();
    assert!((l.lag - 0.4).abs() < 0.11, "{l:?}");
    assert!(l.r > 0.99, "{l:?}");
    assert_eq!(f.kind(), Kind::Follows);
}

#[test]
fn scalings_are_checked_against_the_standard_values() {
    let d = drive();
    let g = first(&d.field(|i| (d.rpm[i] * 4.0).round()), &d);
    assert_eq!((g.scaling, g.pid, g.unit), ("x/4", 0x0C, "rpm"));
    let g = first(&d.field(|i| (d.coolant[i] + 40.0).round()), &d);
    assert_eq!((g.scaling, g.pid, g.unit), ("x-40", 0x05, "°C"));
    // the same temperature kept in degrees F with the same offset
    let g = first(&d.field(|i| (d.coolant[i] * 1.8 + 32.0 + 40.0).round()), &d);
    assert_eq!((g.scaling, g.pid, g.unit), ("x-40", 0x05, "°F"));
    // road speed in km/h and in mph
    let g = first(&d.field(|i| d.kmh[i].round()), &d);
    assert_eq!((g.scaling, g.pid), ("x", 0x0D));
    let g = first(&d.field(|i| (d.kmh[i] * 0.621_371).round()), &d);
    assert_eq!((g.scaling, g.pid, g.unit), ("x", 0x0D, "mph"));
    // volts in millivolts and in tenths
    let g = first(&d.field(|i| (d.volts[i] * 1000.0).round()), &d);
    assert_eq!((g.scaling, g.pid), ("x/1000", 0x42));
    let g = first(&d.field(|i| (d.volts[i] * 10.0).round()), &d);
    assert_eq!((g.scaling, g.pid), ("x/10", 0x42));
    // percent as a byte
    let g = first(&d.field(|i| (d.load[i] * 2.55).round()), &d);
    assert_eq!((g.scaling, g.pid, g.unit), ("x/2.55", 0x11, "%"));
    // kPa shown as psi, in tenths
    let g = first(&d.field(|i| (d.map[i] * 0.145_038 * 10.0).round()), &d);
    assert_eq!((g.scaling, g.pid, g.unit), ("x/10", 0x0B, "psi"));
    // a counter fits none
    assert!(guess_scalings(&d.field(|i| (i % 16) as f64), &d.refs()).is_empty());
    // a standard value that never moves proves nothing
    let flat = vec![(0x0C, d.series(&vec![800.0; N]))];
    assert!(guess_scalings(&d.field(|_| 3200.0), &flat).is_empty());
}

#[test]
fn proposals_carry_their_evidence_and_are_stored_unverified_outside_the_repository() {
    let d = drive();
    let rpm = d.series(&d.rpm);
    let raw = d.field(|i| (d.rpm[i] * 4.0).round());
    let f = features(&raw, Some(&rpm), Some(&rpm)).unwrap();
    let mut props = propose("7E0 221F06 bytes 1-2", &f, &guess_scalings(&raw, &d.refs()));
    props.extend(propose(
        "7E0 221F06 byte 3",
        &features(&d.field(|i| (i % 16) as f64), None, None).unwrap(),
        &[],
    ));
    assert_eq!(props.len(), 2);
    assert_eq!(props[0].what, "engine speed");
    assert_eq!(props[0].scaling.as_deref(), Some("x/4"));
    assert!(
        props[0].evidence[0].contains("standard value 0C"),
        "{:?}",
        props[0]
    );
    assert_eq!(props[1].what, "message counter");
    assert!(props.iter().all(|p| p.status == "unverified"));
    let dir = TestDir::new("proposals");
    let stored = store_in(dir.path(), "bench-drive", &props).unwrap();
    assert!(stored.path.starts_with(dir.path()));
    assert_eq!((stored.kept, stored.confirmed), (2, 0));
    let back = load_in(dir.path(), "bench-drive").unwrap();
    assert_eq!(back, props);
    // storing again replaces the same proposal and keeps the others
    store_in(dir.path(), "bench-drive", &props[..1]).unwrap();
    assert_eq!(load_in(dir.path(), "bench-drive").unwrap().len(), 2);
    // never marked verified here, never in a repository, never under a name that leaves the folder
    let mut verified = props[0].clone();
    verified.status = "verified".into();
    assert!(store_in(dir.path(), "x", &[verified]).is_err());
    assert!(store_in(dir.path(), "../x", &props).is_err());
    let repo = TestDir::new("proposals-repo");
    std::fs::create_dir(repo.path().join(".git")).unwrap();
    let e = store_in(&repo.path().join("proposals"), "x", &props).unwrap_err();
    assert!(!e.is_empty());
    assert!(!repo.path().join("proposals").exists());
    // the default place is the state folder of the test's own home
    assert!(proposals_dir().unwrap().ends_with("icarus/proposals"));
}

#[test]
fn the_checklist_screen_is_locked_while_speed_is_above_zero_or_unreadable() {
    assert!(!Checklist::locked(Some(0.0)));
    assert!(Checklist::locked(Some(0.5)));
    assert!(Checklist::locked(Some(60.0)));
    assert!(Checklist::locked(None), "a speed nobody can read is not 0");
    let step = |name: &str| STEPS.iter().position(|s| s.mark == name).unwrap();
    let mut c = Checklist::default();
    // parked: anyone may mark anything
    c.enter(step("park"), 1.0, Who::Driver, Some(0.0)).unwrap();
    c.enter(step("drive"), 4.0, Who::Driver, Some(0.0)).unwrap();
    // moving: the driver's screen is locked, a passenger marks what can be marked in motion
    assert!(c
        .enter(step("brake"), 40.0, Who::Driver, Some(30.0))
        .unwrap_err()
        .contains("locked"));
    assert!(c
        .enter(step("brake"), 40.0, Who::Driver, None)
        .unwrap_err()
        .contains("locked"));
    c.enter(step("brake"), 41.0, Who::Passenger, Some(30.0))
        .unwrap();
    // a shift is for a standing vehicle, whoever asks
    assert!(c
        .enter(step("reverse"), 42.0, Who::Passenger, Some(30.0))
        .is_err());
    // afterward from the timeline
    c.add_afterward(step("left turn signal"), 55.5).unwrap();
    assert!(c.marks.last().unwrap().afterward);
    assert_eq!(c.marks.len(), 4);
    assert_eq!(
        c.for_naming()
            .iter()
            .map(|m| m.1.as_str())
            .collect::<Vec<_>>(),
        ["park", "drive", "brake", "left turn signal"]
    );
    // the shifts name the safety conditions
    for s in STEPS.iter().filter(|s| s.words.starts_with("shift")) {
        assert!(
            s.words.contains("foot on the brake")
                && s.words.contains("parking brake")
                && s.words.contains("chocked")
        );
    }
}

const DBC: &str = "VERSION \"\"\n\nBO_ 416 ENGINE_DATA: 8 XXX\n SG_ RPM : 7|16@0+ (0.25,0) [0|8000] \"rpm\" XXX\n SG_ COUNTER : 55|4@0+ (1,0) [0|15] \"\" XXX\n\nBO_ 1024 OTHER: 8 XXX\n SG_ A : 0|8@1+ (1,0) [0|255] \"\" XXX\n";

fn frames(d: &Drive) -> Vec<Frame> {
    (0..N)
        .map(|i| {
            let raw = (d.rpm[i] * 4.0).round() as u16;
            let [hi, lo] = raw.to_be_bytes();
            Frame {
                t: d.t[i],
                id: 416,
                data: vec![hi, lo, 0, 0, 0, 0, ((i % 16) as u8) << 4, 0],
            }
        })
        .collect()
}

#[test]
fn a_dbc_is_read_only_from_my_own_copy_after_its_license_is_checked() {
    let dir = TestDir::new("dbc");
    let file = dir.path().join("toyota_test.dbc");
    std::fs::write(&file, DBC).unwrap();
    // no license: not read
    let e = load_dbc(&file).unwrap_err();
    assert!(e.contains("license"), "{e}");
    // a license file that does not name the project proves nothing about this file
    std::fs::write(
        dir.path().join("LICENSE"),
        "MIT License\n\nPermission is hereby granted, free of charge, to any person obtaining a copy\n",
    )
    .unwrap();
    assert!(load_dbc(&file).is_err());
    std::fs::write(
        dir.path().join("LICENSE"),
        "MIT License\n\nCopyright (c) opendbc\n\nPermission is hereby granted, free of charge, to any person obtaining a copy\n",
    )
    .unwrap();
    let dbc = load_dbc(&file).unwrap();
    assert_eq!(dbc.license, "MIT");
    // the name and the hash, never the folder
    assert_eq!(dbc.file, "toyota_test.dbc");
    assert_eq!(dbc.sha256.len(), 64);
    assert_eq!(dbc.messages.len(), 2);
    assert_eq!(dbc.messages[0].signals.len(), 2);
    // a copy inside a repository is refused, license or no
    let repo = TestDir::new("dbc-repo");
    std::fs::create_dir(repo.path().join(".git")).unwrap();
    std::fs::write(repo.path().join("a.dbc"), DBC).unwrap();
    std::fs::write(
        repo.path().join("LICENSE"),
        "MIT License\nPermission is hereby granted, free of charge",
    )
    .unwrap();
    assert!(load_dbc(&repo.path().join("a.dbc")).is_err());
    // an unknown license is refused too
    let odd = TestDir::new("dbc-odd");
    std::fs::write(
        odd.path().join("a.dbc"),
        format!("// all rights reserved\n{DBC}"),
    )
    .unwrap();
    assert!(load_dbc(&odd.path().join("a.dbc")).is_err());
}

#[test]
fn a_proposal_from_a_dbc_names_that_file_and_is_never_in_a_profile() {
    let d = drive();
    let dir = TestDir::new("dbc-proposal");
    let file = dir.path().join("opendbc_toyota.dbc");
    std::fs::write(&file, DBC).unwrap();
    std::fs::write(
        dir.path().join("LICENSE"),
        "MIT License\n\nCopyright (c) opendbc\n\nPermission is hereby granted, free of charge, to any person",
    )
    .unwrap();
    let dbc = load_dbc(&file).unwrap();
    let profiles_before = crate::vehicles::builtin();
    let props = map_frames(&frames(&d), &d.refs(), Some(&dbc));
    let rpm: Vec<&Proposal> = props
        .iter()
        .filter(|p| p.place.contains("signal RPM"))
        .collect();
    assert_eq!(rpm.len(), 1, "{props:#?}");
    assert!(
        rpm[0].source.contains("opendbc_toyota.dbc") && rpm[0].source.contains(&dbc.sha256),
        "{}",
        rpm[0].source
    );
    // no folder, so no home folder or user name, in what is stored
    let folder = dir.path().display().to_string();
    assert!(!rpm[0].source.contains(&folder), "{}", rpm[0].source);
    assert!(rpm[0].source.contains("license MIT"));
    assert_eq!(rpm[0].status, "unverified");
    assert_eq!(rpm[0].unit, "rpm");
    // nothing from it reached the built-in profiles
    let after = crate::vehicles::builtin();
    assert_eq!(profiles_before.len(), after.len());
    for (a, b) in profiles_before.iter().zip(&after) {
        assert_eq!(a.modules.len(), b.modules.len(), "{}", a.id);
    }
    // it is stored outside the repository, as every proposal is, with its source
    let out = TestDir::new("dbc-store");
    store_in(out.path(), "dbc", &props).unwrap();
    let stored = std::fs::read_to_string(out.path().join("dbc.toml")).unwrap();
    assert!(stored.contains("opendbc_toyota.dbc") && stored.contains("unverified"));
    // without the file the same frames give proposals that do not name one
    let blind = map_frames(&frames(&d), &d.refs(), None);
    assert!(blind.iter().all(|p| !p.source.contains("DBC")));
    assert!(blind
        .iter()
        .any(|p| p.what == "engine speed" && p.place.contains("bytes 0-1")));
    assert!(blind.iter().any(|p| p.what == "message counter"));
}

#[test]
fn a_motorola_and_an_intel_signal_are_read_from_their_bits() {
    let msgs = parse_dbc(DBC);
    let rpm = &msgs[0].signals[0];
    assert!(rpm.big_endian);
    assert_eq!(rpm.value(&[0x0F, 0xA0, 0, 0, 0, 0, 0, 0]), Some(1000.0));
    let c = &msgs[0].signals[1];
    assert_eq!(c.value(&[0, 0, 0, 0, 0, 0, 0xA0, 0]), Some(10.0));
    let a = &msgs[1].signals[0];
    assert!(!a.big_endian);
    assert_eq!(a.value(&[0x2A, 0, 0, 0, 0, 0, 0, 0]), Some(42.0));
    assert_eq!(a.value(&[]), None);
}

#[test]
fn a_license_is_matched_whole_and_only_where_it_belongs_to_the_file() {
    // identifiers match whole: "permit" and "limited" are not MIT
    for odd in [
        "// SPDX-License-Identifier: permit-all",
        "// SPDX-License-Identifier: limited-use",
        "// SPDX-License-Identifier: MIT-like-custom",
    ] {
        let dir = TestDir::new("dbc-spdx");
        let file = dir.path().join("a.dbc");
        std::fs::write(&file, format!("{odd}\n{DBC}")).unwrap();
        assert!(dbc_license(&file).is_err(), "{odd}");
    }
    let dir = TestDir::new("dbc-spdx-ok");
    let file = dir.path().join("a.dbc");
    std::fs::write(&file, format!("// SPDX-License-Identifier: MIT\n{DBC}")).unwrap();
    assert_eq!(dbc_license(&file).unwrap(), "MIT");
    std::fs::write(
        &file,
        format!("// SPDX-License-Identifier: GPL-3.0-or-later\n{DBC}"),
    )
    .unwrap();
    assert!(dbc_license(&file).unwrap().contains("copyleft"));
    // a license file above counts only up to the project's root, and only when it names the project
    let top = TestDir::new("dbc-tree");
    let deep = top.path().join("opendbc").join("opendbc").join("dbc");
    std::fs::create_dir_all(&deep).unwrap();
    std::fs::write(deep.join("a.dbc"), DBC).unwrap();
    std::fs::write(
        top.path().join("opendbc").join("LICENSE"),
        "MIT License\nopendbc\nPermission is hereby granted, free of charge",
    )
    .unwrap();
    assert_eq!(dbc_license(&deep.join("a.dbc")).unwrap(), "MIT");
    // an unrelated folder's license file above a download is not looked at
    let down = top.path().join("Downloads").join("stuff");
    std::fs::create_dir_all(&down).unwrap();
    std::fs::write(down.join("a.dbc"), DBC).unwrap();
    std::fs::write(
        top.path().join("Downloads").join("LICENSE"),
        "MIT License\nopendbc\nPermission is hereby granted, free of charge",
    )
    .unwrap();
    assert!(dbc_license(&down.join("a.dbc")).is_err());
}

/// ICA-129: the bytes of an unnamed request, read over a drive with known fields, get the right kind and scaling, and a
/// byte a named value covers is left alone.
#[test]
fn the_bytes_of_an_unnamed_request_get_their_kind_and_scaling() {
    let d = drive();
    // bytes 0-1 are engine speed as x/4, byte 2 a counter of 16, byte 3 coolant as x-40 (named: left out)
    let reads: Vec<(f64, Vec<u8>)> = (0..N)
        .map(|i| {
            let rpm = (d.rpm[i] * 4.0) as u16;
            (
                d.t[i],
                vec![
                    (rpm >> 8) as u8,
                    (rpm & 0xFF) as u8,
                    (i % 16) as u8,
                    (d.coolant[i] + 40.0) as u8,
                ],
            )
        })
        .collect();
    let refs = d.refs();
    let props = label_reads("7E0 22 1F06", &[(3, 1)], &reads, &refs);
    let at = |place: &str| props.iter().find(|p| p.place.ends_with(place));
    let rpm = at("bytes 0-1").expect("engine speed");
    assert_eq!(rpm.what, "engine speed");
    assert_eq!(rpm.scaling.as_deref(), Some("x/4"));
    assert_eq!(rpm.status, UNVERIFIED);
    assert_eq!(at("byte 2").unwrap().what, "message counter");
    assert!(props.iter().all(|p| !p.place.ends_with("byte 3")));
    let again = refs_of(&[(0x0C, vec![(0.0, 1.0)])]);
    assert_eq!(again[0].1.len(), 1);
}

/// ICA-278: a value that changed only a few times has moved one way by chance, and is no total or level.
#[test]
fn a_value_that_changed_a_few_times_is_no_total() {
    let d = drive();
    // `n` changes, all upward, by uneven steps
    let steps =
        |n: usize| d.field(|i| [0, 3, 5, 9, 10, 16, 18, 25][(i * (n + 1) / N).min(n)] as f64);
    let few = features(&steps(MIN_CHANGES - 1), None, None).unwrap();
    assert_eq!((few.changes, few.monotone), (MIN_CHANGES - 1, None));
    assert_eq!(few.kind(), Kind::Analog);
    assert!(propose("7E0 22 1F06 byte 0", &few, &[]).is_empty());
    let enough = features(&steps(MIN_CHANGES), None, None).unwrap();
    assert_eq!(enough.kind(), Kind::Total(Way::Rising));
}

/// ICA-278: bytes that overlap are proposed once, as what says it all: a two-byte number wherever it begins, else the one
/// byte that moves. The numbers are made up; the layout is like the ones my truck answered with.
#[test]
fn overlapping_bytes_are_proposed_once() {
    let d = drive();
    let read = |i: usize| -> Vec<u8> {
        let seconds = (100 + i * 7 + i % 3) as u16;
        let rpm = (d.rpm[i] * 4.0) as u16;
        let k = i * 30 / N;
        let level = (20 + k + k / 3) as u8;
        vec![
            9,                    // 0: never moves
            (seconds >> 8) as u8, // 1-2: a count of seconds, on an odd byte
            seconds as u8,
            0,                                  // 3: never moves
            (d.coolant[i] + 40.0) as u8,        // 4: coolant temperature
            (i % 16) as u8,                     // 5: a message counter
            ((i * i * 7 + i * 13) % 251) as u8, // 6: noise
            (rpm >> 8) as u8,                   // 7-8: engine speed
            rpm as u8,
            level,                  // 9: a level
            level.wrapping_mul(91), // 10: moves only when the level does
            u8::from(i > N / 2),    // 11: changed once
        ]
    };
    let reads: Vec<(f64, Vec<u8>)> = (0..N).map(|i| (d.t[i], read(i))).collect();
    let props = label_reads("700 22 107B", &[], &reads, &d.refs());
    let got: Vec<(&str, &str)> = props
        .iter()
        .map(|p| {
            (
                p.place.strip_prefix("700 22 107B ").unwrap(),
                p.what.as_str(),
            )
        })
        .collect();
    let one_way = "a total or a level that only moves one way";
    assert_eq!(
        got,
        [
            ("bytes 1-2", one_way),
            ("byte 4", "coolant temperature"),
            ("byte 5", "message counter"),
            ("bytes 7-8", "engine speed"),
            ("byte 9", one_way),
        ]
    );
    // the same bytes in a broadcast frame, the first eight of them
    let frames: Vec<Frame> = reads
        .iter()
        .map(|(t, b)| Frame {
            t: *t,
            id: 0x1A0,
            data: b[..8].to_vec(),
        })
        .collect();
    let places: Vec<String> = map_frames(&frames, &d.refs(), None)
        .into_iter()
        .map(|p| p.place)
        .collect();
    assert_eq!(
        places[..3],
        ["CAN 1A0 bytes 1-2", "CAN 1A0 byte 4", "CAN 1A0 byte 5"]
    );
}

/// Every scaling a proposal can name has a layout that gives the same number for every raw value of two bytes.
#[test]
fn every_scaling_has_a_layout_that_gives_the_same_number() {
    for d in SCALINGS {
        let (mul, div, add) = layout(d.name, d.unit).unwrap();
        for raw in 0..=u16::MAX {
            let x = f64::from(raw);
            let (want, got) = ((d.scale)(x), x * mul / div + add);
            assert!(
                (want - got).abs() < 1e-3,
                "{} {}: {raw} is {want}, not {got}",
                d.name,
                d.unit
            );
        }
    }
    assert_eq!(layout("x/4", "rpm"), Some((1.0, 4.0, 0.0)));
    assert_eq!(layout("x/2.55", "%"), Some((1.0, 2.55, 0.0)));
    assert_eq!(layout("x-40", "°C"), Some((1.0, 1.0, -40.0)));
    assert_eq!(layout("x", "mph"), Some((1.0, 1.0, 0.0)));
    assert_eq!(layout("x/4", "°C"), None);
}

#[test]
fn a_place_says_its_module_request_and_bytes() {
    let of = |place: &str| Proposal::new(place, "x", "y", vec![]).field();
    let field = |module: &str, request: &str, byte, bytes| {
        Ok(Field {
            module: module.into(),
            request: request.into(),
            byte,
            bytes,
        })
    };
    assert_eq!(of("7E0 22 1F06 bytes 0-1"), field("7E0", "22 1F06", 0, 2));
    assert_eq!(of("750.2A 21 30 byte 12"), field("750.2A", "21 30", 12, 1));
    for frame in [
        "CAN 1A0 byte 3",
        "CAN 1A0 bytes 2-3",
        "CAN 1A0 signal byte_1",
    ] {
        assert!(
            of(frame).unwrap_err().contains("nothing asks for"),
            "{frame}"
        );
    }
    for none in [
        "7E0 22 1F06",
        "7E0 22 1F06 bytes 3-1",
        "7E0 22 1F06 byte x",
        "7E0 22 1F06 byte 18446744073709551615",
        "7E0 22 1F06 bytes 0-4095",
        "",
    ] {
        assert!(
            of(none).unwrap_err().contains("as Icarus writes one"),
            "{none}"
        );
    }
}

/// A number read in the list stays that proposal's when a later run stores more, a confirmed one stays confirmed, and a file
/// that cannot be read is refused and left as it is.
#[test]
fn kept_proposals_keep_their_numbers_and_their_confirmation() {
    let dir = TestDir::new("proposal-numbers");
    let p = |set: &str, place: &str, r: &str| Proposal {
        set: set.into(),
        ..Proposal::new(place, "engine speed", "a drive", vec![r.into()])
    };
    let truck = |place: &str, r: &str| p("truck", place, r);
    assert!(no_such(dir.path(), "latest").contains("no proposals kept yet"));
    store_in(
        dir.path(),
        "latest",
        &[truck("a", "1"), truck("b", "1"), truck("c", "1")],
    )
    .unwrap();
    for n in [0, 4] {
        let e = get_in(dir.path(), "latest", n).unwrap_err();
        assert!(e.contains("holds 1 to 3"), "{e}");
    }
    let e = get_in(dir.path(), "drive", 1).unwrap_err();
    assert!(e.contains("--store takes latest"), "{e}");
    let done = confirm_in(dir.path(), "latest", 2, "2026-12-23 as RPM in truck").unwrap();
    assert_eq!(done.status, "confirmed 2026-12-23 as RPM in truck");
    // the same request of another vehicle's set is another proposal
    let stored = store_in(
        dir.path(),
        "latest",
        &[
            truck("d", "2"),
            truck("b", "2"),
            truck("a", "2"),
            p("camry", "b", "2"),
        ],
    )
    .unwrap();
    assert_eq!((stored.kept, stored.confirmed), (3, 1));
    let kept = load_in(dir.path(), "latest").unwrap();
    let shown: Vec<(&str, &str, &str)> = kept
        .iter()
        .map(|p| (p.set.as_str(), p.place.as_str(), p.evidence[0].as_str()))
        .collect();
    assert_eq!(
        shown,
        [
            ("truck", "a", "2"),
            ("truck", "b", "1"),
            ("truck", "c", "1"),
            ("truck", "d", "2"),
            ("camry", "b", "2")
        ]
    );
    assert_eq!(kept[1], done);
    assert_eq!(names_in(dir.path()), ["latest"]);
    assert_eq!(load_in(dir.path(), "none"), Ok(vec![]));
    assert!(load_in(dir.path(), "../latest").is_err());
    let file = dir.path().join("latest.toml");
    let named_wrong = std::fs::read_to_string(&file)
        .unwrap()
        .replace("[[proposal]]", "[[proposals]]");
    for text in ["[[proposal]]\nplace = ", &named_wrong] {
        std::fs::write(&file, text).unwrap();
        let e = store_in(dir.path(), "latest", &[truck("a", "3")]).unwrap_err();
        assert!(e.contains("move it away"), "{e}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    }
}

/// ICA-303: a drive read again drops its own unconfirmed proposals it no longer makes, and only those; the numbers stay, and
/// one made again is back.
#[test]
fn a_drive_read_again_drops_what_it_no_longer_makes() {
    let dir = TestDir::new("proposal-again");
    let p = |run: &str, place: &str| Proposal {
        run: run.into(),
        ..Proposal::new(place, "engine speed", "a drive", vec![])
    };
    let all = [
        p("one", "a"),
        p("one", "b"),
        p("two", "c"),
        p("", "d"),
        p("one", "CAN 1A0 byte 3"),
        p("one", "e"),
    ];
    store_in(dir.path(), "latest", &all).unwrap();
    confirm_in(dir.path(), "latest", 2, "today").unwrap();
    let old = |run: &str, frames, found: &[Proposal]| {
        drop_old_in(dir.path(), "latest", run, frames, found).unwrap()
    };
    let dropped = || -> Vec<usize> {
        let kept = load_in(dir.path(), "latest").unwrap();
        (1..=kept.len())
            .filter(|n| kept[n - 1].status == DROPPED)
            .collect()
    };
    let again = [p("one", "e")];
    assert_eq!(old("", true, &[]), 0, "kept before drives were noted");
    assert_eq!(old("one", false, &again), 1);
    store_in(dir.path(), "latest", &again).unwrap();
    assert_eq!(dropped(), [1], "not the confirmed one, nor another drive's");
    assert_eq!(get_in(dir.path(), "latest", 6).unwrap().place, "e");
    assert_eq!(old("one", true, &again), 1, "the frame's, frames read too");
    assert_eq!(dropped(), [1, 5]);
    store_in(dir.path(), "latest", &all[..1]).unwrap();
    assert_eq!(dropped(), [5], "made again");
}

/// ICA-129: the checklist's lock holds for what a command passes: no speed, or a speed above 0, locks the driver's screen.
#[test]
fn a_speed_typed_in_mph_locks_the_checklist_above_zero() {
    assert_eq!(mph_to_kmh("0"), Some(0.0));
    assert!((mph_to_kmh("10").unwrap() - 16.09344).abs() < 1e-6);
    assert_eq!(mph_to_kmh("fast"), None);
    assert_eq!(mph_to_kmh("-3"), None);
    let mut c = Checklist::default();
    assert!(c.enter(0, 1.0, Who::Driver, mph_to_kmh("10")).is_err());
    assert!(c.enter(0, 1.0, Who::Driver, None).is_err());
    assert!(c.enter(0, 1.0, Who::Driver, mph_to_kmh("0")).is_ok());
}
