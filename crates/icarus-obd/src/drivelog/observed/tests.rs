//! ICA-264's tests, on made-up recordings only: a drive whose timing follows a known table, thin cells, columns that are
//! missing, one column a table, shift points from a made-up gear sequence, drives pooled by blend, files read once and a
//! scan stopped, and the tables as CSV files.

use super::*;

/// The timing a made-up engine runs in each cell (load band `y`, engine speed band `x`), degrees.
fn known(y: usize, x: usize) -> f64 {
    6.0 + 2.0 * x as f64 - 1.5 * y as f64
}

/// A small wobble the same every run, within `size` either way, even around 0 (so a median sits on the table).
fn wobble(j: usize, size: f64) -> f64 {
    const STEPS: [f64; 5] = [-1.0, -0.5, 0.0, 0.5, 1.0];
    STEPS[j % 5] * size
}

const HEAD: &str =
    "time_s,\"Engine speed [rpm]\",\"Engine load [%]\",\"Timing advance [° before TDC]\",\
                    \"Coolant temperature [°C]\",\"Commanded lambda [λ]\",\"Vehicle speed [km/h]\",\
                    \"Accelerator pedal position D [%]\",\"Commanded throttle [%]\"";

/// One made-up row: (rpm, load %, timing, coolant °C, commanded lambda, km/h, pedal %, commanded throttle %).
type Row = (f64, f64, f64, f64, f64, f64, f64, f64);

/// The rows as a recording, a row every half second, under `head` (whose columns take the row's values in order).
fn csv(head: &str, rows: &[Row]) -> String {
    let mut s = format!("{head}\n");
    for (i, r) in rows.iter().enumerate() {
        s.push_str(&format!(
            "{:.2},{:.0},{:.1},{:.2},{:.0},{:.2},{:.0},{:.1},{:.1}\n",
            i as f64 * 0.5,
            r.0,
            r.1,
            r.2,
            r.3,
            r.4,
            r.5,
            r.6,
            r.7
        ));
    }
    s
}

/// `n` warm rows spread over cell (load band `y`, rpm band `x`), timing on the known table plus `offset`, wobbling half
/// a degree; the pedal and the throttle follow the load (pedal = load / 2 + 15, throttle = pedal).
fn cell_rows(y: usize, x: usize, n: usize, offset: f64) -> Vec<Row> {
    (0..n)
        .map(|j| {
            let f = (j as f64 + 0.5) / n as f64;
            let rpm = RPM[x] + (RPM[x + 1] - RPM[x]) * f;
            // the load runs through its band the other way, so rpm and load do not move together
            let load = LOAD[y] + (LOAD[y + 1].min(100.0) - LOAD[y]) * (1.0 - f) * 0.98;
            let pedal = load / 2.0 + 15.0;
            (
                rpm,
                load,
                known(y, x) + offset + wobble(j, 0.5),
                90.0,
                1.0,
                60.0,
                pedal,
                pedal,
            )
        })
        .collect()
}

/// A made-up drive over most of the table: 15 rows a cell, 3 in a few (thin), then rows that must not count: the
/// engine cold (timing 50°) and fuel cut while warm (commanded lambda 0.45, timing -10°).
fn table_drive(offset: f64) -> String {
    let mut rows = vec![];
    for y in 1..9 {
        for x in 1..12 {
            let n = if (y, x) == (2, 3) || (y, x) == (7, 10) {
                3
            } else {
                15
            };
            rows.extend(cell_rows(y, x, n, offset));
        }
    }
    // cold: in a cell that also has warm rows, far off the table
    for r in cell_rows(4, 5, 20, offset) {
        rows.push((r.0, r.1, 50.0, 40.0, r.4, r.5, r.6, r.7));
    }
    // fuel cut, warm: no fuel burns, so out of the engine maps
    for r in cell_rows(4, 5, 20, offset) {
        rows.push((r.0, r.1, -10.0, 90.0, 0.45, r.5, r.6, r.7));
    }
    csv(HEAD, &rows)
}

fn input(name: &str, text: String) -> Input {
    Input::as_read(name, text, "made up")
}

/// The recordings reduced, as a scan gives them.
fn reduced(inputs: Vec<Input>) -> Vec<Reduced> {
    inputs.iter().map(|i| reduce(i).unwrap()).collect()
}

/// What these recordings show, as one side.
fn obs(inputs: Vec<Input>) -> Observed {
    observe(&reduced(inputs), MIN_COUNT).unwrap()
}

fn map<'a>(o: &'a Observed, id: &str) -> &'a Map {
    o.maps
        .iter()
        .find(|m| m.spec.id == id)
        .unwrap_or_else(|| panic!("no {id} map"))
}

