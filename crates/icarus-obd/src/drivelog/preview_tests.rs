use super::*;
use icarus_core::table::Breakpoints;

fn axis(v: &[f64]) -> Breakpoints {
    Breakpoints::new(v.to_vec()).unwrap()
}

/// A made-up 4 x 4 timing map: columns engine speed, rows load; stock 10 + row + column.
fn stock() -> Map {
    let z = (0..4)
        .map(|r| (0..4).map(|c| 10.0 + (r + c) as f64).collect())
        .collect();
    Map::new(
        axis(&[1000.0, 2000.0, 3000.0, 4000.0]),
        axis(&[20.0, 40.0, 60.0, 80.0]),
        z,
    )
    .unwrap()
}

fn edited(changes: &[(usize, usize, f64)]) -> Map {
    let mut z: Vec<Vec<f64>> = (0..4)
        .map(|r| (0..4).map(|c| stock().value(r, c)).collect())
        .collect();
    for (r, c, v) in changes {
        z[*r][*c] = *v;
    }
    Map::new(stock().x().clone(), stock().y().clone(), z).unwrap()
}

/// Engine speed, load, fuel system status (2 closed loop, 4 open loop) and knock correction.
const LOG: &str = "time_s,\"Engine speed [rpm]\",\"Engine load [%]\",\"Fuel system status\",\"Knock correction [°]\"\n\
    0,1000,20,2,0\n\
    1,2000,40,2,0\n\
    2,2000,40,4,0\n\
    3,3000,60,2,-2\n\
    4,3000,80,2,0\n\
    5,5200,40,2,0\n\
    6,1000,10,2,0\n\
    7,0,0,0,0\n";

fn ask<'a>() -> Ask<'a> {
    Ask {
        x: Some("engine speed"),
        y: Some("engine load"),
        limiter: None,
        limiter_unit: "",
    }
}

fn run(e: &Map, ask: &Ask) -> Preview {
    let s = crate::drivelog::series(LOG).unwrap();
    preview(&s, &stock(), e, "rpm", "%", ask).unwrap()
}

#[test]
fn hit_counts_and_points_past_the_axes() {
    let p = run(&stock(), &ask());
    // the 0 rpm row is left out
    assert_eq!((p.counted, p.stopped, p.outside), (7, 1, 2));
    // load 10 is past the first row and held in it, with the 1000 rpm / 20 % reading
    assert_eq!(p.hits[0][0], 2);
    assert_eq!(p.hits[1][1], 2);
    assert_eq!(p.hits[1][3], 1, "5200 rpm is held in the last column");
    assert!(p.flags.iter().any(|f| matches!(
        f,
        Flag::OutsideAxes {
            axis: "x",
            before: 0,
            after: 1
        }
    )));
    assert!(p.flags.iter().any(|f| matches!(
        f,
        Flag::OutsideAxes {
            axis: "y",
            before: 1,
            after: 0
        }
    )));
    assert_eq!(p.top_rpm, Some(5200.0));
}

#[test]
fn an_unedited_map_flags_nothing_about_cells() {
    let p = run(&stock(), &ask());
    assert!(p
        .flags
        .iter()
        .all(|f| matches!(f, Flag::OutsideAxes { .. })));
}

#[test]
fn edited_cells_never_visited_are_flagged() {
    // (row 20 %, column 3000 rpm) has no point near it
    let p = run(&edited(&[(0, 2, 11.5)]), &ask());
    assert!(p
        .flags
        .iter()
        .any(|f| matches!(f, Flag::Unvisited { at: (0, 2), .. })));
    let p = run(&edited(&[(0, 0, 10.2)]), &ask());
    assert!(!p.flags.iter().any(|f| matches!(f, Flag::Unvisited { .. })));
}

#[test]
fn a_large_change_is_flagged_and_a_small_one_is_not() {
    let p = run(&edited(&[(1, 1, 14.0), (0, 0, 10.2)]), &ask());
    assert!(p
        .flags
        .iter()
        .any(|f| matches!(f, Flag::LargeChange { at: (1, 1), .. })));
    assert!(!p
        .flags
        .iter()
        .any(|f| matches!(f, Flag::LargeChange { at: (0, 0), .. })));
}

