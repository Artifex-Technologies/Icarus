//! Events in a recording (ICA-179): each change of a state-like value (a lock, a door, the gear, 4WD, cruise, the A/C
//! clutch) with its time and the other values at that moment, from a drive recording or an `icarus obd data --every
//! --csv` file. Only the file is read.
//!
//! **State-like**, decided from how the recording writes the value (the file carries no definition, but the recorder and
//! `obd data` write a value with named states or on/off bits as its words, and a number with its unit in the column's
//! name):
//! - a column whose readings are all words (not numbers), with at most `MOST_STATES` different ones: a module value with
//!   named states ("locked", "open", "4H");
//! - a column whose readings are all whole numbers, with at most `MOST_STATES` different ones, that is not a counter: a
//!   bit or a gear number written as a number. A counter is a value whose name says it counts ("count", "counter",
//!   "cycles"), rising or not (a misfire count starts again at every trip); a gear that only upshifts in a short drive
//!   is still a state.
//!
//! A column whose name ends in a bracketed unit is never one, the empty unit `[]` included: the recorder writes every
//! standard value that way ("Warm-ups since codes cleared []", engine speed, temperatures), a module value with a unit
//! too, and a module's raw answers end in `[hex]`.
//!
//! **Flicker.** A state counts only once it holds for `HOLD` reads of that value in a row; a change is listed at the
//! first of them. The first state is taken the same way, so a glitch on the very first read is no event either. A
//! state read once between two of another (a read glitch: "closed, open, closed") is no event, and the summary says
//! how many such were passed over. A state read once on the way from one to a third (a gear read every second and a half:
//! "3, 4, 5") is no glitch: both changes are listed (ICA-270).
//!
//! **Once each.** A value two modules answer to the same request (my truck's lock-up state, at the engine computer and the
//! transmission's) is listed from the first of them.
//!
//! The file is read once, row by row, keeping for each column only what can still make it state-like: its few states
//! and, for each reading, the row and which state (a column is let go as soon as a reading rules it out).

use super::{data_lines, split};

/// The most states a value may take to count as state-like.
pub const MOST_STATES: usize = 8;
/// Reads in a row a new state must hold to be an event.
pub const HOLD: usize = 2;
/// The most events listed in words; the rest are counted.
pub const MOST_LISTED: usize = 40;
/// A reading older than this (seconds) at an event's moment is shown with its age.
const OLD_S: f64 = 5.0;
/// Words in a value's name that say it counts.
const COUNTS: &[&str] = &["count", "counter", "cycles"];

/// One change of a state-like value.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    /// Seconds from the recording's first row.
    pub at: f64,
    /// The value, as its column names it.
    pub name: String,
    pub from: String,
    pub to: String,
    /// The other values at that moment: the vehicle's speed (as it reports it) and engine speed when recorded, then the
    /// last reading of each other state-like value that changed in this recording, as (name, reading).
    pub with: Vec<(String, String)>,
}

/// What a recording's state-like values did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Events {
    /// The state-like columns found, by name.
    pub states: Vec<String>,
    pub list: Vec<Event>,
    /// Changes that did not hold for `HOLD` reads (a read glitch, or a change on the recording's last read).
    pub passed_over: usize,
}

/// A column's unit when its name ends in one in brackets (`"Vehicle speed [km/h]"`, or `[]` for none).
fn bracketed(name: &str) -> Option<&str> {
    name.rsplit_once(" [")
        .and_then(|(_, u)| u.strip_suffix(']'))
        .map(str::trim)
}

/// A reading as shown: a whole number without its ".00".
fn shown(cell: &str) -> String {
    match cell.parse::<f64>() {
        Ok(x) if x.fract() == 0.0 => format!("{x:.0}"),
        _ => cell.to_string(),
    }
}

/// A column that may still be state-like, as read so far.
struct Col {
    /// Its index among the value columns.
    at: usize,
    /// Its different readings, as written.
    states: Vec<String>,
    /// Each reading: its row, and which of `states`.
    cells: Vec<(u32, u8)>,
    words: bool,
    numbers: bool,
}

