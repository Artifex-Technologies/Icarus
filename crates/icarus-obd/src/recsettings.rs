//! What a recording does, as I set it: the GPS it follows and whether its positions are recorded (ICA-234), and the
//! named lists of module values it watches (`WatchSettings`), kept per computer in `~/.config/icarus/recording.toml`
//! (`$XDG_CONFIG_HOME/icarus/recording.toml`), so the window's Record drive and `icarus record` (by hand, or the
//! `icarus-record` service) record the same way. Set in the window (the Tools page's GPS source, Live data's "with GPS
//! positions", Settings' watch lists); `icarus record --gps SOURCE` overrides the GPS for one run and `--gps none` turns
//! it off for one run, `--watch-list NAME` picks a list for one run.
//!
//! These are Icarus's own settings, not a vehicle's: kept in a guest session as always (a guest's drive is not recorded
//! at all). The file is written whole or not at all; one that does not read is said, never replaced by the defaults.

use crate::drive::{self, WATCH_DEFAULT};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The settings in `recording.toml`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecSettings {
    pub gps: GpsSetting,
    pub watch: WatchSettings,
}

/// A named list of module values a recording reads every sweep: each a part of a value's name, matched against the
/// vehicle's module-data set as whole words (`drive::watched`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WatchList {
    pub name: String,
    pub values: Vec<String>,
}

/// The watch lists: the built-in ones (`built_in`), mine, and the one every recording watches unless told otherwise.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WatchSettings {
    /// The list every recording watches unless told otherwise (empty, or a list there is not: `EVERYDAY`).
    pub default: String,
    /// My lists, and my own version of a built-in one (a list of mine with a built-in's name takes its place).
    pub lists: Vec<WatchList>,
}

/// The built-in lists' names.
pub const EVERYDAY: &str = "everyday";
pub const HILLS: &str = "hills";
pub const SNOW: &str = "snow";

/// What each built-in list adds to the recorder's defaults (`drive::WATCH_DEFAULT`): everyday the all-cylinders
/// misfire count; hills, besides, the transmission fluid temperature; snow, besides everyday, the four wheel speeds and
/// the four-wheel-drive state. Written as value names are commonly written, not as any one set has them: a name the
/// vehicle's set does not have is said when a recording starts (`Modules::watch_lines`).
const EVERYDAY_MORE: &[&str] = &["all cylinders misfire count"];
const HILLS_MORE: &[&str] = &["transmission fluid temperature"];
const SNOW_MORE: &[&str] = &[
    "fl wheel speed",
    "fr wheel speed",
    "rl wheel speed",
    "rr wheel speed",
    "4wd",
];

/// The built-in lists: everyday, hills and snow.
pub fn built_in() -> Vec<WatchList> {
    let list = |name: &str, more: &[&str]| WatchList {
        name: name.into(),
        values: WATCH_DEFAULT
            .iter()
            .chain(EVERYDAY_MORE)
            .chain(more)
            .map(|v| v.to_string())
            .collect(),
    };
    vec![
        list(EVERYDAY, &[]),
        list(HILLS, HILLS_MORE),
        list(SNOW, SNOW_MORE),
    ]
}

/// A list as the window shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub list: WatchList,
    /// One of the built-in lists.
    pub built_in: bool,
    /// A built-in list I changed (my version in its place).
    pub changed: bool,
}

