//! A recording sorted onto a table's own axes (ICA-120): each reading counted in the cell its operating point belongs
//! to, with how many readings each cell got and the mean there of any value of the recording. The axes are breakpoints
//! (`icarus_core::table::Breakpoints`), a definition's table read from an image or any others; the table over engine
//! speed and load on the Logs page (`super::grid`) is one use of it. What it never does quietly: a reading without the
//! axis value is left out (never counted at 0), a reading past an end of an axis is counted as outside and goes in the
//! edge cell only when that is asked for, and a cell with fewer readings than the minimum shows its count and no mean.
//! Offline: only numbers already read are worked on.

use super::{compare, Cell, LeftOut, Series, Value, WARM_C};
use icarus_core::table::{Breakpoints, Ends, Map, Side};

/// Which cell a reading belongs to on one axis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    /// The breakpoint it is nearest to: a map's cell holds the value at its breakpoint, so the readings around a
    /// breakpoint are the ones that say something about that cell.
    Nearest,
    /// The last breakpoint at or before it: each breakpoint is the start of a band that runs to the next.
    From,
}

/// One side of the table: the recording's column that is read along it, the breakpoints, and how a cell is picked.
#[derive(Clone, Copy, Debug)]
pub struct On<'a> {
    pub col: usize,
    pub at: &'a Breakpoints,
    pub pick: Pick,
}

/// What becomes of a reading past the first or last breakpoint of an axis. It is counted as outside either way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outside {
    /// Left out of the cells.
    Apart,
    /// Counted in the edge cell too: for an engine computer that holds the end value there (`Ends::Clamp`), the edge
    /// cell is the one in use.
    Edge,
}

/// A recording on a table's axes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Binned {
    /// cells[row][column]: rows along `y`, columns along `x`; one row or one column where that side was not given.
    pub cells: Vec<Vec<Cell>>,
    /// Readings counted in a cell.
    pub binned: usize,
    /// Readings past an end of an axis: left out with `Outside::Apart`, among `binned` with `Outside::Edge`.
    pub outside: usize,
    /// Readings left out because the recording has no number for an axis there.
    pub missing: usize,
    /// Readings `keep` turned away, before anything else was looked at.
    pub turned_away: usize,
}

/// The rows of `s` that `keep` lets through, each counted in the cell its readings of the `x` and `y` columns pick, and
/// each of `values` summed there. A side not given is one cell wide (a curve has one axis). A row lacking a value still
/// counts in its cell's rows and is left out of that value's mean only (`Cell::count` is the value's own count).
pub fn bin(
    s: &Series,
    x: Option<On>,
    y: Option<On>,
    keep: impl Fn(usize) -> bool,
    values: &[Value],
    outside: Outside,
) -> Binned {
    let wide = |on: &Option<On>| on.map_or(1, |o| o.at.len());
    let mut out = Binned {
        cells: vec![vec![Cell::of(values.len()); wide(&x)]; wide(&y)],
        ..Default::default()
    };
    // the cell row `i` picks on one side and whether it is past an end; None without a number there
    let pick = |on: &Option<On>, i: usize| -> Option<(usize, bool)> {
        let Some(on) = on else {
            return Some((0, false));
        };
        let v = s.cols.get(on.col)?.get(i).copied().flatten()?;
        // held at the ends: past one, the cell picked is the edge cell
        let place = on.at.place(v, Ends::Clamp)?;
        let cell = match on.pick {
            Pick::Nearest => place.nearest(),
            Pick::From => place.from(),
        };
        Some((cell, place.side != Side::Within))
    };
    for i in 0..s.t.len() {
        if !keep(i) {
            out.turned_away += 1;
            continue;
        }
        let (Some((col, x_out)), Some((row, y_out))) = (pick(&x, i), pick(&y, i)) else {
            out.missing += 1;
            continue;
        };
        if x_out || y_out {
            out.outside += 1;
            if outside == Outside::Apart {
                continue;
            }
        }
        out.binned += 1;
        out.cells[row][col].take(i, values);
    }
    out
}

