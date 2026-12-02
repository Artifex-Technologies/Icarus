//! The window's connection log (ICA-233): every connect attempt and how it ended, one line each with the time, in
//! `$XDG_STATE_HOME/icarus/connections.log` (else `~/.local/state/icarus/connections.log`), so I can read why the window
//! connected where it did, or did not. Kept small (`KEEP`: past it, the older half goes; the same line again and again,
//! a sleeping adapter's every try, is one line with a count, so it never pushes an explanation out), no VIN in it (any
//! run of 17 VIN characters is masked, as a recorded session's are), and nothing written in a guest session (ICA-172:
//! the adapter may be a friend's). The window shows its last lines in Settings.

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

/// A line's text without its time ("YYYY-MM-DD HH:MM ") and its count (" (N times)"), and the count (1 without one).
fn body(l: &str) -> (&str, u64) {
    let text = l.get(17..).unwrap_or("");
    if let Some(rest) = text.strip_suffix(" times)") {
        if let Some((t, n)) = rest.rsplit_once(" (") {
            if let Ok(n) = n.parse::<u64>() {
                return (t, n);
            }
        }
    }
    (text, 1)
}

/// Adds `line` to `lines`: when the last line says the same (whatever its time), that line takes the new time and one
/// more to its count ("... (3 times)") in place of a new line.
pub fn fold(lines: &mut Vec<String>, line: String) {
    let (new, _) = body(&line);
    if let Some(last) = lines.last_mut() {
        let (old, n) = body(last);
        if old == new && !new.is_empty() {
            let at = line.get(..16).unwrap_or("");
            *last = format!("{at} {new} ({} times)", n + 1);
            return;
        }
    }
    lines.push(line);
}

/// Adds `line` to the log at `p` (its folder made; `fold`), the older half dropped when the log is past `keep` bytes.
pub fn append_in(p: &Path, line: &str, keep: u64) -> std::io::Result<()> {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d)?;
    }
    let text = std::fs::read_to_string(p).unwrap_or_default();
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    fold(&mut lines, line.to_string());
    let mut size: u64 = lines.iter().map(|l| l.len() as u64 + 1).sum();
    if size > keep {
        let mut from = 0;
        while size > keep / 2 && from < lines.len() {
            size -= lines[from].len() as u64 + 1;
            from += 1;
        }
        lines.drain(..from);
    }
    let mut out = lines.join("\n");
    out.push('\n');
    std::fs::write(p, out)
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
        assert!(size <= 2000, "{size}");
        let last = tail_in(&p, 3);
        assert_eq!(last.len(), 3);
        assert!(last[2].contains("try 199"), "{last:?}");
        assert!(tail_in(&dir.join("none.log"), 3).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The review's finding: a sleeping adapter's tries, the same line again and again, are one line with a count and
    /// the newest time, so the line explaining a switch is not pushed out; a different line starts anew.
    #[test]
    fn the_same_line_again_is_counted() {
        let dir = std::env::temp_dir().join(format!("icarus-app-connfold-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p = dir.join("icarus/connections.log");
        append_in(
            &p,
            "2026-12-01 08:00 try bt:AA:BB:CC:DD:EE:01: at start",
            KEEP,
        )
        .unwrap();
        for m in ["08:00", "08:01", "08:02"] {
            append_in(
                &p,
                &format!("2026-12-01 {m} failed bt:AA:BB:CC:DD:EE:01: down"),
                KEEP,
            )
            .unwrap();
        }
        append_in(&p, "2026-12-01 08:03 connected sim: made-up", KEEP).unwrap();
        assert_eq!(
            tail_in(&p, 5),
            [
                "2026-12-01 08:00 try bt:AA:BB:CC:DD:EE:01: at start",
                "2026-12-01 08:02 failed bt:AA:BB:CC:DD:EE:01: down (3 times)",
                "2026-12-01 08:03 connected sim: made-up",
            ]
        );
        let mut shown = Vec::new();
        fold(&mut shown, "2026-12-01 08:00 a".into());
        fold(&mut shown, "2026-12-01 08:01 a".into());
        assert_eq!(shown, ["2026-12-01 08:01 a (2 times)"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
