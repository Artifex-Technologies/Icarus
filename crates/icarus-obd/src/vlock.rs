//! One Icarus program on the vehicle at a time (ICA-233 review): the window while it is connected or recording, and
//! `icarus record` while it has an adapter open, each hold `$XDG_RUNTIME_DIR/icarus/vehicle.lock` (else the state
//! folder's, `~/.local/state/icarus/vehicle.lock`), an flock that the system lets go of when the program ends, however it
//! ends. "One program per adapter" (port::open_serial's lock) keeps two programs off one adapter; this keeps two adapters
//! off one vehicle: a window that took another adapter while the `icarus-record` service recorded through the first
//! would have sent its own reads (the VIN, the calibration, live data) onto the same bus in the middle of the recording.
//! Whoever holds the lock says who it is in the file ("icarus record", "the Icarus window", and its process), never an
//! adapter's address or anything of the vehicle.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

/// The lock while it is held: let go when dropped (or when the program ends).
#[derive(Debug)]
pub struct Held {
    _file: File,
}

/// `$XDG_RUNTIME_DIR/icarus/vehicle.lock`, else `$XDG_STATE_HOME/icarus/vehicle.lock`, else
/// `~/.local/state/icarus/vehicle.lock` (through `crate::env`, so a test's own home in tests).
pub fn path() -> Option<PathBuf> {
    let absolute = |v: std::ffi::OsString| Some(PathBuf::from(v)).filter(|p| p.is_absolute());
    crate::env("XDG_RUNTIME_DIR")
        .and_then(absolute)
        .or_else(|| crate::env("XDG_STATE_HOME").and_then(absolute))
        .or_else(|| crate::env("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .map(|d| d.join("icarus/vehicle.lock"))
}

/// Takes the lock for `who` ("icarus record", "the Icarus window"); when another program holds it, why not, naming it.
pub fn take(who: &str) -> Result<Held, String> {
    take_in(&path().ok_or("no home folder for the vehicle lock")?, who)
}

fn open(p: &Path) -> Result<File, String> {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(p)
        .map_err(|e| format!("{}: {e}", p.display()))
}

/// `take`, with the lock at `p`.
pub fn take_in(p: &Path, who: &str) -> Result<Held, String> {
    let mut f = open(p)?;
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let held_by = holder_text(&mut f);
        return Err(format!(
            "{} is connected to the vehicle: one Icarus program on a vehicle at a time, so this one waits until it \
             lets go",
            if held_by.is_empty() {
                "another Icarus program".to_string()
            } else {
                held_by
            }
        ));
    }
    let _ = f.set_len(0);
    let _ = f.rewind();
    let _ = write!(f, "{} (process {})", who.trim(), std::process::id());
    let _ = f.flush();
    Ok(Held { _file: f })
}

/// Who holds the lock at `p` now, when another program does (None when it is free).
pub fn holder_in(p: &Path) -> Option<String> {
    let mut f = File::open(p).ok()?;
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } == 0 {
        // free: the shared lock taken to ask goes with `f`
        return None;
    }
    let t = holder_text(&mut f);
    Some(if t.is_empty() {
        "another Icarus program".into()
    } else {
        t
    })
}

/// Who holds the lock now, when another program does.
pub fn holder() -> Option<String> {
    holder_in(&path()?)
}

fn holder_text(f: &mut File) -> String {
    let mut s = String::new();
    let _ = f.rewind();
    let _ = Read::by_ref(f).take(200).read_to_string(&mut s);
    s.trim().replace(['\r', '\n'], " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lock is one holder's at a time (another open of the file, as another program's would be, is refused and told
    /// who holds it), and is let go when its holder drops it.
    #[test]
    fn one_holder_at_a_time() {
        let d = std::env::temp_dir().join(format!("icarus-vlock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let p = d.join("icarus/vehicle.lock");
        assert_eq!(holder_in(&p), None, "no file: free");
        let held = take_in(&p, "icarus record").unwrap();
        let me = format!("icarus record (process {})", std::process::id());
        assert_eq!(holder_in(&p), Some(me.clone()));
        let e = take_in(&p, "the Icarus window").unwrap_err();
        assert!(
            e.starts_with(&format!("{me} is connected to the vehicle")),
            "{e}"
        );
        drop(held);
        assert_eq!(holder_in(&p), None, "let go");
        let window = take_in(&p, "the Icarus window").unwrap();
        assert!(holder_in(&p).unwrap().starts_with("the Icarus window"));
        drop(window);
        let _ = std::fs::remove_dir_all(&d);
    }
}
