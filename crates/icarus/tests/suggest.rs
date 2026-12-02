//! ICA-128: `icarus obd suggest` through the command itself. `--from` compares files with no adapter (two short runs
//! written by hand, each too short alone, and a capture's transcript CSV), and a run on the simulated vehicle keeps no
//! file of timed reads, since the simulated vehicle is no vehicle. Each test gets a home of its own (HOME and the XDG
//! folders in a temp folder, removed after), so nothing of the real home is read or written. Every value is made up.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A home of the test's own, removed when dropped.
struct Home(PathBuf);

impl Home {
    fn new(tag: &str) -> Home {
        let dir = std::env::temp_dir().join(format!(
            "icarus-suggest-{tag}-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Home(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    /// A file in this home with `text` in it; its path as a command line takes it.
    fn file(&self, name: &str, text: &str) -> String {
        let p = self.0.join(name);
        std::fs::write(&p, text).unwrap();
        p.to_string_lossy().into_owned()
    }

    /// `icarus ARGS` in this home, with no default adapter and no read-only variable.
    fn icarus(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_icarus"))
            .args(args)
            .env("HOME", self.path())
            .env("XDG_CONFIG_HOME", self.path().join("config"))
            .env("XDG_STATE_HOME", self.path().join("state"))
            .env("XDG_DATA_HOME", self.path().join("data"))
            .env("ICARUS_UNITS", "us")
            .env_remove("ICARUS_ADAPTER")
            .env_remove("ICARUS_READ_ONLY")
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap()
    }

    /// Every file under this home, as paths from it.
    fn files(&self) -> Vec<String> {
        fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, root, out);
                } else {
                    out.push(p.strip_prefix(root).unwrap().to_string_lossy().into_owned());
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.0, &self.0, &mut out);
        out.sort();
        out
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// A short run as `obd suggest` keeps one: engine speed read every half second (twelve times, from `start` rpm in
/// steps of 200 up then down), and module 7E0's 22 1F06 a quarter second after each, carrying engine speed x 2 high
/// byte first beside a named byte.
fn short_run(start: f64) -> String {
    let mut o = String::from(
        "# Icarus: the timed reads of one icarus obd suggest run (set truck)\n# named: 7E0 22 1F06: 2+1\n\
         time_s,clock_utc,module,service,request,answer\n",
    );
    let rpm = |i: usize| start + 200.0 * (if i < 7 { i } else { 12 - i }) as f64;
    for i in 0..13 {
        let t = i as f64 * 0.5;
        let raw = ((rpm(i) * 4.0) as u16).to_be_bytes();
        o += &format!(
            "{t:.3},,7DF,current data,01 0C,41 0C {:02X} {:02X}\n",
            raw[0], raw[1]
        );
        if i < 12 {
            // halfway to the next read
            let v = (rpm(i) + rpm(i + 1)) / 2.0;
            let raw = ((v * 2.0) as u16).to_be_bytes();
            o += &format!(
                "{:.3},,7E0,read data by identifier,22 1F 06,62 1F 06 {:02X} {:02X} 33\n",
                t + 0.25,
                raw[0],
                raw[1]
            );
        }
    }
    o
}

/// Two short runs, each too short alone, find engine speed together; neither file is changed, and no adapter is asked.
#[test]
fn two_runs_from_files_find_what_neither_finds_alone() {
    let home = Home::new("from");
    let a = home.file("a.txt", &short_run(800.0));
    let b = home.file("b.txt", &short_run(1200.0));
    let before = home.files();
    let alone = home.icarus(&["obd", "suggest", "--from", &a]);
    assert!(alone.status.success(), "{}", text(&alone.stderr));
    assert!(
        text(&alone.stdout).contains("Nothing follows a standard value closely enough"),
        "{}",
        text(&alone.stdout)
    );
    let both = home.icarus(&["obd", "suggest", "--from", &a, &b]);
    let out = text(&both.stdout);
    assert!(both.status.success(), "{out}\n{}", text(&both.stderr));
    assert!(
        out.contains("7E0 22 1F06, bytes 0-1 (u16, high byte first): follows engine speed (r 1.000 over 24 reads, weak)")
            && out.contains("engine speed = raw x 0.5"),
        "{out}"
    );
    // the named byte is left alone, as the file says
    assert!(!out.contains("byte 2"), "{out}");
    // a module ID among the files is a module to compare, not a file
    let only = |m: &str| text(&home.icarus(&["obd", "suggest", "--from", &a, &b, m]).stdout);
    assert!(
        only("7E0").contains("follows engine speed"),
        "{}",
        only("7E0")
    );
    assert!(
        !only("750.2A").contains("follows engine speed"),
        "{}",
        only("750.2A")
    );
    assert_eq!(home.files(), before, "--from writes nothing");
}

/// A capture's transcript CSV is read as it is; a file that is neither is refused with its name, and `--from` with an
/// adapter is refused before anything is opened.
#[test]
fn a_transcript_is_read_and_other_files_are_refused() {
    let home = Home::new("csv");
    let csv = home.file(
        "capture.csv",
        "time_s,clock_utc,module,service,request,answer\n\
         0.100,,7DF (every module)/7E8,current data,01 0C 05,41 0C 0C 80 05 7B\n\
         0.200,,7E0/7E8,read data by identifier,22 1F 06,62 1F 06 01 02\n\
         0.300,,7E0/7E8,read data by identifier,22 1F 07,7F 22 31 (refused: request out of range)\n",
    );
    let ok = home.icarus(&["obd", "suggest", "--from", &csv]);
    let out = text(&ok.stdout);
    assert!(ok.status.success(), "{out}\n{}", text(&ok.stderr));
    assert!(
        out.contains("2 read(s) of 2 standard value(s), 1 answer(s) to 1 request(s), 0 mark(s) (1 line(s) of nothing compared passed over)"),
        "{out}"
    );
    let other = home.file("notes.txt", "just some notes\n");
    let bad = home.icarus(&["obd", "suggest", "--from", &other]);
    assert!(!bad.status.success());
    assert!(
        text(&bad.stderr).contains("notes.txt"),
        "{}",
        text(&bad.stderr)
    );
    let both = home.icarus(&["obd", "suggest", "--from", &csv, "--adapter", "sim"]);
    assert!(!both.status.success());
    assert!(
        text(&both.stderr).contains("leave out --adapter"),
        "{}",
        text(&both.stderr)
    );
    let none = home.icarus(&["obd", "suggest", "--from"]);
    assert!(!none.status.success());
}

/// A run on the simulated vehicle reads and suggests, and keeps no file of timed reads: it is no vehicle's.
#[test]
fn a_run_on_the_simulated_vehicle_keeps_nothing() {
    let home = Home::new("sim");
    let o = home.icarus(&["obd", "suggest", "--adapter", "sim", "--seconds", "1"]);
    let out = text(&o.stdout);
    assert!(o.status.success(), "{out}\n{}", text(&o.stderr));
    assert!(
        out.contains("This run's timed reads are not kept: no vehicle's VIN"),
        "{out}"
    );
    assert!(
        !home.files().iter().any(|f| f.contains("suggest-")),
        "{:?}",
        home.files()
    );
}
