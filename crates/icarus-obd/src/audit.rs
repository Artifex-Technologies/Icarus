//! The record of everything Icarus did that changed something on a vehicle (actuator tests, cleared codes):
//! `~/.local/state/icarus/actions.log`, one line each, with the time. Tests never write to it: this crate's own tests log
//! nothing, and the window's and the command's (the `test-home` feature, ICA-225) log only into a test's own home in the
//! temporary folder (`crate::env`), never the real one.

/// `$XDG_STATE_HOME/icarus/actions.log`, else `~/.local/state/icarus/actions.log` (through `crate::env`, so a test's own
/// home in tests).
pub fn path() -> Option<std::path::PathBuf> {
    crate::env("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| crate::env("HOME").map(|h| std::path::PathBuf::from(h).join(".local/state")))
        .map(|d| d.join("icarus/actions.log"))
}

pub fn log(line: &str) {
    // a guest session (ICA-172) logs nothing of the vehicle: only that it ran (`guest_session`) and that a write was
    // refused (`guest_refused`), each a fixed line with nothing of the vehicle in it
    if crate::guest::on() {
        return;
    }
    write(line)
}

/// What a refused write leaves in a guest session's action log.
pub const GUEST_REFUSED: &str = "write refused: guest session";

/// A write refused because this is a guest session (ICA-172): a fixed line, with no VIN, no module and no name, where
/// the refusal's own line (`log`) is silent.
pub fn guest_refused() {
    write(GUEST_REFUSED);
}

/// The line a guest session leaves (ICA-172): that there was one, and what was a guest's (`what`: "a connection in
/// the window", "icarus obd codes", "the open window was handed --guest"; letters, digits, spaces and hyphens only are
/// kept, 40 at most). No VIN, no adapter address, nothing read.
pub fn guest_session(what: &str) {
    write(&guest_line(what));
}

/// The action log's line for a guest session.
pub fn guest_line(what: &str) -> String {
    let what: String = what
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '-'))
        .take(40)
        .collect();
    format!(
        "{}: {}: nothing of the vehicle is kept (no VIN, no codes, no report, no recording) and nothing on it is \
         changed",
        crate::guest::SAID,
        what.trim()
    )
}

fn write(line: &str) {
    if cfg!(test) {
        return;
    }
    let Some(p) = path() else { return };
    // the window's and the command's tests: only ever into a test's own home (`crate::env` gives no other)
    #[cfg(feature = "test-home")]
    if !crate::in_test_area(&p) {
        return;
    }
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&p)
    {
        let _ = writeln!(f, "{} {line}", crate::report::now());
    }
}