/// ICA-264's done: a drive whose timing follows a known table gives that table back, cell for cell, within the wobble;
/// the cold rows and the fuel cut are not in it; thin cells are blank and said to be.
#[test]
fn a_known_timing_table_comes_back_and_thin_cells_are_blank() {
    let o = obs(vec![input("table.csv", table_drive(0.0))]);
    let t = map(&o, "timing");
    assert_eq!(
        (t.column.as_str(), t.recordings),
        ("Timing advance [° before TDC]", 1)
    );
    let cells = &t.sides[0];
    for y in 1..9 {
        for x in 1..12 {
            let st = cells
                .get(&(y, x))
                .unwrap_or_else(|| panic!("no cell {y},{x}"));
            assert!(
                (st.median - known(y, x)).abs() <= 0.5,
                "cell load {y}, rpm {x}: {} against {}",
                st.median,
                known(y, x)
            );
            let thin = (y, x) == (2, 3) || (y, x) == (7, 10);
            assert_eq!(st.count, if thin { 3 } else { 15 }, "cell {y},{x}");
        }
    }
    // the cold rows and the fuel cut are left out: 15 rows, on the table
    assert_eq!(cells[&(4, 5)].count, 15);
    assert_eq!(cells[&(4, 5)].median, known(4, 5));
    // the side's rows: all of them, and the 20 cold ones not warm
    assert_eq!(o.sides[0].kept + 20, o.sides[0].rows);
    // the grid: high load at the top, the thin cells blank in the medians and counted in the readings
    let sec = o.map_section(t);
    assert!(
        sec.title
            .starts_with("Ignition timing (degrees before top dead center), by engine speed"),
        "{}",
        sec.title
    );
    assert_eq!(
        sec.notes[0],
        "From Timing advance [° before TDC] (1 recording), by Engine load [%] and Engine speed [rpm]."
    );
    let (med, cnt) = (&sec.tables[0], &sec.tables[1]);
    assert!(med.heat && med.caption.contains("blank: fewer than 10 readings"));
    assert_eq!(med.lines[0][0], "Load % \\ rpm");
    assert_eq!(
        med.lines[0][1], "800",
        "columns from the first band with readings"
    );
    assert_eq!(med.lines[1][0], "80-90", "the highest load band first");
    assert_eq!(med.lines.last().unwrap()[0], "10-20");
    let row_of = |y: usize| 1 + (8 - y);
    let col_of = |x: usize| x;
    assert_eq!(med.lines[row_of(2)][col_of(3)], "", "thin: blank");
    assert_eq!(cnt.lines[row_of(2)][col_of(3)], "3", "and its count shown");
    assert_eq!(
        med.lines[row_of(5)][col_of(6)],
        format!("{:.1}", known(5, 6))
    );
    // a lower minimum shows the thin cell
    let o3 = Observed { min_count: 3, ..o };
    let t3 = map(&o3, "timing");
    let sec = o3.map_section(t3);
    let thin = t3.sides[0][&(2, 3)].median;
    assert!((thin - known(2, 3)).abs() <= 0.5);
    assert_eq!(
        sec.tables[0].lines[row_of(2)][col_of(3)],
        format!("{thin:.1}")
    );
}

/// ICA-264 review: fuel cut is left out of the engine maps with the rows a second either side of it (the sensor and
/// the engine coming out of it), as the full-throttle summary leaves them out.
#[test]
fn the_rows_a_second_around_fuel_cut_are_left_out() {
    // 12 rows in one cell, a row every half second, the 7th in fuel cut: it and the two either side of it (1 s) are out
    let mut rows = cell_rows(3, 4, 12, 0.0);
    rows[6].4 = 0.45;
    for r in rows.iter_mut().take(9).skip(4) {
        r.2 = -20.0;
    }
    let o = obs(vec![input("cut.csv", csv(HEAD, &rows))]);
    let st = map(&o, "timing").sides[0][&(3, 4)];
    assert_eq!(
        st.count, 7,
        "12 rows less the cut one and the four around it"
    );
    assert!((st.median - known(3, 4)).abs() <= 0.5, "{st:?}");
    assert_eq!(
        around(
            &[0.0, 0.5, 1.0, 1.5, 2.0, 2.6],
            &[false, false, true, false, false, false],
            1.0
        ),
        [true, true, true, true, true, false]
    );
}

/// The fuel cut rows are in the drive-by-wire map (the pedal is at work there too), and that map is the commanded
/// throttle over the pedal's own percent.
#[test]
fn the_pedal_map_reads_the_commanded_throttle_by_the_pedal() {
    let o = obs(vec![input("table.csv", table_drive(0.0))]);
    let p = map(&o, "pedal-throttle");
    assert_eq!(p.column, "Commanded throttle [%]");
    assert_eq!(p.axes.0, "Accelerator pedal position D [%]");
    // throttle = pedal in this made-up drive: each cell's median lies inside its pedal band
    for ((y, _), st) in &p.sides[0] {
        assert!(
            st.median >= PEDAL[*y] && st.median < PEDAL[*y + 1],
            "{y}: {}",
            st.median
        );
    }
    let sec = o.map_section(p);
    assert!(
        sec.notes[0].ends_with("by Accelerator pedal position D [%] and Engine speed [rpm]."),
        "{:?}",
        sec.notes
    );
    assert!(
        sec.notes.iter().any(|n| n.contains(
            "The pedal (Accelerator pedal position D [%]) is its column's own percent; it reads"
        ) && n.contains("at rest (its lowest)")),
        "{:?}",
        sec.notes
    );
    assert_eq!(sec.tables[0].lines[0][0], "Pedal % \\ rpm");
}

/// The rows of `HEAD` with the timing and throttle columns renamed (`timing`, `throttle`) and the pedal's too (`pedal`),
/// the values as they are.
fn renamed(rows: &[Row], timing: &str, pedal: &str, throttle: &str) -> String {
    let head = HEAD
        .replace("Timing advance [° before TDC]", timing)
        .replace("Accelerator pedal position D [%]", pedal)
        .replace("Commanded throttle [%]", throttle);
    csv(&head, rows)
}