/// What `histogram` is asked: the recording's column for each axis the table has (a name, or enough of one to match one
/// column), the value to average in each cell if any, the fewest readings a mean is given for, and what becomes of the
/// readings past the axes.
#[derive(Clone, Copy, Debug)]
pub struct Ask<'a> {
    pub x: Option<&'a str>,
    pub y: Option<&'a str>,
    pub value: Option<&'a str>,
    pub min_hits: usize,
    pub outside: Outside,
}

impl Default for Ask<'_> {
    fn default() -> Self {
        Ask {
            x: None,
            y: None,
            value: None,
            min_hits: compare::MIN_ROWS,
            outside: Outside::Apart,
        }
    }
}

/// The column named `name`: the one called exactly that (any case, with or without its unit), else the only one whose
/// name holds it.
pub fn column(s: &Series, name: &str) -> Result<usize, String> {
    let want = name.trim().to_lowercase();
    let lower: Vec<String> = s.names.iter().map(|n| n.to_lowercase()).collect();
    let bare = |n: &str| n.split(" [").next().unwrap_or(n).to_string();
    if let Some(i) = lower.iter().position(|n| *n == want || bare(n) == want) {
        return Ok(i);
    }
    let hits: Vec<usize> = (0..lower.len())
        .filter(|i| lower[*i].contains(&want))
        .collect();
    match hits.as_slice() {
        [i] => Ok(*i),
        [] => Err(format!(
            "the recording has no column named \"{name}\"; it has: {}",
            s.names.join("; ")
        )),
        many => Err(format!(
            "\"{name}\" fits {} columns ({}); give more of the name",
            many.len(),
            many.iter()
                .map(|i| s.names[*i].as_str())
                .collect::<Vec<_>>()
                .join("; ")
        )),
    }
}

/// A number as short as it can be said: a breakpoint or a count's label.
fn short(v: f64) -> String {
    format!("{v}")
}