#[test]
fn a_jump_between_neighbors_is_flagged() {
    let p = run(&edited(&[(1, 1, 16.0)]), &ask());
    assert!(
        p.flags.iter().any(|f| matches!(f, Flag::Jump { .. })),
        "{:?}",
        p.flags
    );
    let p = run(&edited(&[(1, 1, 12.5)]), &ask());
    assert!(!p.flags.iter().any(|f| matches!(f, Flag::Jump { .. })));
}

#[test]
fn a_limiter_raised_past_every_logged_rpm_is_flagged() {
    let mut a = ask();
    a.limiter = Some(Limiter {
        stock: 5000.0,
        edited: 6200.0,
    });
    let p = run(&stock(), &a);
    assert!(p
        .flags
        .iter()
        .any(|f| matches!(f, Flag::LimiterPastLog { top, .. } if *top == 5200.0)));
    // raised, but to a speed the drive reached; lowered
    for l in [(5000.0, 5100.0), (5000.0, 4000.0)] {
        a.limiter = Some(Limiter {
            stock: l.0,
            edited: l.1,
        });
        let p = run(&stock(), &a);
        assert!(!p
            .flags
            .iter()
            .any(|f| matches!(f, Flag::LimiterPastLog { .. })));
    }
}

#[test]
fn cells_backed_by_open_loop_knock_or_high_load_points_are_flagged() {
    let p = run(&edited(&[(1, 1, 12.5), (2, 2, 13.5), (3, 2, 14.5)]), &ask());
    let has = |at: At, w: Why| {
        p.flags
            .iter()
            .any(|f| matches!(f, Flag::Backing { at: a, why, .. } if *a == at && *why == w))
    };
    assert!(has((1, 1), Why::OpenLoop), "{:?}", p.flags);
    assert!(has((2, 2), Why::Knock));
    assert!(has((3, 2), Why::HighLoad));
    assert!(!has((1, 1), Why::Knock));
}

#[test]
fn a_unit_mismatch_is_refused_and_a_missing_column_is_said() {
    let s = crate::drivelog::series(
        "time_s,\"Engine speed [rpm]\",\"Vehicle speed [km/h]\"\n0,1000,10\n1,2000,20\n",
    )
    .unwrap();
    let a = Ask {
        x: Some("engine speed"),
        y: Some("vehicle speed"),
        limiter: None,
        limiter_unit: "",
    };
    let e = preview(&s, &stock(), &stock(), "rpm", "%", &a).unwrap_err();
    assert!(e.contains("nothing is converted"), "{e}");
    let p = preview(&s, &stock(), &stock(), "rpm", "km/h", &a).unwrap();
    assert_eq!(p.unchecked.len(), 3);
}

#[test]
fn axes_must_match_and_columns_must_be_mapped() {
    let s = crate::drivelog::series(LOG).unwrap();
    let other = Map::curve(axis(&[1.0, 2.0]), vec![1.0, 2.0]).unwrap();
    assert!(preview(&s, &stock(), &other, "", "", &ask()).is_err());
    let e = preview(&s, &stock(), &stock(), "rpm", "%", &Ask::default()).unwrap_err();
    assert!(e.contains("--map x=COLUMN"), "{e}");
}

#[test]
fn the_words_say_what_it_is() {
    let p = run(&edited(&[(0, 2, 11.5)]), &ask());
    let x: Vec<String> = ["1000", "2000", "3000", "4000"].map(String::from).into();
    let y: Vec<String> = ["20", "40", "60", "80"].map(String::from).into();
    let w = words(
        "a drive",
        "Timing",
        &p,
        &x,
        &y,
        ["Engine speed [rpm]", "Engine load [%]"],
        ["rpm", "%"],
    );
    assert!(w.contains("not an engine simulation"));
    assert!(w.contains("Never visited"));
    assert!(w.contains("## Points in each cell"));
}

#[test]
fn unit_spellings_agree_and_a_missing_unit_is_said() {
    assert!(units_agree("Engine speed [RPM]", "rev/min"));
    assert!(units_agree("Intake temp [°F]", "degF"));
    assert!(units_agree("Engine load [percent]", "%"));
    assert!(!units_agree("Engine speed [rpm]", "km/h"));
    // no unit in the column's name: mapped, but said to be unchecked
    let s = crate::drivelog::series("time_s,RPM_col,\"Engine load [%]\"\n0,1000,20\n1,2000,40\n")
        .unwrap();
    let a = Ask {
        x: Some("RPM_col"),
        y: Some("engine load"),
        limiter: None,
        limiter_unit: "",
    };
    let p = preview(&s, &stock(), &stock(), "km/h", "%", &a).unwrap();
    assert!(
        p.unchecked.iter().any(|u| u.contains("RPM_col")),
        "{:?}",
        p.unchecked
    );
    // an axis with no unit in the definition
    let p = preview(&s, &stock(), &stock(), "", "", &ask_for("RPM_col")).unwrap();
    assert!(p.unchecked.iter().any(|u| u.contains("the x column")));
}