/// ICA-264 review: one column a table over the whole run, never a column a recording. Two recordings holding different
/// columns of one value are not pooled: PID 0E is read before Toyota's ignition advance (an unscaled byte in some
/// sets), the commanded throttle before the plate's position, and the pedal with the most readings over the run (PID 49
/// and Toyota's 1059 rest at different readings). What is not pooled is said.
#[test]
fn two_recordings_with_different_columns_are_not_pooled() {
    let rows: Vec<Row> = (2..5).flat_map(|x| cell_rows(3, x, 15, 0.0)).collect();
    let mut module: Vec<Row> = rows.clone();
    for r in module.iter_mut() {
        // the module's own values: raw timing far off the standard value, a pedal resting near 0
        r.2 += 40.0;
        r.6 -= 15.0;
    }
    let short: Vec<Row> = rows[..20].to_vec();
    let a = input("a.csv", csv(HEAD, &rows));
    let b = input(
        "b.csv",
        renamed(
            &short,
            "Ignition advance (7E0 21 03) [°]",
            "Accelerator pedal (700 22 1059) [%]",
            "Throttle position [%]",
        ),
    );
    let o = obs(vec![a, b]);
    let t = map(&o, "timing");
    assert_eq!(
        (t.column.as_str(), t.recordings),
        ("Timing advance [° before TDC]", 1)
    );
    assert_eq!(t.sides[0][&(3, 2)].count, 15, "b.csv's rows are not in it");
    assert_eq!(t.sides[0][&(3, 2)].median, known(3, 2));
    assert_eq!(
        t.not_pooled,
        ["b.csv: its Ignition advance (7E0 21 03) [°] is not pooled with Timing advance [° before TDC] (one column a table)"]
    );
    let p = map(&o, "pedal-throttle");
    assert_eq!(
        (p.column.as_str(), p.axes.0.as_str(), p.recordings),
        (
            "Commanded throttle [%]",
            "Accelerator pedal position D [%]",
            1
        )
    );
    assert_eq!(o.pedal.as_deref(), Some("Accelerator pedal position D [%]"));
    let cells: usize = p.sides[0].values().map(|s| s.count).sum();
    assert_eq!(cells, 45, "a.csv's rows alone");
    assert_eq!(
        p.not_pooled,
        ["b.csv: its pedal Accelerator pedal (700 22 1059) [%] is not pooled with Accelerator pedal position D [%] \
          (one column a table)"]
    );
    assert!(o
        .map_section(t)
        .notes
        .iter()
        .any(|n| n.starts_with("b.csv: its Ignition advance")));
    // Toyota's ignition advance alone in the run: it is the one read
    let o = obs(vec![input(
        "toyota.csv",
        renamed(
            &module,
            "Ignition advance (7E0 21 03) [°]",
            "Accelerator pedal (700 22 1059) [%]",
            "Throttle position [%]",
        ),
    )]);
    let t = map(&o, "timing");
    assert_eq!(t.column, "Ignition advance (7E0 21 03) [°]");
    assert_eq!(t.sides[0][&(3, 2)].median, known(3, 2) + 40.0);
    assert_eq!(map(&o, "pedal-throttle").column, "Throttle position [%]");
    // the pedal with the most readings over the run: b's module pedal outnumbers a's PID 49 here
    let long_b: Vec<Row> = (2..5).flat_map(|x| cell_rows(3, x, 40, 0.0)).collect();
    let o = obs(vec![
        input("a.csv", csv(HEAD, &rows)),
        input(
            "b.csv",
            renamed(
                &long_b,
                "Timing advance [° before TDC]",
                "Accelerator pedal (700 22 1059) [%]",
                "Commanded throttle [%]",
            ),
        ),
    ]);
    assert_eq!(
        o.pedal.as_deref(),
        Some("Accelerator pedal (700 22 1059) [%]")
    );
    let p = map(&o, "pedal-throttle");
    assert_eq!(p.recordings, 1);
    assert_eq!(
        p.not_pooled,
        ["a.csv: its pedal Accelerator pedal position D [%] is not pooled with Accelerator pedal (700 22 1059) [%] \
          (one column a table)"]
    );
}

