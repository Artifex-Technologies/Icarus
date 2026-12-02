//! The recording lock (ICA-233 reviews): `recording.lock` in Icarus's state folder (`$XDG_STATE_HOME/icarus`, else
//! `~/.local/state/icarus`, the same for every program), held by whatever records a real vehicle: `icarus record` (by
//! hand, or the `icarus-record` service) from a recording's start to the drive's end, through adapter drops and reopens,
//! never while it only waits for the adapter or the engine (and while another program holds it, it sends nothing onto
//! the bus and starts once it is free); the window's own Record drive while it records; `icarus obd live --csv` while
//! it writes (refused before its adapter is opened while another holds it). A simulated vehicle or a replay takes no
//! lock and is never kept off.
//!
//! While another program holds it, the window connects to no real adapter by itself, refuses one picked, and lets go of
//! a real adapter it is connected to (connecting again when the recording ends): two adapters on one vehicle would put
//! the window's reads onto the bus in the middle of the recording, and a drop mid-drive must not hand the vehicle to the
//! window. `icarus mcp` and module data's pacer stop for it too (`drivelog::recording_now`). It is an flock: the system
//! lets go of it when the program ends, however it ends, so a lock file left by a program that died holds nothing.

use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

/// The lock while it is held: let go when dropped (or when the program ends).
#[derive(Debug)]
pub struct Held {
    _file: File,
}

/// `$XDG_STATE_HOME/icarus/recording.lock`, else `~/.local/state/icarus/recording.lock` (through `crate::env`, so a
/// test's own home in tests).
pub fn path() -> Option<PathBuf> {
    crate::env("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| crate::env("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .map(|d| d.join("icarus/recording.lock"))
}

/// Why the lock was not taken: another recording holds it (or a look at it is in the way for a moment).
pub const BUSY: &str = "another recording holds the recording lock";

/// How long `take_in` keeps asking while the lock is busy: `held_in`'s look (a shared lock taken and let go at once, by
/// the window and module data's pacer) can be in the way for a moment.
pub const TAKE_WAIT: std::time::Duration = std::time::Duration::from_millis(200);

/// Takes the lock at `p` for a recording, asking again for up to `TAKE_WAIT` while it is busy; why not when another
/// recording holds it.
pub fn take_in(p: &Path) -> Result<Held, String> {
    let until = std::time::Instant::now() + TAKE_WAIT;
    loop {
        match try_take_in(p) {
            Err(e) if e == BUSY && std::time::Instant::now() < until => {
                std::thread::sleep(std::time::Duration::from_millis(20))
            }
            other => return other,
        }
    }
}

/// Takes the lock for a recording (`path()`), as `take_in`.
pub fn take() -> Result<Held, String> {
    take_in(&path().ok_or("no home folder for the recording lock")?)
}

/// Takes the lock at `p` once, without waiting (a recording asks again on each sweep while it has none).
pub fn try_take_in(p: &Path) -> Result<Held, String> {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(p)
        .map_err(|e| format!("{}: {e}", p.display()))?;
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(BUSY.into());
    }
    Ok(Held { _file: f })
}

/// Whether a recording holds the lock at `p` now.
pub fn held_in(p: &Path) -> bool {
    let Ok(f) = File::open(p) else {
        return false;
    };
    // a shared lock is refused only while a recording holds it; taken, it goes with `f`
    unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) != 0 }
}

/// Whether a drive is being recorded in the background now (the lock at `path()` is held).
pub fn held() -> bool {
    path().is_some_and(|p| held_in(&p))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lock is one recording's at a time (another open of the file, as another program's would be, finds it held),
    /// is let go when its holder drops it, and a lock file left by a program that died (here written by hand, with no
    /// flock on it) holds nothing.
    #[test]
    fn one_recording_at_a_time_and_a_dead_ones_file_holds_nothing() {
        let d = std::env::temp_dir().join(format!("icarus-reclock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let p = d.join("icarus/recording.lock");
        assert!(!held_in(&p), "no file: free");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "icarus record (process 4242)\n").unwrap();
        assert!(!held_in(&p), "a dead program's file is free");
        let held = take_in(&p).unwrap();
        assert!(held_in(&p));
        assert!(take_in(&p).is_err(), "one recording at a time");
        drop(held);
        assert!(!held_in(&p), "let go");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The third review: a look at the lock (a shared lock held for a moment, as `held_in` takes one) does not keep a
    /// recording from taking it: `take_in` asks again while it is busy, for up to `TAKE_WAIT`.
    #[test]
    fn a_look_at_the_lock_does_not_keep_a_recording_from_it() {
        let d = std::env::temp_dir().join(format!("icarus-reclock-look-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let p = d.join("icarus/recording.lock");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "").unwrap();
        let look = File::open(&p).unwrap();
        assert_eq!(
            unsafe { libc::flock(look.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) },
            0
        );
        assert_eq!(
            try_take_in(&p).err().as_deref(),
            Some(BUSY),
            "busy for the moment"
        );
        let looking = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            drop(look);
        });
        assert!(take_in(&p).is_ok(), "taken once the look is over");
        looking.join().unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }
}
