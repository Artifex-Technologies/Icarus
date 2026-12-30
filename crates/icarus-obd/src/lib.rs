//! Icarus's link to a vehicle. `port` reaches the adapter (USB, Bluetooth, Wi-Fi, the simulated car or a capture played
//! back, `replay`), `elm` speaks an
//! ELM327/STN adapter's language, `passthru` a J2534 device's, `canlink` ISO-TP over a Linux CAN interface and `doip`
//! DoIP (ISO 13400-2) over Ethernet, read-only; each is a
//! `link::Link`, and the services above it (`j1979` the standard OBD-II services, `uds` the modules') ask through that. Most of this crate only reads (values, codes, the
//! vehicle's identity); writes live in their own modules, each with its own allow-list and safeguards: `actuator` (output
//! tests), `clear` (clearing codes), `settings` (module settings) and `service` (routines), and `fence` keeps all of them, and
//! the bus learner, away from the immobilizer, smart-key and certification modules. `moddata` reads each module's own live
//! values from definition files, with read-only requests only, and `discover` asks a module what it has (the codes it
//! can set, its identification block, its local identifiers) through an allow-list of its own that holds reads only.

pub mod accel;
pub mod actuator;
pub mod adapter_bench;
pub mod asbuilt;
pub mod audit;
pub mod backup;
pub mod bench;
pub mod benchmake;
pub mod ble;
pub mod bus;
pub mod busload;
pub mod cables;
pub mod calibration;
pub mod canlink;
pub mod canlog;
pub mod channels;
pub mod charging;
pub mod clear;
pub mod cleared;
pub mod connect;
pub mod crank;
pub mod derived;
pub mod devices;
pub mod discover;
pub mod doctor;
pub mod doip;
pub mod doubt;
pub mod drive;
pub mod drivelog;
pub mod dtc;
pub mod dyno;
pub mod ecuswap;
pub mod egr;
pub mod elm;
pub mod extflash;
pub mod fence;
// The simulator-only flash code (ICA-157): built only for this crate's tests or with the `flash-sim` feature, which no
// default build turns on.
#[cfg(any(test, feature = "flash-sim"))]
pub mod flash;
pub mod folders;
// The virtual bench's programming ECU (ICA-151), under the same rule.
#[cfg(any(test, feature = "flash-sim"))]
pub mod progecu;

pub mod fuel;
pub mod fuel_correction;
pub mod garage;
pub mod garage_move;
pub mod gps;
pub mod guest;
pub mod headunit;
pub mod health;
pub mod history;
pub mod ifacelock;
pub mod imageid;
pub mod isotpfd;
pub mod j1939;
pub mod j1979;
pub mod j1979_2;
pub mod j1979_parts;
pub mod kline;
pub mod labels;
pub mod learning;
pub mod link;
pub mod lock;
pub mod lookup;
pub mod lowbattery;
pub mod maintenance;
pub mod memread;
pub mod misfire;
pub mod moddata;
pub mod mode06;
pub mod mongoose;
pub mod naming;
pub mod nhtsa;
pub mod notify;
pub mod obdb_get;
pub mod obdex;
pub mod openport;
pub mod ownset;
pub mod passthru;
pub mod port;
pub mod power_guard;
pub mod preflight;
pub mod prune;
pub mod realdash;
pub mod reclock;
pub mod record;
pub mod recovery;
pub mod recsettings;
pub mod replay;
pub mod report;
pub mod roles;
pub mod service;
pub mod sessionread;
pub mod settings;
pub mod silent;
pub mod sim;
pub mod simecu;
pub mod simtime;
pub mod slcan;
pub mod snapshot;
pub mod socketcan;
pub mod ssm;
pub mod systree;
pub mod taskrun;
pub mod timing;
pub mod uds;
pub mod unitfile;
pub mod units;
pub mod vehicledata;
pub mod vehicles;
pub mod vin;
pub mod vincheck;
pub mod vinmodel;
pub mod winports;

