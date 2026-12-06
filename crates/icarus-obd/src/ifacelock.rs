//! The interface lock (ICA-241): an advisory flock per CAN interface, taken when a link is opened to SEND on it (never
//! for a pure watch). Two Icarus programs (the window and `icarus mcp`) sending on one interface would each send flow
//! control for a long answer and each might take the other's answer for its own; the second one is refused plainly,
//! naming the first's purpose. The file is `can-NAME.lock` under `$XDG_RUNTIME_DIR/icarus`, else Icarus's state folder
//! (`$XDG_STATE_HOME/icarus`, else `~/.local/state/icarus`); it holds the holder's purpose and process number. It is an
//! flock: the system lets go of it when the program ends, however it ends, so a file left by a program that died holds
//! nothing.

use std::fs::OpenOptions;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// What this program calls itself in the lock file (`set_purpose`), else "an Icarus program".
static PURPOSE: Mutex<Option<String>> = Mutex::new(None);

/// Names this program for the lock file ("the Icarus window", "icarus mcp").
pub fn set_purpose(what: &str) {
    *PURPOSE.lock().unwrap() = Some(what.to_string());
}

fn purpose() -> String {
    PURPOSE
        .lock()
        .unwrap()
        .clone()
        .unwrap_or_else(|| "an Icarus program".to_string())
}

/// The lock while it is held: let go when dropped (or when the program ends).
#[derive(Debug)]
pub struct Held {
    _file: std::fs::File,
}

/// The file's folder: `$XDG_RUNTIME_DIR/icarus`, else the state folder's `icarus`.
pub fn folder() -> Option<PathBuf> {
    crate::env("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            crate::env("XDG_STATE_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        })
        .or_else(|| crate::env("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .map(|d| d.join("icarus"))
}

/// The file's name for an interface: anything but letters, digits, `-` and `_` becomes `_`.
fn file_name(ifn: &str) -> String {
    let safe: String = ifn
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("can-{safe}.lock")
}

/// Takes the lock for `ifn` in `dir`, for `what`; a plain refusal naming the holder's purpose when another holds it.
pub fn take_in(dir: &Path, ifn: &str, what: &str) -> Result<Held, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let p = dir.join(file_name(ifn));
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&p)
        .map_err(|e| format!("{}: {e}", p.display()))?;
    if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let mut said = String::new();
        let _ = f.read_to_string(&mut said);
        let holder = said.lines().next().unwrap_or("").trim();
        let holder = if holder.is_empty() {
            "another Icarus program"
        } else {
            holder
        };
        return Err(format!(
            "{ifn} is already in use for sending by {holder}: two programs sending on one CAN interface would each \
             answer the vehicle's flow control and could take each other's answers. Close it first (watching the bus \
             is fine beside it)"
        ));
    }
    let _ = f.set_len(0);
    let _ = f.seek(SeekFrom::Start(0));
    let _ = writeln!(f, "{what} (process {})", std::process::id());
    Ok(Held { _file: f })
}

/// Takes the lock for `ifn` as this program (`set_purpose`), in `folder()`.
pub fn take(ifn: &str) -> Result<Held, String> {
    let dir = folder().ok_or(
        "no folder for the interface lock (one program sends on a CAN interface at a time, and the lock file needs a \
         place): set XDG_RUNTIME_DIR, XDG_STATE_HOME or HOME",
    )?;
    take_in(&dir, ifn, &purpose())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One sender per interface (another open of the file, as another program's would be, is refused naming the
    /// holder's purpose), another interface is free, and it is let go when dropped.
    #[test]
    fn one_sender_per_interface_and_the_refusal_names_the_holder() {
        let d = std::env::temp_dir().join(format!("icarus-ifacelock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let first = take_in(&d, "can0", "the Icarus window").unwrap();
        let e = take_in(&d, "can0", "icarus mcp").unwrap_err();
        assert!(e.contains("the Icarus window"), "{e}");
        assert!(e.contains("can0"), "{e}");
        let other = take_in(&d, "can1", "icarus mcp").unwrap();
        drop(first);
        assert!(take_in(&d, "can0", "icarus mcp").is_ok(), "let go");
        drop(other);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A lock file left by a program that died (written by hand, no flock on it) holds nothing.
    #[test]
    fn a_dead_programs_file_holds_nothing() {
        let d = std::env::temp_dir().join(format!("icarus-ifacelock-dead-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(
            d.join(file_name("can0")),
            "the Icarus window (process 4242)\n",
        )
        .unwrap();
        assert!(take_in(&d, "can0", "icarus mcp").is_ok());
        let _ = std::fs::remove_dir_all(&d);
    }
}