/// One recording on one table's axes, in words and tables (Markdown): how many readings fell in each cell (each counted
/// in the cell whose breakpoints it is nearest to) and, when a value is asked for, its mean in each cell that
/// `ask.min_hits` readings or more had it in. The readings the summary leaves out of its trims (warming up, fuel cut
/// while coasting: `LeftOut`) are left out here, and every reading left out is counted and said. `name` is the
/// recording's name and `table` the table's title; `map` gives the axes.
pub fn histogram(
    name: &str,
    s: &Series,
    table: &str,
    map: &Map,
    ask: &Ask,
) -> Result<String, String> {
    let side = |given: Option<&str>, at: &Breakpoints, which: &str, flag: &str| {
        match given {
        Some(_) if at.len() == 1 => Err(format!(
            "\"{table}\" has one {which}: there is no axis there to put a column on (leave --{flag} out)"
        )),
        Some(n) => Ok(Some(column(s, n)?)),
        None if at.len() == 1 => Ok(None),
        None => Err(format!(
            "\"{table}\" has {} {which}s: say which column of the recording goes along them with --{flag} NAME",
            at.len()
        )),
    }
    };
    let (x, y) = (
        side(ask.x, map.x(), "column", "x")?,
        side(ask.y, map.y(), "row", "y")?,
    );
    let value = ask.value.map(|n| column(s, n)).transpose()?;
    let on = |col: Option<usize>, at| {
        col.map(|col| On {
            col,
            at,
            pick: Pick::Nearest,
        })
    };
    let left = LeftOut::of(s);
    let read = |i: usize| value.and_then(|c| s.cols[c][i]);
    let values: &[Value] = if value.is_some() { &[&read] } else { &[] };
    let b = bin(
        s,
        on(x, map.x()),
        on(y, map.y()),
        |i| left.keeps(i),
        values,
        ask.outside,
    );

    let mut o = format!("# {name} on \"{table}\"\n\n");
    let axis = |col: Option<usize>, at: &Breakpoints, which: &str| {
        col.map(|c| {
            let v = at.values();
            format!(
                "{which}: {} on {} breakpoints, {} to {}. ",
                s.names[c],
                v.len(),
                short(v[0]),
                short(v[v.len() - 1])
            )
        })
        .unwrap_or_default()
    };
    o.push_str(&axis(x, map.x(), "Columns"));
    o.push_str(&axis(y, map.y(), "Rows"));
    o.push_str("Each reading is counted in the cell whose breakpoints it is nearest to.\n\n");
    let warming = left.warming.iter().filter(|w| **w).count();
    o.push_str(&format!(
        "{} readings: {} in the table, {} past the ends of its axes ({}), {} with no reading of an axis, {} warming up \
         (coolant under {WARM_C:.0} °C, {:.0} °F) and {} in fuel cut while coasting, both left out.\n",
        s.t.len(),
        b.binned,
        b.outside,
        match ask.outside {
            Outside::Apart => "left out",
            Outside::Edge => "counted in the edge cells",
        },
        b.missing,
        warming,
        WARM_C * 1.8 + 32.0,
        b.turned_away - warming,
    ));
    let mut grid = |title: &str, cell: &dyn Fn(&Cell) -> String| {
        o.push_str(&format!("\n## {title}\n\n|  |"));
        for v in map.x().values() {
            o.push_str(&format!(
                " {} |",
                if x.is_some() {
                    short(*v)
                } else {
                    String::new()
                }
            ));
        }
        o.push_str(&format!("\n|---|{}\n", "---:|".repeat(map.x().len())));
        for (row, v) in b.cells.iter().zip(map.y().values()) {
            o.push_str(&format!(
                "| {} |",
                if y.is_some() {
                    short(*v)
                } else {
                    String::new()
                }
            ));
            for c in row {
                o.push_str(&format!(" {} |", cell(c)));
            }
            o.push('\n');
        }
    };
    grid("Readings in each cell", &|c| c.rows.to_string());
    if let Some(v) = value {
        grid(
            &format!(
                "{}: the mean in each cell ({} reading{} of it or more)",
                s.names[v],
                ask.min_hits,
                if ask.min_hits == 1 { "" } else { "s" }
            ),
            &|c| {
                c.mean_of(0, ask.min_hits)
                    .map(|m| format!("{m:.2}"))
                    .unwrap_or_default()
            },
        );
    }
    Ok(o)
}

#[cfg(test)]
mod tests {
    use super::*;
    use icarus_core::def::Kind;
    use icarus_core::rom::Rom;

    fn axis(v: &[f64]) -> Breakpoints {
        Breakpoints::new(v.to_vec()).unwrap()
    }

    fn on(col: usize, at: &Breakpoints) -> Option<On<'_>> {
        Some(On {
            col,
            at,
            pick: Pick::Nearest,
        })
    }

    fn counts(b: &Binned) -> Vec<Vec<usize>> {
        b.cells
            .iter()
            .map(|r| r.iter().map(|c| c.rows).collect())
            .collect()
    }

    /// A made-up recording: engine speed, engine load and a trim, in round numbers.
    const LOG: &str =
        "time_s,\"Engine speed [rpm]\",\"Engine load [%]\",\"Short-term fuel trim, bank 1 [%]\"\n\
                       0,1000,20,2\n\
                       1,1400,30,4\n\
                       2,2000,39,6\n\
                       3,2100,41,-2\n\
                       4,3000,60,-4\n\
                       5,2600,55,\n\
                       6,,40,9\n\
                       7,2000,,9\n\
                       8,900,20,1\n\
                       9,3100,61,3\n\
                       10,1500,40,8\n";

    /// A definition written for this test in the layout XDF files use: a 2 x 3 map whose columns are engine speed
    /// breakpoints stored in the image and whose rows are load breakpoints stored in the image.
    const DEF: &str = r#"<XDFFORMAT version="1.70">
  <XDFHEADER>
    <deftitle>Made up</deftitle>
    <BASEOFFSET offset="0" subtract="0" />
    <DEFAULTS datasizeinbits="8" sigdigits="2" outputtype="1" signed="0" lsbfirst="0" float="0" />
  </XDFHEADER>
  <XDFTABLE uniqueid="0x20">
    <title>Fuel map</title>
    <XDFAXIS id="x">
      <EMBEDDEDDATA mmedaddress="0x00" mmedelementsizebits="8" />
      <indexcount>3</indexcount>
      <MATH equation="X*100"><VAR id="X" /></MATH>
    </XDFAXIS>
    <XDFAXIS id="y">
      <EMBEDDEDDATA mmedaddress="0x08" mmedelementsizebits="8" />
      <indexcount>2</indexcount>
      <MATH equation="X"><VAR id="X" /></MATH>
    </XDFAXIS>
    <XDFAXIS id="z">
      <EMBEDDEDDATA mmedaddress="0x10" mmedelementsizebits="8" mmedrowcount="2" mmedcolcount="3" />
      <MATH equation="X"><VAR id="X" /></MATH>
    </XDFAXIS>
  </XDFTABLE>