/// ICA-264 review: a fallback name finds bank 1 only, and lock-up only as an on/off state, never a duty.
#[test]
fn fallbacks_find_bank_1_and_an_on_off_lock_up_only() {
    assert!(Source::Bank1("Intake VVT target angle")
        .matches("Intake VVT target angle B1 (7E0 22 0001) [°]"));
    assert!(Source::Bank1("Intake VVT change angle")
        .matches("Intake VVT change angle, bank 1 (700 22 1087) [°]"));
    assert!(!Source::Bank1("Intake VVT target angle")
        .matches("Intake VVT target angle B2 (700 22 1070) [°]"));
    assert!(!Source::Bank1("Intake VVT change angle")
        .matches("Intake VVT change angle, bank 2 (700 22 108A) [°]"));
    assert!(
        state_name("Lock up state (700 22 1620)")
            && state_name("Torque converter lockup (7E0 21 85)")
    );
    assert!(!state_name("Lock-up solenoid duty (701 22 1F20) [%]"));
    assert!(!state_name("Lockup duty (701 21 30)"));
    // a recording with only bank 2's cam angle and a lock-up duty: neither is read
    let mut text = String::from(
        "time_s,\"Engine speed [rpm]\",\"Engine load [%]\",\"Coolant temperature [°C]\",\"Vehicle speed [km/h]\",\
         \"Gear (700 22 1621)\",\"Intake VVT target angle B2 (700 22 1070) [°]\",\"Lock-up duty (701 22 1F20)\"\n",
    );
    for i in 0..40 {
        text.push_str(&format!(
            "{:.1},2000,40,90,{},{},20,{}\n",
            i as f64 * 0.5,
            30 + i,
            if i < 20 { 2 } else { 3 },
            if i % 2 == 0 { "0" } else { "1" }
        ));
    }
    let o = obs(vec![input("b2.csv", text)]);
    assert!(o.maps.iter().all(|m| m.spec.id != "intake-cam-target"));
    assert!(o
        .shift_notes
        .iter()
        .any(|n| n.starts_with("Lock-up: not shown, no recording has an on/off lock-up column")));
    assert!(o.shifts[0].iter().all(|s| !s.change.is_lockup()));
    assert_eq!(o.shifts[0].len(), 1, "the 2-3 upshift");
}

/// A recording without the cam, knock, lambda or throttle columns: those tables are skipped and said so; without a
/// gear column, no shift points, and said so; without engine load, the recording is in no map and that is said.
#[test]
fn missing_columns_are_skipped_with_a_note() {
    let head = "time_s,\"Engine speed [rpm]\",\"Engine load [%]\",\"Timing advance [° before TDC]\",\"Coolant temperature [°C]\"";
    let mut text = format!("{head}\n");
    for i in 0..30 {
        text.push_str(&format!("{:.1},2100,35,{:.1},90\n", i as f64 * 0.5, 20.0));
    }
    let no_load =
        "time_s,\"Engine speed [rpm]\",\"Coolant temperature [°C]\"\n0,2000,90\n0.5,2000,90\n";
    let o = obs(vec![
        input("bare.csv", text),
        input("noload.csv", no_load.to_string()),
    ]);
    assert_eq!(
        o.maps.iter().map(|m| m.spec.id).collect::<Vec<_>>(),
        ["timing"]
    );
    assert_eq!(o.maps[0].sides[0][&(3, 4)].count, 30);
    let skipped = o.skipped_lines();
    assert_eq!(
        skipped.len(),
        MAPS.len() - 1 + 2,
        "the maps but timing, then no shift points and no lock-up: {skipped:#?}"
    );
    assert!(skipped.contains(
        &"Intake cam timing, bank 1, target angle (degrees): skipped, no recording holds a reading of it (looked for: \
          Intake VVT target angle B1 (700 22 106F))."
            .to_string()
    ));
    assert!(skipped.iter().any(
        |l| l.starts_with("Knock retard: knock feedback value: skipped")
            && l.contains("Knock feedback value (700 22 105C)")
    ));
    assert!(skipped
        .iter()
        .any(|l| l.starts_with("Commanded lambda") && l.contains("PID 44 (Commanded lambda)")));
    assert!(skipped
        .iter()
        .any(|l| l.starts_with("Throttle the engine computer commanded")
            && l.contains("with a pedal: PID 49 (Accelerator pedal position D)")));
    assert!(o.shift_section().is_none());
    assert!(o.shift_notes[0].starts_with(
        "Shift points: skipped, no recording has a gear column (looked for: Gear (700 22 1621))."
    ));
    assert!(o
        .side_lines()
        .iter()
        .any(|l| l.contains("noload.csv: no engine load column")));
    let w = words(&o, "176 °F (80 °C)");
    assert!(
        w.contains("observed behavior, not the calibration itself"),
        "{w}"
    );
    assert!(
        w.contains("Intake cam timing, bank 1, target angle (degrees): skipped"),
        "{w}"
    );
    assert!(w.contains("Shift points: skipped"), "{w}");
    // a recording with none of the columns at all: still read, every table skipped
    let none = obs(vec![input(
        "gps.csv",
        "time_s,\"GPS speed [km/h]\"\n0,10\n1,11\n".into(),
    )]);
    assert!(none.maps.is_empty() && none.skipped.len() == MAPS.len());
    assert!(none
        .side_lines()
        .iter()
        .any(|l| l.contains("gps.csv: no engine speed column")));
    assert!(observe(&[], MIN_COUNT).is_err());
}

/// One made-up row of a drive with a transmission: (km/h, pedal %, gear, lock-up on).
type Drive = (f64, f64, u8, bool);

/// Pulls from a stop to 100 km/h a km/h a row, upshifting at `up` (km/h: 1-2, 2-3, 3-4, 4-5) with the pedal at
/// `pedal`, lock-up on in 5th from 85 km/h; then down to a stop, lock-up off at 75, downshifting at 70, 50, 30, 12
/// with the pedal at rest.
fn pull(up: [f64; 4], pedal: f64) -> Vec<Drive> {
    let mut v = vec![];
    let mut gear = 1u8;
    for k in 0..=100 {
        let kmh = k as f64;
        if (gear as usize) <= 4 && kmh >= up[gear as usize - 1] {
            gear += 1;
        }
        v.push((kmh, pedal, gear, gear == 5 && kmh >= 85.0));
    }
    let mut lock = true;
    for k in (0..100).rev() {
        let kmh = k as f64;
        let down = [12.0, 30.0, 50.0, 70.0];
        if gear > 1 && kmh < down[gear as usize - 2] {
            gear -= 1;
        }
        if kmh < 75.0 {
            lock = false;
        }
        v.push((kmh, 15.7, gear, lock));
    }
    v
}