impl Col {
    /// Takes `cell` (trimmed, not empty) read at `row`; false when it rules the column out.
    fn take(&mut self, row: u32, cell: &str) -> bool {
        let state = match self.states.iter().position(|s| s == cell) {
            Some(i) => i,
            None if self.states.len() < MOST_STATES => {
                self.states.push(cell.to_string());
                self.states.len() - 1
            }
            None => return false,
        };
        match cell.parse::<f64>() {
            Ok(x) if x.fract() != 0.0 => return false,
            Ok(_) => self.numbers = true,
            Err(_) => self.words = true,
        }
        if self.words && self.numbers {
            return false;
        }
        self.cells.push((row, state as u8));
        true
    }

    /// Whether, read to the end, it is a counter: numbers under a name that says it counts.
    fn counter(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.numbers && COUNTS.iter().any(|w| name.contains(w))
    }

    /// Its reading at or before `row`, and the row it was read at.
    fn at_row(&self, row: u32) -> Option<(&str, u32)> {
        let n = self.cells.partition_point(|(r, _)| *r <= row);
        n.checked_sub(1).map(|k| {
            let (r, state) = self.cells[k];
            (self.states[state as usize].as_str(), r)
        })
    }
}

/// A module value's name and request, whichever module it was asked of: ("Lock up state", "22 1620") of
/// "Lock up state (701 22 1620)".
fn asked(name: &str) -> Option<(&str, &str)> {
    let (value, at) = name.strip_suffix(')')?.rsplit_once(" (")?;
    Some((value, at.split_once(' ')?.1))
}

/// A number column kept for the moment of each event (the speed, engine speed): (row, value) for each reading.
type Numbers = Vec<(u32, f32)>;

fn number_at(col: &Numbers, row: u32) -> Option<f32> {
    let n = col.partition_point(|(r, _)| *r <= row);
    n.checked_sub(1).map(|k| col[k].1)
}