/// The environment variables Icarus's files are found by (HOME, XDG_CONFIG_HOME, XDG_STATE_HOME...): read from the
/// environment, except in tests, so no test reads or writes the real home or config folder (ICA-225):
///
/// - in this crate's own tests, HOME is a folder of the test run's own and every XDG variable is unset;
/// - with the `test-home` feature (which icarus-app and the icarus command turn on for their tests only, through their
///   dev-dependencies: a release build never has it), a variable is taken only when it is a folder in the system's
///   temporary folder (a test's own home, as icarus-app's `TestHome` sets); otherwise HOME is this test run's own folder
///   and an XDG variable is unset.
///
/// The window and the command find their own files (window.toml, the remembered adapter) through this too, so their tests
/// get the same guard.
pub fn env(name: &str) -> Option<std::ffi::OsString> {
    #[cfg(test)]
    return (name == "HOME").then(|| test_home().into_os_string());
    #[cfg(all(feature = "test-home", not(test)))]
    return std::env::var_os(name)
        .filter(|v| in_test_area(std::path::Path::new(v)))
        .or_else(|| (name == "HOME").then(|| test_home().into_os_string()));
    // Windows has folders of its own for each (ICA-165)
    #[cfg(all(windows, not(any(test, feature = "test-home"))))]
    return folders::windows_env(name, |n| std::env::var_os(n));
    #[cfg(not(any(windows, test, feature = "test-home")))]
    std::env::var_os(name)
}

/// Whether this build keeps its tests out of the real home (this crate's own tests, or the `test-home` feature). The
/// window's and the command's tests assert it, so a test build that lost the feature fails instead of writing the home.
pub fn test_home_active() -> bool {
    cfg!(any(test, feature = "test-home"))
}

/// Whether `p` is a folder a test may use as a home: an absolute path inside the system's temporary folder, with no `..`
/// that could lead out of it.
#[cfg(any(test, feature = "test-home"))]
pub(crate) fn in_test_area(p: &std::path::Path) -> bool {
    p.is_absolute()
        && !p
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        && p.starts_with(std::env::temp_dir())
}

/// The start of a test run's home folder's name; the run's process ID follows.
#[cfg(any(test, feature = "test-home"))]
const TEST_HOME_PREFIX: &str = "icarus-obd-test-home-";

/// This test run's own home folder (made when first asked), in the system's temporary folder.
///
/// ICA-240: a run's home can't be removed as the run ends (Rust runs no destructor for a static), so the first call in each
/// run sweeps away the homes earlier runs left behind instead.
#[cfg(any(test, feature = "test-home"))]
pub(crate) fn test_home() -> std::path::PathBuf {
    static SWEPT: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    let tmp = std::env::temp_dir();
    SWEPT.get_or_init(|| sweep_old_test_homes(&tmp, std::path::Path::new("/proc")));
    let d = tmp.join(format!("{TEST_HOME_PREFIX}{}", std::process::id()));
    let _ = std::fs::create_dir_all(&d);
    d
}

/// ICA-240: removes the home folders of earlier test runs from `tmp`: only an entry directly in it named exactly
/// `icarus-obd-test-home-` and digits, that is a folder (not a symlink, which is never followed), owned by this user,
/// and whose process is no longer running (no `proc/PID`). This run's own is kept. Errors are ignored; with no
/// `proc/self` (no process list to ask) nothing is removed.
/// Linux only: Windows has no `/proc` to ask which runs are over.
#[cfg(all(any(test, feature = "test-home"), not(unix)))]
fn sweep_old_test_homes(_: &std::path::Path, _: &std::path::Path) {}

#[cfg(all(any(test, feature = "test-home"), unix))]
fn sweep_old_test_homes(tmp: &std::path::Path, proc: &std::path::Path) {
    use std::os::unix::fs::MetadataExt;
    if !proc.join("self").exists() {
        return;
    }
    // SAFETY: getuid has no preconditions and can't fail.
    let me = unsafe { libc::getuid() };
    let own = std::process::id().to_string();
    let Ok(entries) = std::fs::read_dir(tmp) else {
        return;
    };
    for e in entries.flatten() {
        let name = e.file_name();
        let Some(pid) = name.to_str().and_then(|n| n.strip_prefix(TEST_HOME_PREFIX)) else {
            continue;
        };
        if pid.is_empty() || !pid.bytes().all(|b| b.is_ascii_digit()) || pid == own {
            continue;
        }
        let path = e.path();
        let Ok(m) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !m.file_type().is_dir() || m.uid() != me || proc.join(pid).exists() {
            continue;
        }
        let _ = std::fs::remove_dir_all(&path);
    }
}

/// A test's own scratch folder in the system's temporary folder, made empty when made and removed when dropped (so a
/// test that fails removes it too). ICA-240: tests used to leave theirs behind.
#[cfg(any(test, feature = "test-home"))]
#[derive(Debug)]
pub struct TestDir(std::path::PathBuf);

