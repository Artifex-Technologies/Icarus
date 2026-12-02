//! What a recording does, as I set it (ICA-234): the GPS it follows and whether its positions are recorded, kept per
//! computer in `~/.config/icarus/recording.toml` (`$XDG_CONFIG_HOME/icarus/recording.toml`), so the window's Record
//! drive and `icarus record` (by hand, or the `icarus-record` service) record the same way. Set in the window (the Tools
//! page's GPS source, Live data's "with GPS positions"); `icarus record --gps SOURCE` overrides it for one run and
//! `--gps none` turns it off for one run.
//!
//! These are Icarus's own settings, not a vehicle's: kept in a guest session as always (a guest's drive is not recorded
//! at all). The file is written whole or not at all; one that does not read is said, never replaced by the defaults.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The settings in `recording.toml`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecSettings {
    pub gps: GpsSetting,
}

/// The GPS a recording follows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GpsSetting {
    /// The GPS source, as `gps::Source::open` takes it (`/dev/ttyACM0`, `bt:...`, `tcp:HOST:PORT`, `phone` for a phone on
    /// the USB tether, `sim`); empty: none.
    pub source: String,
    /// Every recording follows it and records its positions, elevation and speed.
    pub record: bool,
}

impl RecSettings {
    /// `$XDG_CONFIG_HOME/icarus/recording.toml`, else `~/.config/icarus/recording.toml` (through `crate::env`, so a
    /// test's own home in tests).
    pub fn path() -> Option<PathBuf> {
        let base = crate::env("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| crate::env("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join("icarus/recording.toml"))
    }

    /// The settings kept on this computer: the defaults when there is no file; why not when the file does not read.
    pub fn load() -> Result<RecSettings, String> {
        match Self::path() {
            Some(p) => Self::load_in(&p),
            None => Ok(RecSettings::default()),
        }
    }

    /// The settings in the file at `p` (the defaults when there is none).
    pub fn load_in(p: &Path) -> Result<RecSettings, String> {
        match std::fs::read_to_string(p) {
            Ok(t) => toml::from_str(&t).map_err(|e| format!("{}: {e}", p.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(RecSettings::default()),
            Err(e) => Err(format!("{}: {e}", p.display())),
        }
    }

    /// Keeps the settings on this computer.
    pub fn save(&self) -> Result<(), String> {
        let p = Self::path().ok_or("no home folder")?;
        self.save_in(&p)
    }

    /// Writes the settings to `p` whole (a file beside it, then renamed over it), its folder made if needed.
    pub fn save_in(&self, p: &Path) -> Result<(), String> {
        let text = format!(
            "# Icarus: what a recording does (the window's settings; icarus record reads them too)\n{}",
            toml::to_string(self).map_err(|e| e.to_string())?
        );
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        let tmp = p.with_extension(format!("toml.{}.tmp", std::process::id()));
        std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, p).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("{}: {e}", p.display())
        })
    }

    /// The GPS every recording follows: the source, when "record GPS" is on and a source is set.
    pub fn recording_gps(&self) -> Option<String> {
        let s = self.gps.source.trim();
        (self.gps.record && !s.is_empty()).then(|| s.to_string())
    }
}

/// The GPS one run of `icarus record` follows: `--gps SOURCE` when given (`none`: no GPS for this run), else the saved
/// setting (`RecSettings::recording_gps`).
pub fn gps_for_run(given: Option<&str>, saved: &RecSettings) -> Option<String> {
    match given.map(str::trim) {
        Some(g) if g.eq_ignore_ascii_case("none") || g.is_empty() => None,
        Some(g) => Some(g.to_string()),
        None => saved.recording_gps(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("icarus-recsettings-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// ICA-234: the GPS setting is kept and read back; a missing file is the defaults (no GPS); a file that does not
    /// read is said, not taken for the defaults.
    #[test]
    fn the_gps_setting_is_kept() {
        let d = scratch("keep");
        let p = d.join("icarus/recording.toml");
        assert_eq!(RecSettings::load_in(&p), Ok(RecSettings::default()));
        let s = RecSettings {
            gps: GpsSetting {
                source: "phone".into(),
                record: true,
            },
        };
        s.save_in(&p).unwrap();
        assert_eq!(RecSettings::load_in(&p), Ok(s.clone()));
        assert_eq!(s.recording_gps().as_deref(), Some("phone"));
        std::fs::write(&p, "gps = 3\n").unwrap();
        assert!(RecSettings::load_in(&p)
            .unwrap_err()
            .contains("recording.toml"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// `--gps SOURCE` overrides the saved setting for one run, `--gps none` turns it off; without it, the saved one,
    /// and only while "record GPS" is on.
    #[test]
    fn the_command_line_overrides_for_one_run() {
        let mut s = RecSettings::default();
        s.gps.source = "/dev/ttyACM0".into();
        assert_eq!(
            gps_for_run(None, &s),
            None,
            "a source alone records nothing"
        );
        s.gps.record = true;
        assert_eq!(gps_for_run(None, &s).as_deref(), Some("/dev/ttyACM0"));
        assert_eq!(gps_for_run(Some("sim"), &s).as_deref(), Some("sim"));
        assert_eq!(gps_for_run(Some("none"), &s), None);
        assert_eq!(
            gps_for_run(Some("tcp:127.0.0.1:10110"), &RecSettings::default()).as_deref(),
            Some("tcp:127.0.0.1:10110")
        );
    }
}