/// The events in a recording's text (a drive recording or an `obd data --csv` file: a time column, then the values).
pub fn find(text: &str) -> Events {
    let mut lines = data_lines(text);
    let Some(head) = lines.next() else {
        return Events::default();
    };
    let names: Vec<String> = split(head)
        .iter()
        .skip(1)
        .map(|h| h.trim().to_string())
        .collect();
    // the speed (in mph) and engine speed, for each event's moment
    let find_col = |want: &str| {
        names.iter().position(|n| {
            let n = n.to_lowercase();
            n.contains(want) && !n.starts_with("gps")
        })
    };
    let speed = find_col("vehicle speed");
    let to_mph = match speed.and_then(|c| bracketed(&names[c])) {
        Some("km/h") => 0.621371,
        _ => 1.0,
    };
    let rpm = find_col("engine speed");
    let (mut speeds, mut rpms): (Numbers, Numbers) = (Vec::new(), Vec::new());
    let mut cols: Vec<Col> = (0..names.len())
        .filter(|&c| bracketed(&names[c]).is_none())
        .map(|at| Col {
            at,
            states: Vec::new(),
            cells: Vec::new(),
            words: false,
            numbers: false,
        })
        .collect();
    let mut t: Vec<f64> = Vec::new();
    for l in lines {
        let f = split(l);
        let Some(at) = f.first().and_then(|x| x.trim().parse::<f64>().ok()) else {
            continue;
        };
        let row = t.len() as u32;
        t.push(at);
        let cell = |c: usize| f.get(c + 1).map(|x| x.trim()).filter(|x| !x.is_empty());
        for (col, keep) in [(speed, &mut speeds), (rpm, &mut rpms)] {
            if let Some(x) = col.and_then(cell).and_then(|x| x.parse::<f32>().ok()) {
                keep.push((row, x));
            }
        }
        cols.retain_mut(|c| cell(c.at).is_none_or(|x| c.take(row, x)));
    }
    let Some(&t0) = t.first() else {
        return Events::default();
    };
    cols.retain(|c| !c.cells.is_empty() && !c.counter(&names[c.at]));
    let mut seen: Vec<(&str, &str)> = Vec::new();
    cols.retain(|c| match asked(&names[c.at]) {
        Some(a) if seen.contains(&a) => false,
        Some(a) => {
            seen.push(a);
            true
        }
        None => true,
    });
    let moment = |row: u32, except: usize, moved: &[usize]| -> Vec<(String, String)> {
        let mut with = Vec::new();
        if let Some(x) = number_at(&speeds, row) {
            with.push(("speed".to_string(), format!("{:.0} mph", x as f64 * to_mph)));
        }
        if let Some(x) = number_at(&rpms, row) {
            with.push(("engine".to_string(), format!("{x:.0} rpm")));
        }
        for c in cols
            .iter()
            .filter(|c| c.at != except && moved.contains(&c.at))
        {
            if let Some((v, r)) = c.at_row(row) {
                let age = t[row as usize] - t[r as usize];
                let v = if age > OLD_S {
                    format!("{} ({age:.0} s before)", shown(v))
                } else {
                    shown(v)
                };
                with.push((names[c.at].clone(), v));
            }
        }
        with
    };
    let mut out = Events {
        states: cols.iter().map(|c| names[c.at].clone()).collect(),
        ..Default::default()
    };
    // each change: (the row, the column among `cols`, from, to)
    let mut changes: Vec<(u32, usize, u8, u8)> = Vec::new();
    for (k, c) in cols.iter().enumerate() {
        // the state held, and a new one being read: (which, the row it was first read at, reads so far)
        let mut held: Option<u8> = None;
        let mut new: Option<(u8, u32, usize)> = None;
        for &(row, v) in &c.cells {
            if held == Some(v) {
                if new.take().is_some() {
                    out.passed_over += 1;
                }
                continue;
            }
            new = match new {
                Some((n, at, reads)) if n == v => Some((n, at, reads + 1)),
                // read once on the way to a third state: passed through, not a glitch
                Some((n, at, _)) => {
                    match held {
                        Some(h) => {
                            changes.push((at, k, h, n));
                            held = Some(n);
                        }
                        None => out.passed_over += 1,
                    }
                    Some((v, row, 1))
                }
                None => Some((v, row, 1)),
            };
            let Some((n, at, _)) = new.filter(|x| x.2 >= HOLD) else {
                continue;
            };
            // the first state held is where the value starts, no event
            if let Some(h) = held {
                changes.push((at, k, h, n));
            }
            held = Some(n);
            new = None;
        }
        if new.is_some() {
            out.passed_over += 1;
        }
    }
    let mut moved: Vec<usize> = changes.iter().map(|c| cols[c.1].at).collect();
    moved.sort_unstable();
    moved.dedup();
    changes.sort_by_key(|c| c.0);
    out.list = changes
        .iter()
        .map(|&(row, k, from, to)| {
            let c = &cols[k];
            Event {
                at: t[row as usize] - t0,
                name: names[c.at].clone(),
                from: shown(&c.states[from as usize]),
                to: shown(&c.states[to as usize]),
                with: moment(row, c.at, &moved),
            }
        })
        .collect();
    out
}

/// The rule a value is taken as state-like by, and how flicker is handled, in words.
pub fn rule() -> String {
    format!(
        "a state-like value is one whose column names no unit (not even an empty [ ]) and whose readings are words, \
         or whole numbers that are not a counter (a value named for counting), with at most \
         {MOST_STATES} different ones; a state counts once it holds for {HOLD} reads in a row, and a change is listed \
         at the first (a state read once on the way to a third is listed too); speeds are as the vehicle reports them"
    )
}

