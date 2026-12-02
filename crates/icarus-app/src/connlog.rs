//! The window's connection log (ICA-233): every connect attempt and how it ended, one line each with the time, in
//! `$XDG_STATE_HOME/icarus/connections.log` (else `~/.local/state/icarus/connections.log`), so I can read why the window
//! connected where it did, or did not. Kept small (`KEEP`: past it, the older half goes), no VIN in it (any run of 17
//! VIN characters is masked, as a recorded session's are), and nothing written in a guest session (ICA-172: the adapter
//! may be a friend's). The window shows its last lines in Settings.

use std::io::Write;
use std::path::{Path, PathBuf};

/// The most the log holds, in bytes: past it, the newer half is kept.
pub const KEEP: u64 = 64 * 1024;

/// Where the log is (through icarus-obd's `env`, so a test's own home in tests).
pub fn path() -> Option<PathBuf> {
    icarus_obd::env("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| icarus_obd::env("HOME").map(|h| PathBuf::from(h).join(".local/state")))
        .map(|d| d.join("icarus/connections.log"))
}

/// One line of the log: the time, then `what` on one line with every run of VIN characters masked.
pub fn line(at: &str, what: &str) -> String {
    let mut b: Vec<u8> = what.replace(['\r', '\n'], " ").into_bytes();
    icarus_core::moddata::capture::mask_vin_runs(&mut b);
    format!("{at} {}", String::from_utf8_lossy(&b))
}

/// Adds `line` to the log at `p` (its folder made), the older half dropped first when the file is past `keep` bytes.
pub fn append_in(p: &Path, line: &str, keep: u64) -> std::io::Result<()> {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    if std::fs::metadata(p).is_ok_and(|m| m.len() > keep) {
        let text = std::fs::read_to_string(p).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        let mut kept = String::new();
        for l in lines.iter().rev() {
            if (kept.len() + l.len() + 1) as u64 > keep / 2 {
                break;
            }
            kept.insert_str(0, &format!("{l}\n"));
        }
        std::fs::write(p, kept)?;
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(p)?;
    writeln!(f, "{line}")
}

/// The last `n` lines of the log at `p` (none when there is none).
pub fn tail_in(p: &Path, n: usize) -> Vec<String> {
    let text = std::fs::read_to_string(p).unwrap_or_default();
    let lines: Vec<String> = text.lines().map(str::to_string).collect();
    lines[lines.len().saturating_sub(n)..].to_vec()
}

/// Writes `what` to the log now, and gives the line (shown by the window whether or not it was written). Nothing is
/// written in a guest session.
pub fn write(what: &str) -> String {
    let l = line(&icarus_obd::report::now(), what);
    if !icarus_obd::guest::on() {
        if let Some(p) = path() {
            let _ = append_in(&p, &l, KEEP);
        }
    }
    l
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ICA-233: a line has no VIN and no line break; the log stays under its size, the newest lines kept.
    #[test]
    fn the_log_is_small_and_holds_no_vin() {
        let l = line(
            "2026-12-01 08:00",
            "connected sim\n(a made-up vehicle, VIN 1MADEUPVEHC000001)",
        );
        assert_eq!(
            l,
            "2026-12-01 08:00 connected sim (a made-up vehicle, VIN *****************)"
        );
        let dir = std::env::temp_dir().join(format!("icarus-app-connlog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join("icarus/connections.log");
        for i in 0..200 {
            append_in(
                &p,
                &format!("2026-12-01 08:00 try {i:03} of a made-up adapter"),
                2000,
            )
            .unwrap();
        }
        let size = std::fs::metadata(&p).unwrap().len();
        assert!(size <= 2000 + 100, "{size}");
        let last = tail_in(&p, 3);
        assert_eq!(last.len(), 3);
        assert!(last[2].contains("try 199"), "{last:?}");
        assert!(tail_in(&dir.join("none.log"), 3).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
