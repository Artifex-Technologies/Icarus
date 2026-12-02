//! The recording lock (ICA-233 review): `icarus record` (by hand, or the `icarus-record` service) holds
//! `recording.lock` in Icarus's state folder (`$XDG_STATE_HOME/icarus`, else `~/.local/state/icarus`, the same for every
//! program) while a drive is being recorded: from the start of the recording to the drive's end, through adapter drops
//! and reopens. Not while it only waits for the adapter or the engine, and the window never takes it. While it is held,
//! the window does not connect to a real adapter by itself and refuses one picked (two adapters on one vehicle would put
//! the window's reads onto the bus in the middle of the recording, and a drop mid-drive must not hand the vehicle to the
//! window); a stand-in (the simulated vehicle, a replay) is never kept from it. It is an flock: the system lets go of it
//! when the program ends, however it ends, so a lock file left by a program that died holds nothing.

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

/// Takes the lock at `p` for a recording; why not when another recording holds it.
pub fn take_in(p: &Path) -> Result<Held, String> {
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
        return Err("another recording holds the recording lock".into());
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
}