/// The drive as a recording: the gear and lock-up read every `every` rows (in turn), the lock-up as words; with
/// `module_pedal`, Toyota's own pedal too (resting at 0, read every row).
fn gear_csv_with(d: &[Drive], every: usize, module_pedal: bool) -> String {
    let mut s = String::from(
        "time_s,\"Engine speed [rpm]\",\"Coolant temperature [°C]\",\"Vehicle speed [km/h]\",\
         \"Accelerator pedal position D [%]\",\"Gear (700 22 1621)\",\"Lock up state (700 22 1620)\"",
    );
    if module_pedal {
        s.push_str(",\"Accelerator pedal (700 22 1059) [%]\"");
    }
    s.push('\n');
    for (i, (kmh, pedal, gear, lock)) in d.iter().enumerate() {
        let read = i % every == 0;
        s.push_str(&format!(
            "{:.2},{:.0},90,{kmh:.0},{pedal:.1},{},{}",
            i as f64 * 0.5,
            1200.0 + kmh * 30.0,
            if read {
                gear.to_string()
            } else {
                String::new()
            },
            match (read, lock) {
                (false, _) => "",
                (true, true) => "on",
                (true, false) => "off",
            }
        ));
        if module_pedal {
            s.push_str(&format!(",{:.1}", (pedal - 15.7) * 1.2));
        }
        s.push('\n');
    }
    s
}

fn gear_csv(d: &[Drive], every: usize) -> String {
    gear_csv_with(d, every, false)
}

/// ICA-264's done: shift points found from a made-up gear sequence, each at the speed it was made (the median from
/// the last row in the old gear to the first in the new), grouped by the shift and the pedal band, light pulls apart
/// from heavy ones; lock-up on and off in its gear; a group of too few shifts blank; the speed corrected by the
/// vehicle's factor and said so.
#[test]
fn shift_points_from_a_made_up_gear_sequence() {
    let light = [20.0, 40.0, 60.0, 80.0];
    let heavy = [30.0, 55.0, 80.0, 95.0];
    let mut d = vec![];
    for _ in 0..3 {
        d.extend(pull(light, 25.0));
    }
    for _ in 0..2 {
        d.extend(pull(heavy, 50.0));
    }
    let text = gear_csv(&d, 1);
    let mut i = Input::as_read("gears.csv", text.clone(), "made up");
    i.speed_factor = 1.1;
    i.speed_from = "the vehicle's speed x1.100 for its tires (made up)".into();
    let o = obs(vec![i]);
    let ups: Vec<&Shift> = o.shifts[0]
        .iter()
        .filter(|s| matches!(s.change, Change::Up(1, 2)))
        .collect();
    assert_eq!(ups.len(), 5, "three light pulls and two heavy");
    // the last row in 1st reads 19 km/h, the first in 2nd 20: the median 19.5, x1.1
    assert!((ups[0].kmh_read - 19.5).abs() < 1e-9 && (ups[0].kmh - 21.45).abs() < 1e-9);
    assert_eq!(ups[0].pedal, Some(25.0));
    let (groups, no_pedal) = o.shift_groups();
    assert_eq!(no_pedal, 0);
    let g = &groups[0];
    let at = |c: Change, band: usize| g.get(&(c, band)).copied();
    let near = |st: Option<Stat>, kmh: f64, n: usize| {
        let st = st.unwrap_or_else(|| panic!("no group for {kmh}"));
        assert_eq!(st.count, n, "{kmh}");
        assert!(
            (st.median - (kmh - 0.5) * 1.1 * 0.621371).abs() < 0.01,
            "{kmh}: {}",
            st.median
        );
    };
    // rest 15.7 %; light pulls: pedal 25 %, 9.3 over it, the 2-10 band (1); heavy: 50 %, 34.3 over it, 20-35 (3)
    near(at(Change::Up(1, 2), 1), 20.0, 3);
    near(at(Change::Up(3, 4), 1), 60.0, 3);
    near(at(Change::Up(1, 2), 3), 30.0, 2);
    near(at(Change::Up(4, 5), 3), 95.0, 2);
    // downshifts with the foot off (0), all five pulls: the first row in the lower gear is under the mark
    let down = at(Change::Down(4, 3), 0).unwrap();
    assert_eq!(down.count, 5);
    assert!((down.median - 49.5 * 1.1 * 0.621371).abs() < 0.01);
    // lock-up on in 5th (85 km/h), off in 5th (75 km/h)
    near(at(Change::LockOn(Some(5)), 1), 85.0, 3);
    let off = at(Change::LockOff(Some(5)), 0).unwrap();
    assert_eq!(off.count, 5);
    // the grid: a row a change, a column a pedal band; the heavy groups (2 shifts) blank, their count shown
    let sec = o.shift_section().unwrap();
    assert!(
        sec.notes[0].contains("x1.100 for its tires (made up)"),
        "{:?}",
        sec.notes
    );
    let (med, cnt) = (&sec.tables[0], &sec.tables[1]);
    assert_eq!(med.caption, "Median (blank: fewer than 3 shifts)");
    assert_eq!(cnt.caption, "Shifts");
    assert_eq!(
        med.lines[0],
        [
            "Shift \\ pedal above rest",
            "foot off",
            "2-10",
            "10-20",
            "20-35"
        ]
    );
    let row = |what: &str| {
        med.lines
            .iter()
            .position(|l| l[0] == what)
            .unwrap_or_else(|| panic!("no row {what}: {:#?}", med.lines))
    };
    assert_eq!(row("1-2 upshift"), 1, "the first change at the top");
    let r = row("1-2 upshift");
    assert_eq!(med.lines[r][2], format!("{:.0}", 19.5 * 1.1 * 0.621371));
    assert_eq!(med.lines[r][4], "", "two heavy pulls: thin");
    assert_eq!(cnt.lines[r][4], "2");
    assert!(med.lines.iter().any(|l| l[0] == "lock-up on in 5th"));
    assert!(med.lines.iter().any(|l| l[0] == "4-3 downshift"));
    // the gear read in turn (every third row): the same shifts, each speed within the rows between two reads
    let o3 = obs(vec![input("turn.csv", gear_csv(&d, 3))]);
    let ups: Vec<&Shift> = o3.shifts[0]
        .iter()
        .filter(|s| matches!(s.change, Change::Up(2, 3)))
        .collect();
    assert_eq!(ups.len(), 5);
    assert!(ups
        .iter()
        .all(|s| (s.kmh - 40.0).abs() <= 2.0 || (s.kmh - 55.0).abs() <= 2.0));
    // a cold engine's shifts are not counted
    let cold = gear_csv(&d, 1).replace(",90,", ",40,");
    let oc = obs(vec![input("cold.csv", cold)]);
    assert!(oc.shifts[0].is_empty());
}