#[cfg(any(test, feature = "test-home"))]
impl TestDir {
    /// `icarus-{tag}-{process}-{count}` in the temporary folder: tests run side by side, each with its own.
    pub fn new(tag: &str) -> TestDir {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!("icarus-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("a test's scratch folder");
        TestDir(d)
    }

    /// The folder.
    pub fn path(&self) -> &std::path::Path {
        &self.0
    }
}

#[cfg(any(test, feature = "test-home"))]
impl std::ops::Deref for TestDir {
    type Target = std::path::Path;
    fn deref(&self) -> &std::path::Path {
        &self.0
    }
}

#[cfg(any(test, feature = "test-home"))]
impl AsRef<std::path::Path> for TestDir {
    fn as_ref(&self) -> &std::path::Path {
        &self.0
    }
}

#[cfg(any(test, feature = "test-home"))]
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    /// ICA-225: what a test may take for a home: a folder in the temporary folder, never one outside it or one that leads
    /// out of it with `..`.
    #[test]
    fn a_test_home_is_in_the_temporary_folder() {
        let tmp = std::env::temp_dir();
        assert!(super::in_test_area(&tmp.join("icarus-app-x/state")));
        assert!(super::in_test_area(&super::test_home()));
        assert!(!super::in_test_area(std::path::Path::new(
            "/home/someone/.local/state"
        )));
        assert!(!super::in_test_area(&tmp.join("../home/someone")));
        assert!(!super::in_test_area(std::path::Path::new("relative/state")));
        assert!(super::test_home_active());
    }

    /// ICA-240: the sweep, on a fake temporary folder: a dead run's home goes; a running one's (this process's) stays; a
    /// symlink with a matching name is neither followed nor removed; other names stay.
    #[cfg(unix)]
    #[test]
    fn the_sweep_removes_only_dead_runs_homes() {
        let fake = super::TestDir::new("obd-sweep");
        let tmp = fake.join("tmp");
        let home = |pid: &str| tmp.join(format!("{}{pid}", super::TEST_HOME_PREFIX));
        // above the highest PID Linux can give (2^22), so never a running process
        let dead = home("4194305");
        std::fs::create_dir_all(dead.join("state")).unwrap();
        std::fs::write(dead.join("state/log"), "x").unwrap();
        let live = home(&std::process::id().to_string());
        std::fs::create_dir_all(&live).unwrap();
        let target = fake.join("elsewhere");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("keep"), "x").unwrap();
        let link = home("4194306");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let others = [
            tmp.join(super::TEST_HOME_PREFIX),
            home("12x"),
            home("-4194307"),
            tmp.join("icarus-obd-test-home4194308"),
            tmp.join("other-4194309"),
        ];
        for o in &others {
            std::fs::create_dir_all(o).unwrap();
        }
        let dead_file = home("4194310");
        std::fs::write(&dead_file, "x").unwrap();

        super::sweep_old_test_homes(&tmp, std::path::Path::new("/proc"));

        assert!(!dead.exists(), "a dead run's home is removed");
        assert!(live.is_dir(), "this run's home is kept");
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink(),
            "the symlink is kept"
        );
        assert!(target.join("keep").is_file(), "its target is untouched");
        for o in &others {
            assert!(o.is_dir(), "{o:?} is kept");
        }
        assert!(dead_file.is_file(), "a file is not a home");
    }

    /// ICA-240: with no process list to ask, every run looks dead, so nothing is removed.
    #[test]
    fn the_sweep_removes_nothing_without_a_process_list() {
        let fake = super::TestDir::new("obd-sweep-noproc");
        let dead = fake.join(format!("{}4194305", super::TEST_HOME_PREFIX));
        std::fs::create_dir_all(&dead).unwrap();
        super::sweep_old_test_homes(&fake, &fake.join("no-proc"));
        assert!(dead.is_dir());
    }

    /// ICA-240: a test's scratch folder goes when its guard does, a failing test's too.
    #[test]
    fn a_test_dir_is_removed_when_dropped() {
        let d = super::TestDir::new("obd-testdir");
        let p = d.to_path_buf();
        std::fs::write(d.join("f"), "x").unwrap();
        drop(d);
        assert!(!p.exists());
        let p2 = std::sync::Mutex::new(None);
        let r = std::panic::catch_unwind(|| {
            let d = super::TestDir::new("obd-testdir-panic");
            *p2.lock().unwrap() = Some(d.to_path_buf());
            panic!("a failing test");
        });
        assert!(r.is_err());
        assert!(!p2.into_inner().unwrap().unwrap().exists());
    }
}