/// Two list names are one name, whatever the case and the spaces around it.
fn same_name(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

/// A list's values from text, one a line: a line beginning with `#` a comment (a `#` within a name is part of it), and
/// `none` alone (or nothing at all) watching nothing (`drive::watch_names`).
pub fn values_of(text: &str) -> Vec<String> {
    drive::watch_names(
        text.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(str::to_string)
            .collect(),
    )
}

/// The name my values from before watch lists keep (ICA-218's `record-watch` file), when they were not the defaults.
pub const MY_LIST: &str = "my list";

impl WatchSettings {
    /// Every list: the built-in ones (my version in place of one I changed), then mine.
    pub fn lists(&self) -> Vec<Listed> {
        let mut out: Vec<Listed> = built_in()
            .into_iter()
            .map(
                |b| match self.lists.iter().find(|l| same_name(&l.name, &b.name)) {
                    Some(mine) => Listed {
                        list: WatchList {
                            name: b.name,
                            values: mine.values.clone(),
                        },
                        built_in: true,
                        changed: mine.values != b.values,
                    },
                    None => Listed {
                        list: b,
                        built_in: true,
                        changed: false,
                    },
                },
            )
            .collect();
        for l in &self.lists {
            if !out.iter().any(|o| same_name(&o.list.name, &l.name)) {
                out.push(Listed {
                    list: l.clone(),
                    built_in: false,
                    changed: false,
                });
            }
        }
        out
    }

    /// The list named `name` (any case), when there is one.
    pub fn find(&self, name: &str) -> Option<WatchList> {
        self.lists()
            .into_iter()
            .map(|l| l.list)
            .find(|l| same_name(&l.name, name))
    }

    /// The list every recording watches unless told otherwise: the one marked, else everyday.
    pub fn default_list(&self) -> WatchList {
        self.find(&self.default)
            .or_else(|| self.find(EVERYDAY))
            .unwrap_or_default()
    }

    /// The lists' names, in order, for messages.
    pub fn names(&self) -> String {
        self.lists()
            .iter()
            .map(|l| l.list.name.clone())
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Keeps `list` as mine (a built-in's name: my version of it, in its place).
    pub fn keep(&mut self, list: WatchList) -> Result<(), String> {
        let name = list.name.trim().to_string();
        if name.is_empty() {
            return Err("a watch list needs a name".into());
        }
        let list = WatchList {
            name,
            values: list.values,
        };
        match self
            .lists
            .iter_mut()
            .find(|l| same_name(&l.name, &list.name))
        {
            Some(l) => *l = list,
            None => self.lists.push(list),
        }
        Ok(())
    }

    /// Removes my list `name`: a built-in one goes back to its own values; one of mine is gone, and when it was the
    /// default, everyday is the default again.
    pub fn remove(&mut self, name: &str) {
        self.lists.retain(|l| !same_name(&l.name, name));
        if self.find(&self.default).is_none() {
            self.default.clear();
        }
    }

    /// Marks the list `name` as the one every recording watches.
    pub fn set_default(&mut self, name: &str) -> Result<(), String> {
        let l = self.find(name).ok_or_else(|| {
            format!(
                "no watch list named \"{name}\" (there are {})",
                self.names()
            )
        })?;
        self.default = l.name;
        Ok(())
    }

    /// The lists I had before watch lists: the names in the old `record-watch` file (`old`), kept as `MY_LIST` and
    /// marked the default when they were not the defaults and nothing of the lists is kept yet.
    fn take_old(&mut self, old: Option<Vec<String>>) {
        let Some(names) = old else { return };
        let defaults: Vec<String> = WATCH_DEFAULT.iter().map(|w| w.to_string()).collect();
        if !self.lists.is_empty() || !self.default.is_empty() || names == defaults {
            return;
        }
        self.lists.push(WatchList {
            name: MY_LIST.into(),
            values: names,
        });
        self.default = MY_LIST.into();
    }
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
    /// With no watch lists kept yet, the values the window watched before watch lists (`drive::watch_path`) become
    /// `MY_LIST`, when they were not the defaults.
    pub fn load() -> Result<RecSettings, String> {
        let mut s = match Self::path() {
            Some(p) => Self::load_in(&p)?,
            None => RecSettings::default(),
        };
        let old = drive::watch_path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|t| drive::parse_watch(&t));
        s.watch.take_old(old);
        Ok(s)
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
            ..Default::default()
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

    /// The built-in lists are the recorder's defaults and more; a list of mine is kept and found by its name in any
    /// case; my version of a built-in one takes its place and goes back when removed; the default is the one marked, else
    /// everyday; and the lists are written and read back with the GPS setting.
    #[test]
    fn watch_lists_are_kept_and_found() {
        let everyday = |w: &WatchSettings| w.find(EVERYDAY).unwrap().values;
        let mut w = WatchSettings::default();
        let e = everyday(&w);
        assert_eq!(&e[..WATCH_DEFAULT.len()], WATCH_DEFAULT);
        assert_eq!(
            e.last().map(String::as_str),
            Some("all cylinders misfire count")
        );
        let hills = w.find("Hills").unwrap().values;
        assert_eq!(hills[..e.len()], e[..]);
        assert_eq!(&hills[e.len()..], ["transmission fluid temperature"]);
        let snow = w.find(SNOW).unwrap().values;
        assert_eq!(snow.len(), e.len() + 5);
        assert!(snow.contains(&"4wd".to_string()) && snow.contains(&"rl wheel speed".to_string()));
        assert_eq!(w.default_list().name, EVERYDAY, "nothing marked: everyday");
        // a list of my own, made the default
        w.keep(WatchList {
            name: " towing ".into(),
            values: vec!["gear".into(), "transmission fluid temperature".into()],
        })
        .unwrap();
        assert!(w.keep(WatchList::default()).is_err(), "a list needs a name");
        w.set_default("TOWING").unwrap();
        assert_eq!(w.default_list().name, "towing");
        assert!(w
            .set_default("nowhere")
            .unwrap_err()
            .contains("everyday, hills, snow, towing"));
        // my version of a built-in one, then back
        w.keep(WatchList {
            name: "Everyday".into(),
            values: vec!["gear".into()],
        })
        .unwrap();
        let listed = w.lists();
        assert_eq!(listed.len(), 4);
        assert!(listed[0].built_in && listed[0].changed && listed[0].list.values == ["gear"]);
        assert_eq!(listed[0].list.name, EVERYDAY);
        assert!(!listed[3].built_in && listed[3].list.name == "towing");
        w.remove(EVERYDAY);
        assert_eq!(everyday(&w), e, "back to the built-in values");
        // a default of mine removed: everyday again
        w.remove("towing");
        assert_eq!(w.default_list().name, EVERYDAY);
        assert!(w.default.is_empty());
        // written and read back beside the GPS setting
        let d = scratch("lists");
        let p = d.join("icarus/recording.toml");
        let mut s = RecSettings::default();
        s.gps.source = "sim".into();
        s.watch
            .keep(WatchList {
                name: "snow".into(),
                values: values_of("4wd\n# a comment\nCylinder #1 misfire count\n"),
            })
            .unwrap();
        s.watch.set_default(SNOW).unwrap();
        s.save_in(&p).unwrap();
        let back = RecSettings::load_in(&p).unwrap();
        assert_eq!(back, s);
        assert_eq!(
            back.watch.default_list().values,
            ["4wd", "Cylinder #1 misfire count"]
        );
        assert!(values_of("none\n").is_empty() && values_of("").is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    /// The values watched before watch lists (ICA-218's file) become "my list", the default, when they were not the
    /// recorder's defaults and no list is kept yet; never over lists I keep.
    #[test]
    fn the_values_watched_before_become_my_list() {
        let mut w = WatchSettings::default();
        w.take_old(Some(WATCH_DEFAULT.iter().map(|x| x.to_string()).collect()));
        assert_eq!(w, WatchSettings::default(), "the defaults: nothing to keep");
        w.take_old(Some(vec!["gear".into()]));
        assert_eq!(w.default_list().name, MY_LIST);
        assert_eq!(w.default_list().values, ["gear"]);
        let mut kept = WatchSettings {
            default: HILLS.into(),
            ..Default::default()
        };
        kept.take_old(Some(vec!["gear".into()]));
        assert!(kept.lists.is_empty() && kept.default == HILLS);
        let mut none = WatchSettings::default();
        none.take_old(None);
        assert_eq!(none, WatchSettings::default());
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