/// ICA-270: the second after the pedal is let up is in no map over engine load, and a sensor held at the end of its range
/// is told from one whose readings thin out toward their lowest.
#[test]
fn lifts_are_left_out_and_a_sensors_stop_is_found() {
    let mut text = String::from("time_s,\"Accelerator pedal position D [%]\"");
    for (i, p) in [30.0, 30.0, 27.0, 16.0, 16.0, 16.0, 16.0, 40.0]
        .iter()
        .enumerate()
    {
        text += &format!("\n{:.1},{p}", i as f64 * 0.5);
    }
    let s = crate::drivelog::series(&text).unwrap();
    assert_eq!(
        after_lifts(&s, Some(0)),
        [false, false, false, true, true, true, false, false],
        "27 to 16 is a lift; 30 to 27 and pressing on are not"
    );
    assert!(after_lifts(&s, None).iter().all(|l| !l));
    let cells = |of: &[(f64, usize)]| -> Samples {
        let v = of.iter().flat_map(|(x, n)| vec![*x; *n]).collect();
        BTreeMap::from([((8, 9), v)])
    };
    let stop = |of: &[(f64, usize)]| stop_of([cells(of)].iter());
    assert_eq!(stop(&[(0.81, 24), (0.82, 8), (0.83, 13)]), Some((0.81, 24)));
    assert_eq!(
        stop(&[(0.81, 10), (0.82, 15), (0.83, 30)]),
        None,
        "thins out"
    );
    assert_eq!(stop(&[(0.81, 4), (0.90, 50)]), None, "too few");
}

/// ICA-264 review: the shift points' pedal is the pedal map's (one pedal for the run), its rest said beside them; a
/// recording that holds Toyota's pedal too is banded by PID 49 when PID 49 has the most readings.
#[test]
fn shift_points_band_by_the_pedal_maps_pedal() {
    let mut d = vec![];
    for _ in 0..3 {
        d.extend(pull([20.0, 40.0, 60.0, 80.0], 25.0));
    }
    // PID 49 and Toyota's pedal both every row: PID 49 has as many readings and comes first
    let o = obs(vec![input("both.csv", gear_csv_with(&d, 1, true))]);
    assert_eq!(o.pedal.as_deref(), Some("Accelerator pedal position D [%]"));
    let up = o.shifts[0]
        .iter()
        .find(|s| s.change == Change::Up(1, 2))
        .unwrap();
    assert_eq!(
        up.pedal,
        Some(25.0),
        "PID 49's reading, not the module's 11.2"
    );
    let sec = o.shift_section().unwrap();
    assert!(
        sec.notes.iter().any(|n| n
            .starts_with("The pedal (Accelerator pedal position D [%]) is its column's own percent; it reads 15.7 %")),
        "{:?}",
        sec.notes
    );
    // with the module's pedal read more often over the run, both tables band by it
    let module_only = gear_csv_with(&d, 1, true).replace(
        "\"Accelerator pedal position D [%]\"",
        "\"Accelerator pedal position D (not read) [x]\"",
    );
    let o = obs(vec![input("module.csv", module_only)]);
    assert_eq!(
        o.pedal.as_deref(),
        Some("Accelerator pedal (700 22 1059) [%]")
    );
    let up = o.shifts[0]
        .iter()
        .find(|s| s.change == Change::Up(1, 2))
        .unwrap();
    assert!((up.pedal.unwrap() - 11.2).abs() < 0.01, "{:?}", up.pedal);
}