/// The events in words, `most` of them at most: nothing for a recording without state-like values.
pub fn lines(e: &Events, most: usize) -> Vec<String> {
    if e.states.is_empty() {
        return Vec::new();
    }
    let mut v = Vec::new();
    if e.list.is_empty() {
        v.push(format!(
            "Events: none ({} held one state throughout; {}).",
            e.states.join(", "),
            rule()
        ));
    } else {
        let (moved, held): (Vec<&String>, Vec<&String>) = e
            .states
            .iter()
            .partition(|n| e.list.iter().any(|x| x.name == **n));
        let moved: Vec<&str> = moved.iter().map(|n| n.as_str()).collect();
        v.push(format!(
            "Events: {} change{} of {}{} ({}):",
            e.list.len(),
            if e.list.len() == 1 { "" } else { "s" },
            moved.join(", "),
            match held.len() {
                0 => String::new(),
                1 => "; 1 other held one state throughout".to_string(),
                n => format!("; {n} others held one state throughout"),
            },
            rule()
        ));
        for ev in e.list.iter().take(most) {
            let with: Vec<String> = ev.with.iter().map(|(n, x)| format!("{n} {x}")).collect();
            v.push(format!(
                "- {} {}: {} -> {}{}",
                super::limits::clock(ev.at),
                ev.name,
                ev.from,
                ev.to,
                if with.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", with.join(", "))
                }
            ));
        }
        if e.list.len() > most {
            v.push(format!(
                "- and {} more (icarus logs events FILE --all lists every one)",
                e.list.len() - most
            ));
        }
    }
    if e.passed_over > 0 {
        v.push(format!(
            "{} change{} read only once (a read glitch, or a change on the last read) {} not listed.",
            e.passed_over,
            if e.passed_over == 1 { "" } else { "s" },
            if e.passed_over == 1 { "is" } else { "are" }
        ));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A recording as the recorder writes it on the simulated vehicle: its `#` lines, the standard values, a door's
    /// state (module data with named states) and its raw answer, two rows a second.
    fn drive(door: &[&str]) -> String {
        let mut s = String::from(
            "# adapter: ELM327 v1.5\n# stand-in: the simulated vehicle\n# module data: sim (model year 2025)\n\
             # began: 2026-12-01 08:00:00\n# gps: none chosen: no positions in this recording\n\
             time_s,\"Engine speed [rpm]\",\"Vehicle speed [km/h]\",\"Coolant temperature [°C]\",\
             \"driver door (750 22 2001)\",\"750 22 2001 answer [hex]\"\n",
        );
        for (i, d) in door.iter().enumerate() {
            let kmh = if *d == "open" { 0.0 } else { 40.0 };
            s += &format!(
                "{:.2},700.00,{kmh:.2},90.00,{d},62 20 01 0{}\n",
                i as f64 * 0.5,
                (*d == "open") as u8
            );
        }
        s
    }

    /// ICA-179's acceptance: a door that opens and closes twice lists each of its four changes, with its time and the
    /// speed and engine speed then; the raw answer and the standard values are not states.
    #[test]
    fn a_door_toggling_lists_each_change() {
        let mut door = vec!["closed"; 4];
        door.extend(["open"; 4]);
        door.extend(["closed"; 4]);
        door.extend(["open"; 3]);
        door.extend(["closed"; 3]);
        let e = find(&drive(&door));
        assert_eq!(e.states, vec!["driver door (750 22 2001)"]);
        assert_eq!(e.list.len(), 4, "{:?}", e.list);
        let moves: Vec<(f64, &str, &str)> = e
            .list
            .iter()
            .map(|x| (x.at, x.from.as_str(), x.to.as_str()))
            .collect();
        assert_eq!(
            moves,
            vec![
                (2.0, "closed", "open"),
                (4.0, "open", "closed"),
                (6.0, "closed", "open"),
                (7.5, "open", "closed")
            ]
        );
        assert_eq!(
            e.list[0].with,
            vec![
                ("speed".to_string(), "0 mph".to_string()),
                ("engine".to_string(), "700 rpm".to_string())
            ]
        );
        assert_eq!(e.passed_over, 0);
        let said = lines(&e, MOST_LISTED);
        assert!(
            said[0].starts_with("Events: 4 changes of driver door"),
            "{said:?}"
        );
        assert_eq!(
            said[1],
            "- 0:02 driver door (750 22 2001): closed -> open (speed 0 mph, engine 700 rpm)"
        );
    }

    /// A read glitch (one read of another state between two of the same) is no event, and is counted as passed over;
    /// so is a change on the very last read.
    #[test]
    fn a_flicker_is_not_an_event() {
        let door = [
            "closed", "closed", "open", "closed", "closed", "open", "open", "closed",
        ];
        let e = find(&drive(&door));
        assert_eq!(e.list.len(), 1, "{:?}", e.list);
        assert_eq!(
            (e.list[0].from.as_str(), e.list[0].to.as_str()),
            ("closed", "open")
        );
        assert_eq!(e.passed_over, 2, "the glitch and the last read");
        assert!(lines(&e, MOST_LISTED)
            .last()
            .unwrap()
            .contains("2 changes read only once"));
    }

    /// An `obd data --every --csv` file (quoted states, numbers in the units shown): a lock with named states and an A/C
    /// clutch bit written as 0/1 with no unit are states, beside each other in each event; a temperature, a whole
    /// number with a unit, is not; a misfire count that only rises is a counter, not a state.
    #[test]
    fn an_obd_data_file() {
        let text = "time_s,\"750 door lock\",\"7C4 A/C clutch\",\"700 coolant temperature [°F]\",\"700 misfire count\"\n\
                    0.00,\"locked\",0,190.00,0\n\
                    1.00,\"locked\",0,190.00,1\n\
                    2.00,\"unlocked\",1,191.00,2\n\
                    3.00,\"unlocked\",1,191.00,3\n\
                    4.00,\"unlocked\",0,192.00,4\n\
                    5.00,\"unlocked\",0,192.00,5\n";
        let e = find(text);
        assert_eq!(e.states, vec!["750 door lock", "7C4 A/C clutch"]);
        let got: Vec<(f64, &str, &str, &str)> = e
            .list
            .iter()
            .map(|x| (x.at, x.name.as_str(), x.from.as_str(), x.to.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![
                (2.0, "750 door lock", "locked", "unlocked"),
                (2.0, "7C4 A/C clutch", "0", "1"),
                (4.0, "7C4 A/C clutch", "1", "0")
            ]
        );
        assert_eq!(
            e.list[0].with,
            vec![("7C4 A/C clutch".to_string(), "1".to_string())]
        );
    }

    /// The drive's summary (`summarize_file`, as `icarus mcp`'s `drive_logs` gives it) lists the events
    /// under the rest; a file of module values alone, with no trims or speed to summarize, still gets its events.
    #[test]
    fn the_summary_lists_them() {
        let dir = crate::test_home().join("events-summary");
        std::fs::create_dir_all(&dir).unwrap();
        let mut door = vec!["closed"; 4];
        door.extend(["open"; 4]);
        let drive_file = dir.join("drive-2026-12-01_080000.csv");
        std::fs::write(&drive_file, drive(&door)).unwrap();
        let s = crate::drivelog::summarize_file(&drive_file).unwrap();
        assert!(s.contains("readings over"), "{s}");
        assert!(s.contains("Events: 1 change of driver door"), "{s}");
        assert!(
            s.contains("- 0:02 driver door (750 22 2001): closed -> open"),
            "{s}"
        );
        let data_file = dir.join("doors.csv");
        std::fs::write(
            &data_file,
            "time_s,\"750 door lock\"\n0.00,\"locked\"\n1.00,\"locked\"\n2.00,\"unlocked\"\n3.00,\"unlocked\"\n",
        )
        .unwrap();
        let s = crate::drivelog::summarize_file(&data_file).unwrap();
        assert!(
            s.starts_with("# Drive log doors.csv\n\n4 readings over 3 seconds."),
            "{s}"
        );
        assert!(s.contains("No summary of trims or speeds"), "{s}");
        assert!(
            s.contains("- 0:02 750 door lock: locked -> unlocked"),
            "{s}"
        );
    }

    /// Review of ICA-179: a standard value with an empty unit (PID 30, "Warm-ups since codes cleared []") is no
    /// state, however few its values; a gear that only upshifts through five values in a short drive is a state, not a
    /// counter; a glitch on the very first read is no event.
    #[test]
    fn the_rule_s_edges() {
        let text = "time_s,\"Warm-ups since codes cleared []\",\"701 gear\",\"750 driver door\"\n\
                    0.0,3,1,open\n0.5,3,1,closed\n1.0,4,1,closed\n1.5,4,2,closed\n2.0,4,2,closed\n\
                    2.5,4,3,closed\n3.0,4,3,closed\n3.5,4,4,closed\n4.0,4,4,closed\n4.5,4,5,closed\n5.0,4,5,closed\n";
        let e = find(text);
        assert_eq!(e.states, vec!["701 gear", "750 driver door"]);
        let gear: Vec<(&str, &str)> = e
            .list
            .iter()
            .filter(|x| x.name == "701 gear")
            .map(|x| (x.from.as_str(), x.to.as_str()))
            .collect();
        assert_eq!(gear, vec![("1", "2"), ("2", "3"), ("3", "4"), ("4", "5")]);
        assert!(
            e.list.iter().all(|x| x.name != "750 driver door"),
            "the first read's glitch: {:?}",
            e.list
        );
        assert_eq!(e.passed_over, 1);
    }

    /// ICA-270, as my truck's drives have them: a gear read once on the way from one to a third is listed, one read once
    /// between two of another is not; the lock-up state two modules give is listed once; a misfire count that starts
    /// again is no state; a value that never moved is not repeated beside every change; and `most` caps the list.
    #[test]
    fn a_gear_passed_through_and_a_value_two_modules_give() {
        let text = "time_s,\"Gear (700 22 1621)\",\"Lock up state (700 22 1620)\",\"Lock up state (701 22 1620)\",\
                    \"Misfire count (700 22 10A5)\",\"Odometer unit (700 22 0103)\"\n\
                    0,3,off,off,1,Miles\n1,3,off,off,2,Miles\n2,4,,,0,Miles\n3,5,,,1,Miles\n4,5,,,2,Miles\n\
                    5,6,,,0,Miles\n6,5,,,0,Miles\n7,5,,,0,Miles\n8,5,on,on,0,Miles\n9,5,on,on,0,Miles\n";
        let e = find(text);
        assert_eq!(
            e.states,
            [
                "Gear (700 22 1621)",
                "Lock up state (700 22 1620)",
                "Odometer unit (700 22 0103)"
            ]
        );
        let got: Vec<(f64, &str, &str)> = e
            .list
            .iter()
            .map(|x| (x.at, x.from.as_str(), x.to.as_str()))
            .collect();
        assert_eq!(got, [(2.0, "3", "4"), (3.0, "4", "5"), (8.0, "off", "on")]);
        assert_eq!(e.passed_over, 1, "5, 6, 5");
        let beside = |i: usize| e.list[i].with.clone();
        let lock = |v: &str| vec![("Lock up state (700 22 1620)".to_string(), v.to_string())];
        assert_eq!(beside(0), lock("off"));
        assert_eq!(
            beside(2),
            [("Gear (700 22 1621)".to_string(), "5".to_string())]
        );
        let said = lines(&e, 2);
        assert!(said[0].contains("; 1 other held one state"), "{said:?}");
        assert!(said[3].starts_with("- and 1 more"), "{said:?}");
        assert_eq!(lines(&e, usize::MAX).len(), 5);
    }

    /// No state-like value: nothing said; state-like values that never changed: said once.
    #[test]
    fn nothing_to_say() {
        assert!(lines(
            &find("time_s,\"Engine speed [rpm]\"\n0.0,700\n0.5,710\n"),
            9
        )
        .is_empty());
        let still = find(&drive(&["closed"; 6]));
        assert!(still.list.is_empty());
        assert!(lines(&still, 9)[0]
            .starts_with("Events: none (driver door (750 22 2001) held one state"));
    }
}
