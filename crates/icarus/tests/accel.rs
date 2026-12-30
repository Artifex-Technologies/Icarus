//! ICA-301: `icarus accel`, and `icarus record --accel` through the command itself, on the simulated vehicle and sensor, in a
//! home of the test's own.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

struct Home(PathBuf);

impl Home {
    fn new(tag: &str) -> Home {
        let d = std::env::temp_dir().join(format!("icarus-accel-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        Home(d)
    }
    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_icarus"));
        c.args(args)
            .env("HOME", &self.0)
            .env("XDG_CONFIG_HOME", self.0.join("config"))
            .env("XDG_STATE_HOME", self.0.join("state"))
            .env("XDG_DATA_HOME", self.0.join("data"))
            .env("XDG_RUNTIME_DIR", self.0.join("run"))
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .env_remove("ICARUS_ADAPTER")
            .env_remove("ICARUS_READ_ONLY")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        c
    }
    fn files(&self, end: &str) -> Vec<PathBuf> {
        fn walk(d: PathBuf, end: &str, out: &mut Vec<PathBuf>) {
            for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
                if e.path().is_dir() {
                    walk(e.path(), end, out);
                } else if e.file_name().to_string_lossy().ends_with(end) {
                    out.push(e.path());
                }
            }
        }
        let mut out = vec![];
        walk(self.0.clone(), end, &mut out);
        out
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn the_resting_check_says_right_and_catches_a_wrong_mounting() {
    let h = Home::new("rest");
    let run = |mount: &str| {
        let o = h
            .command(&[
                "accel",
                "--accel",
                "sim",
                "--seconds",
                "1",
                "--mount",
                mount,
            ])
            .output()
            .unwrap();
        (
            o.status.success(),
            format!(
                "{}{}",
                String::from_utf8_lossy(&o.stdout),
                String::from_utf8_lossy(&o.stderr)
            ),
        )
    };
    let (ok, said) = run("x=right,y=forward,z=up");
    assert!(
        ok && said.contains("9.81 in all") && said.contains("The mounting fits"),
        "{said}"
    );
    let (ok, said) = run("x=right,y=up,z=back");
    assert!(!ok && said.contains("does not fit"), "{said}");
}

#[cfg(unix)]
#[test]
fn a_recorded_drive_has_its_acceleration_beside_it() {
    let h = Home::new("drive");
    let c = h
        .command(&[
            "record",
            "--adapter",
            "sim:drive",
            "--quiet",
            "--no-modules",
            "--gps",
            "none",
            "--accel",
            "sim",
            "--mount",
            "x=right,y=forward,z=up",
        ])
        .spawn()
        .unwrap();
    let until = Instant::now() + Duration::from_secs(40);
    while h.files("-accel.csv").is_empty() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(200));
    }
    std::thread::sleep(Duration::from_secs(1));
    let ended = Command::new("kill")
        .args(["-INT", &c.id().to_string()])
        .status();
    assert!(ended.unwrap().success());
    let o = c.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&o.stderr).into_owned();
    let accel = h.files("-accel.csv");
    assert_eq!(accel.len(), 1, "{said}");
    assert!(said.contains("samples in Acceleration/"), "{said}");
    let text = std::fs::read_to_string(&accel[0]).unwrap();
    assert!(text.contains("# mounting in the vehicle: x right, y forward, z up"));
    assert!(
        text.lines()
            .last()
            .unwrap()
            .ends_with(",0.0000,0.0000,9.8100"),
        "{said}"
    );
    let drive = accel[0].parent().unwrap().parent().unwrap().join(
        accel[0]
            .file_name()
            .unwrap()
            .to_string_lossy()
            .replace("-accel", ""),
    );
    let text = std::fs::read_to_string(drive).unwrap();
    assert!(
        text.contains("\n# accel: simulated, mounted x right, y forward, z up: "),
        "{text:.900}"
    );
}