/// A fuel line as the recorder writes it.
fn fuel_line(tank: &str, blend: &str, aki: f64, ethanol: f64) -> String {
    format!(
        "# fuel: tank {tank}; filled 2026-11-01, 21.1 gal; blend {blend} (estimated {aki:.1} AKI, {ethanol:.1} % \
         ethanol)\n"
    )
}

/// ICA-264's done: drives pooled by the blend their fuel line names, the highest octane first, each table side by side
/// with each blend's difference from the first; a drive with no known blend left out and named. The grouping reads only
/// each recording's `#` lines, which is all a reduced recording keeps.
#[test]
fn drives_grouped_by_blend_side_by_side() {
    let on91 = fuel_line("91 E0", "91 E0", 91.0, 0.0);
    let on87 = fuel_line("87 E10", "87 E10", 87.0, 10.0);
    let files = reduced(vec![
        input("b1.csv", format!("{on87}{}", table_drive(-2.0))),
        input("a.csv", format!("{on91}{}", table_drive(0.0))),
        input("b2.csv", format!("{on87}{}", table_drive(-2.0))),
        input("none.csv", table_drive(0.0)),
    ]);
    let (o, unknown) = observe_by_fuel(&files, MIN_COUNT).unwrap();
    assert_eq!(unknown, ["none.csv"]);
    assert_eq!(
        o.sides
            .iter()
            .map(|s| (s.name.as_str(), s.files.clone()))
            .collect::<Vec<_>>(),
        [
            ("91 E0", vec!["a.csv".to_string()]),
            ("87 E10", vec!["b1.csv".to_string(), "b2.csv".to_string()])
        ]
    );
    let t = map(&o, "timing");
    assert_eq!(t.sides[1][&(5, 6)].count, 30, "the two 87 drives pooled");
    assert_eq!(t.sides[1][&(5, 6)].median, known(5, 6) - 2.0);
    let sec = o.map_section(t);
    assert_eq!(sec.tables.len(), 1);
    let lines = &sec.tables[0].lines;
    assert_eq!(
        lines[0],
        [
            "Engine speed, load",
            "1. 91 E0",
            "2. 87 E10",
            "Difference 2 - 1"
        ]
    );
    let row = lines
        .iter()
        .find(|l| l[0] == "2,800-3,200 rpm, load 50-60 %")
        .unwrap_or_else(|| panic!("{lines:#?}"));
    assert_eq!(row[1], format!("{:.1} (15)", known(5, 6)));
    assert_eq!(row[2], format!("{:.1} (30)", known(5, 6) - 2.0));
    assert_eq!(row[3], "-2.0");
    // a thin cell: shown thin with its count, no difference
    let thin = lines
        .iter()
        .find(|l| l[0] == "1,600-2,000 rpm, load 20-30 %")
        .unwrap();
    assert_eq!((thin[1].as_str(), thin[3].as_str()), ("thin (3)", "-"));
    let w = words(&o, "176 °F (80 °C)");
    assert!(w.contains("1. 91 E0: 1 recording (a.csv)"), "{w}");
    assert!(
        w.contains("2. 87 E10: 2 recordings (b1.csv, b2.csv)"),
        "{w}"
    );
    // the same reduced files as one side, without reading any again
    let one = observe(&files, MIN_COUNT).unwrap();
    assert_eq!(one.sides.len(), 1);
    assert_eq!(map(&one, "timing").sides[0][&(5, 6)].count, 60);
    // none with a known blend: refused, in words
    let err = observe_by_fuel(&files[3..], MIN_COUNT).unwrap_err();
    assert!(err.contains("needs drives with a known blend"), "{err}");
}

/// ICA-264 review: files are reduced one by one, those that do not read named, and a scan stops between files when a
/// newer one has begun.
#[test]
fn files_are_reduced_one_by_one_and_a_scan_can_stop() {
    let dir = crate::TestDir::new("observed-reduce");
    let paths: Vec<PathBuf> = ["a.csv", "b.csv", "empty.csv"]
        .iter()
        .map(|n| dir.join(n))
        .collect();
    std::fs::write(&paths[0], table_drive(0.0)).unwrap();
    std::fs::write(&paths[1], table_drive(1.0)).unwrap();
    std::fs::write(&paths[2], format!("{HEAD}\n")).unwrap();
    let (files, unread) = reduce_paths(&paths, &|| false).unwrap();
    assert_eq!(
        files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
        ["a.csv", "b.csv"]
    );
    assert_eq!(unread, ["empty.csv"]);
    // stopped after the first file
    let asked = std::cell::Cell::new(0);
    let stop = || {
        asked.set(asked.get() + 1);
        asked.get() > 1
    };
    assert!(reduce_paths(&paths, &stop).is_none());
    assert_eq!(
        asked.get(),
        2,
        "asked before each file, stopped at the second"
    );
}