</XDFFORMAT>"#;

    /// The made-up definition's map from a made-up image: columns at 1000, 2000 and 3000 rpm, rows at 20 and 60 %.
    fn fuel_map() -> Map {
        let def = icarus_core::def::parse_any(DEF.as_bytes())
            .unwrap()
            .definition;
        let mut image = vec![0u8; 0x20];
        image[0x00..0x03].copy_from_slice(&[10, 20, 30]);
        image[0x08..0x0A].copy_from_slice(&[20, 60]);
        image[0x10..0x16].copy_from_slice(&[1, 2, 3, 4, 5, 6]);
        let Kind::Table(t) = &def.element("Fuel map").unwrap().kind else {
            panic!()
        };
        def.map(&Rom::new(image), t).unwrap()
    }

    #[test]
    fn a_written_log_bins_onto_a_written_definitions_axes() {
        let map = fuel_map();
        assert_eq!(map.x().values(), &[1000.0, 2000.0, 3000.0]);
        assert_eq!(map.y().values(), &[20.0, 60.0]);
        let s = super::super::series(LOG).unwrap();
        let trim = |i: usize| s.cols[2][i];
        let b = bin(
            &s,
            on(0, map.x()),
            on(1, map.y()),
            |_| true,
            &[&trim],
            Outside::Apart,
        );
        // by hand: 1000/20 and 1400/30 are nearest 1000 rpm, 20 %; 2000/39 is nearest 2000, 20; 1500/40 is halfway on
        // both axes and goes to the later cell on each (2000, 60) with 2100/41; 3000/60 and 2600/55 are nearest 3000, 60
        assert_eq!(counts(&b), [[2, 1, 0], [0, 2, 2]]);
        assert_eq!(
            (b.binned, b.outside, b.missing, b.turned_away),
            (7, 2, 2, 0),
            "900 rpm and 3100 rpm, 61 % are past the ends; a row lacks engine speed and one lacks load"
        );
        // the means: (2 + 4) / 2, 6, (-2 + 8) / 2, and -4 alone (2600/55 has no trim: in the cell, not in its mean)
        assert_eq!(b.cells[0][0].mean(0), Some(3.0));
        assert_eq!(b.cells[0][1].mean(0), Some(6.0));
        assert_eq!(b.cells[1][1].mean(0), Some(3.0));
        assert_eq!(b.cells[1][2].mean(0), Some(-4.0));
        assert_eq!((b.cells[1][2].rows, b.cells[1][2].count(0)), (2, 1));
        assert_eq!(b.cells[0][2].mean(0), None, "a cell nothing fell in");
        // the minimum: two readings or more
        let means = |min| -> Vec<Vec<Option<f64>>> {
            b.cells
                .iter()
                .map(|r| r.iter().map(|c| c.mean_of(0, min)).collect())
                .collect()
        };
        assert_eq!(
            means(2),
            [[Some(3.0), None, None], [None, Some(3.0), None]],
            "one reading in a cell, and two rows of which one had the value, are under the minimum"
        );
        assert_eq!(means(3), [[None; 3]; 2]);
    }

    #[test]
    fn past_the_ends_is_counted_apart_or_in_the_edge_cells_when_asked() {
        let map = fuel_map();
        let s = super::super::series(LOG).unwrap();
        let b = bin(
            &s,
            on(0, map.x()),
            on(1, map.y()),
            |_| true,
            &[],
            Outside::Edge,
        );
        // 900/20 joins 1000/20; 3100/61 joins 3000/60; still said as outside
        assert_eq!(counts(&b), [[3, 1, 0], [0, 2, 3]]);
        assert_eq!((b.binned, b.outside, b.missing), (9, 2, 2));
        // on a breakpoint is within, the first and the last included
        let at = axis(&[1000.0, 2000.0, 3000.0]);
        let log = "time_s,\"Engine speed [rpm]\"\n0,1000\n1,2000\n2,3000\n3,999.99\n4,3000.01\n";
        let s = super::super::series(log).unwrap();
        let b = bin(&s, on(0, &at), None, |_| true, &[], Outside::Apart);
        assert_eq!(counts(&b), [[1, 1, 1]]);
        assert_eq!((b.binned, b.outside), (3, 2));
    }

    #[test]
    fn one_breakpoint_falling_and_repeated_axes_and_rows_turned_away() {
        let log = "time_s,\"Engine speed [rpm]\",\"Coolant temperature [°C]\"\n\
                   0,1000,90\n1,2400,90\n2,2600,90\n3,4100,90\n4,500,90\n5,3000,40\n6,nan,90\n7,inf,90\n";
        let s = super::super::series(log).unwrap();
        let rpm = |at: &[f64], pick| {
            let at = axis(at);
            let b = bin(
                &s,
                Some(On {
                    col: 0,
                    at: &at,
                    pick,
                }),
                None,
                |i| s.cols[1][i].is_some_and(|c| c >= 70.0),
                &[],
                Outside::Apart,
            );
            (counts(&b)[0].clone(), b.outside, b.missing, b.turned_away)
        };
        // falling: 4000, 3000, 2000, 1000; 2400 is nearest 2000, 2600 nearest 3000; 4100 and 500 are past the ends
        assert_eq!(
            rpm(&[4000.0, 3000.0, 2000.0, 1000.0], Pick::Nearest),
            (vec![0, 1, 1, 1], 2, 2, 1),
            "a reading that is not a number is missing, never a cell; the cold row is turned away"
        );
        // bands on a falling axis start at each breakpoint and run to the next one down
        assert_eq!(
            rpm(&[4000.0, 3000.0, 2000.0, 1000.0], Pick::From).0,
            vec![0, 2, 0, 1]
        );
        // one breakpoint: only a reading on it is within
        assert_eq!(rpm(&[1000.0], Pick::Nearest), (vec![1], 4, 2, 1));
        // a repeated breakpoint: readings below the step go to the earlier, readings on or above it to the later
        assert_eq!(
            rpm(&[1000.0, 2500.0, 2500.0, 4000.0], Pick::Nearest).0,
            vec![1, 1, 1, 0]
        );
        // bands: from each breakpoint to the next; the last breakpoint is a band of its own
        assert_eq!(
            rpm(&[1000.0, 2400.0, 2600.0], Pick::From),
            (vec![1, 1, 1], 2, 2, 1)
        );
    }

    #[test]
    fn the_histogram_in_words_leaves_out_what_the_summary_leaves_out() {
        // made up: a warm cruise, a cold start, a coast in fuel cut
        let log = "time_s,\"Engine speed [rpm]\",\"Engine load [%]\",\"Vehicle speed [km/h]\",\"Coolant temperature [°C]\",\"Short-term fuel trim, bank 1 [%]\",\"Long-term fuel trim, bank 1 [%]\",\"O2 sensor bank 1 sensor 2 [V]\"\n\
                   0,1000,20,0,40,9,0,0.7\n\
                   1,1000,20,30,90,2,1,0.7\n\
                   2,1100,22,30,90,4,1,0.7\n\
                   3,2900,58,80,90,-2,1,0.7\n\
                   4,2000,20,60,90,0,1,0.05\n\
                   5,5000,60,90,90,3,1,0.7\n";
        let s = super::super::series(log).unwrap();
        let map = fuel_map();
        let ask = Ask {
            x: Some("engine speed"),
            y: Some("Engine load [%]"),
            value: Some("short-term fuel trim"),
            min_hits: 2,
            outside: Outside::Apart,
        };
        assert_eq!(
            histogram("drive.csv", &s, "Fuel map", &map, &ask).unwrap(),
            "# drive.csv on \"Fuel map\"\n\n\
             Columns: Engine speed [rpm] on 3 breakpoints, 1000 to 3000. Rows: Engine load [%] on 2 breakpoints, 20 to 60. \
             Each reading is counted in the cell whose breakpoints it is nearest to.\n\n\
             6 readings: 3 in the table, 1 past the ends of its axes (left out), 0 with no reading of an axis, 1 warming \
             up (coolant under 70 °C, 158 °F) and 1 in fuel cut while coasting, both left out.\n\n\
             ## Readings in each cell\n\n\
             |  | 1000 | 2000 | 3000 |\n|---|---:|---:|---:|\n| 20 | 2 | 0 | 0 |\n| 60 | 0 | 0 | 1 |\n\n\
             ## Short-term fuel trim, bank 1 [%]: the mean in each cell (2 readings of it or more)\n\n\
             |  | 1000 | 2000 | 3000 |\n|---|---:|---:|---:|\n| 20 | 3.00 |  |  |\n| 60 |  |  |  |\n"
        );
        // asked to hold the ends: the reading at 5000 rpm is in the edge cell, and still said
        let edge = histogram(
            "drive.csv",
            &s,
            "Fuel map",
            &map,
            &Ask {
                value: None,
                outside: Outside::Edge,
                ..ask
            },
        )
        .unwrap();
        assert!(
            edge.contains(
                "4 in the table, 1 past the ends of its axes (counted in the edge cells)"
            ),
            "{edge}"
        );
        assert!(edge.contains("| 60 | 0 | 0 | 2 |"), "{edge}");
        assert!(!edge.contains("the mean"), "{edge}");
        // what cannot be done says why
        let err = |ask: Ask| histogram("drive.csv", &s, "Fuel map", &map, &ask).unwrap_err();
        assert_eq!(
            err(Ask { y: None, ..ask }),
            "\"Fuel map\" has 2 rows: say which column of the recording goes along them with --y NAME"
        );
        assert_eq!(
            err(Ask {
                value: Some("fuel trim"),
                ..ask
            }),
            "\"fuel trim\" fits 2 columns (Short-term fuel trim, bank 1 [%]; Long-term fuel trim, bank 1 [%]); give \
             more of the name"
        );
        assert!(err(Ask {
            x: Some("boost"),
            ..ask
        })
        .starts_with("the recording has no column named \"boost\"; it has: Engine speed [rpm]; "));
        let curve = Map::curve(axis(&[1000.0, 3000.0]), vec![1.0, 2.0]).unwrap();
        assert_eq!(
            histogram("drive.csv", &s, "Idle curve", &curve, &ask).unwrap_err(),
            "\"Idle curve\" has one row: there is no axis there to put a column on (leave --y out)"
        );
        let along = histogram(
            "drive.csv",
            &s,
            "Idle curve",
            &curve,
            &Ask {
                y: None,
                value: None,
                ..ask
            },
        )
        .unwrap();
        assert!(
            along.contains("|  | 1000 | 3000 |\n|---|---:|---:|\n|  | 2 | 1 |\n"),
            "{along}"
        );
        assert_eq!(Ask::default().min_hits, compare::MIN_ROWS);
    }
}