fn ask_for(x: &str) -> Ask<'_> {
    Ask {
        x: Some(x),
        y: Some("engine load"),
        limiter: None,
        limiter_unit: "",
    }
}

#[test]
fn the_real_column_is_picked_over_a_lookalike_and_an_empty_one_is_said() {
    let s = crate::drivelog::series(
        "time_s,\"Engine speed target [rpm]\",\"Knock sensor [V]\",\"Engine speed [rpm]\",\"Engine load [%]\",\"Knock correction [°]\"\n\
         0,9000,0.5,1000,20,\n1,9000,0.5,2000,40,\n",
    )
    .unwrap();
    let a = Ask {
        x: Some("Engine speed [rpm]"),
        y: Some("engine load"),
        limiter: None,
        limiter_unit: "",
    };
    let p = preview(&s, &stock(), &stock(), "rpm", "%", &a).unwrap();
    assert_eq!(p.top_rpm, Some(2000.0), "not the target column's 9000");
    assert!(
        p.unchecked
            .iter()
            .any(|u| u.contains("Knock correction") && u.contains("no readings")),
        "{:?}",
        p.unchecked
    );
}

#[test]
fn a_limiter_in_another_unit_is_not_compared_to_rpm() {
    let mut a = ask();
    a.limiter = Some(Limiter {
        stock: 5000.0,
        edited: 6200.0,
    });
    a.limiter_unit = "km/h";
    let p = run(&stock(), &a);
    assert!(!p
        .flags
        .iter()
        .any(|f| matches!(f, Flag::LimiterPastLog { .. })));
    assert!(p.unchecked.iter().any(|u| u.contains("limiter")));
    a.limiter_unit = "RPM";
    assert!(run(&stock(), &a)
        .flags
        .iter()
        .any(|f| matches!(f, Flag::LimiterPastLog { .. })));
}

#[test]
fn points_past_an_end_count_only_where_the_other_axis_has_a_reading() {
    // 5200 rpm is past the end, but its load is blank: missing, not outside
    let s = crate::drivelog::series(
        "time_s,\"Engine speed [rpm]\",\"Engine load [%]\"\n0,1000,20\n1,5200,\n2,5200,40\n",
    )
    .unwrap();
    let p = preview(&s, &stock(), &stock(), "rpm", "%", &ask()).unwrap();
    assert_eq!((p.outside, p.missing), (1, 1));
    assert!(p.flags.iter().any(|f| matches!(
        f,
        Flag::OutsideAxes {
            axis: "x",
            after: 1,
            ..
        }
    )));
}

#[test]
fn a_big_table_edited_everywhere_lists_a_bounded_number_of_jumps() {
    let n = 60;
    let ax: Vec<f64> = (0..n).map(|i| i as f64).collect();
    let z = |f: &dyn Fn(usize, usize) -> f64| {
        (0..n)
            .map(|r| (0..n).map(|c| f(r, c)).collect())
            .collect::<Vec<Vec<f64>>>()
    };
    let st = Map::new(axis(&ax), axis(&ax), z(&|_, _| 0.0)).unwrap();
    let ed = Map::new(
        axis(&ax),
        axis(&ax),
        z(&|r, c| if (r + c) % 2 == 0 { 100.0 } else { 0.0 }),
    )
    .unwrap();
    let s = crate::drivelog::series("time_s,\"Engine speed [rpm]\",\"Engine load [%]\"\n0,5,5\n")
        .unwrap();
    let p = preview(&s, &st, &ed, "rpm", "%", &ask()).unwrap();
    let jumps = p
        .flags
        .iter()
        .filter(|f| matches!(f, Flag::Jump { .. }))
        .count();
    assert_eq!(jumps, MAX_JUMPS);
    assert!(p.unchecked.iter().any(|u| u.contains("jumps")));
}