/// The limits seen are `limits`' own: a pull held at the speed limiter is named, with the corrected speed beside it.
#[test]
fn the_speed_limiter_seen_is_the_limits_finding() {
    let head = "time_s,\"Engine speed [rpm]\",\"Vehicle speed [km/h]\",\"Accelerator pedal position D [%]\",\
                \"Throttle position [%]\",\"Coolant temperature [°C]\"";
    let mut text = format!("{head}\n");
    for i in 0..96 {
        let t = i as f64 * 0.5;
        let (rpm, kmh, pedal, throttle) = if t < 6.0 {
            (700.0, 0.0, 15.0, 15.0)
        } else if t < 24.0 {
            let v = (t - 6.0) / 18.0 * 150.0;
            (2000.0 + v * 18.0, v, 85.0, 90.0)
        } else if t < 36.0 {
            (4700.0, 150.0, 85.0, 20.0)
        } else {
            (3000.0, 140.0 - (t - 36.0) * 5.0, 15.0, 15.0)
        };
        text.push_str(&format!(
            "{t:.2},{rpm:.0},{kmh:.0},{pedal:.1},{throttle:.1},90\n"
        ));
    }
    let mut i = input("limiter.csv", text);
    i.speed_factor = 1.1;
    let o = obs(vec![i]);
    assert_eq!(o.limits[0].seen.len(), 1);
    let lines = o.limit_lines();
    assert!(
        lines[1].starts_with("- limiter.csv: at 0:24 for ")
            && lines[1].contains(
                "looks like the vehicle speed limiter: 93 mph (150 km/h) as the vehicle reports it"
            )
            && lines[1].contains("; 103 mph (165 km/h) corrected by the speed factor x1.100"),
        "{lines:#?}"
    );
}

/// The tables as CSV files, in a fresh folder each time (nothing written before is replaced), and never inside a git
/// working tree, a relative path too.
#[test]
fn the_tables_as_csv_files_in_a_fresh_folder_outside_any_repository() {
    let dir = crate::TestDir::new("observed-csv");
    let o = obs(vec![input(
        "gears.csv",
        gear_csv(&pull([20.0, 40.0, 60.0, 80.0], 25.0), 1),
    )]);
    let out = dir.join("tables");
    let (folder, written) = write_csv(&o, &out).unwrap();
    assert_eq!(folder.parent(), Some(out.as_path()));
    assert!(folder
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("observed-"));
    let names: Vec<String> = written
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert!(
        names.contains(&"shifts.csv".to_string())
            && names.contains(&"shift-points.csv".to_string())
            && names.contains(&"limits.csv".to_string()),
        "{names:?}"
    );
    let shifts = std::fs::read_to_string(folder.join("shifts.csv")).unwrap();
    assert!(
        shifts.starts_with("side,file,time_s,change,speed_mph,"),
        "{shifts}"
    );
    assert!(shifts.contains("These recordings,gears.csv,"), "{shifts}");
    assert!(
        shifts.contains(",1-2 upshift,12.1,19.5,19.5,25.0,"),
        "{shifts}"
    );
    // a second run: another folder, the first one's files as they were
    let o = obs(vec![input("table.csv", table_drive(0.0))]);
    let (second, _) = write_csv(&o, &out).unwrap();
    assert_ne!(second, folder);
    assert_eq!(
        std::fs::read_to_string(folder.join("shifts.csv")).unwrap(),
        shifts
    );
    assert!(!folder.join("timing.csv").exists());
    let timing = std::fs::read_to_string(second.join("timing.csv")).unwrap();
    assert!(timing.starts_with("side,rpm_from,rpm_to,load_from,load_to,median,count,thin\n"));
    assert!(
        timing.contains(&format!(
            "These recordings,1600,2000,20,30,{:.2},3,yes\n",
            known(2, 3) - 0.25
        )),
        "{timing}"
    );
    // inside a working tree: refused, nothing written
    let repo = dir.join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    let err = write_csv(&o, &repo.join("out")).unwrap_err();
    assert!(err.contains("inside a git repository"), "{err}");
    assert!(!repo.join("out").exists());
    // a relative folder not there yet, in the working tree the tests run in (when they run in one): judged from here
    let here = crate::backup::work_tree_of(Path::new("."));
    let rel = Path::new("observed-test-not-there");
    if here.is_some() {
        assert!(write_csv(&o, rel).is_err());
        assert!(!rel.exists());
    }
}

#[test]
fn a_median_and_the_bands_in_words() {
    assert_eq!(median(&mut [3.0, 1.0, 2.0]), Some(2.0));
    assert_eq!(median(&mut [4.0, 1.0, 2.0, 3.0]), Some(2.5));
    assert_eq!(median(&mut []), None);
    assert_eq!(band(LOAD, 9), "90-100");
    assert_eq!(band(RPM, 3), "1,600-2,000");
    assert_eq!(thousands(12345.0), "12,345");
    assert_eq!(lockup_state("ON"), Some(true));
    assert_eq!(lockup_state("off"), Some(false));
    assert_eq!(lockup_state("1.00"), Some(true));
    assert_eq!(lockup_state("maybe"), None);
    assert_eq!(
        (gear_of(3.0), gear_of(0.0), gear_of(2.5)),
        (Some(3), None, None)
    );
    assert_eq!(Change::Down(3, 2).words(), "3-2 downshift");
    assert_eq!(Change::LockOff(None).words(), "lock-up off");
}

/// ICA-268: the knock values had no unit before, and degrees since: one column either way, so the drives before a change
/// of tune are pooled with the ones after it. Any other column keeps its name.
#[test]
fn knock_columns_with_and_without_their_unit_are_one() {
    let unit = "Knock feedback value (700 22 105C) [°]";
    for old in [
        "Knock feedback value (700 22 105C)",
        "Knock feedback value (700 22 105C) []",
        unit,
    ] {
        assert_eq!(super::pooled_name(old), unit);
    }
    let other = "Knock feedback value (7E0 21 01)";
    assert_eq!(super::pooled_name(other), other);
}
