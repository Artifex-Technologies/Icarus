//! The module-data requests a vehicle never answers, remembered from drive to drive (ICA-269). A recording gives up on a
//! silent module within seconds, but it forgot that by the next drive: my truck was asked for the same 60 requests on every
//! drive, and 330 of a recording's 565 columns could only stay empty.
//!
//! A request with no answer on `DRIVES` drives in a row is left out of the next recordings: not asked, and no column for
//! it. Only a drive long enough to have asked for everything counts (`MIN_RUNNING_S` with the engine running). One answer
//! forgets the count. It is asked again after `AGAIN_DAYS`, and as soon as the set is imported again, since a new set may
//! ask in another way. `icarus obd data` asks for everything, whatever is kept here.
//!
//! Kept beside the vehicle's `module-data.toml` in a file of its own, for the reason `moddata::GATEWAY_FILE` is one: an
//! older Icarus refuses a table it does not know, and never reads this file.

use crate::maintenance::days_from_civil;
use crate::moddata::Key;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub const FILE: &str = "module-data-silent.toml";
/// Drives in a row without an answer before a request is left out.
pub const DRIVES: u32 = 3;
/// Days after which one left out is asked again.
pub const AGAIN_DAYS: i64 = 30;
/// Seconds a recording needs with the engine running for its silence to count: every request in turn comes round in that
/// time, on a slow adapter too.
pub const MIN_RUNNING_S: f64 = 300.0;

const HEAD: &str = "# Icarus: the module-data requests this vehicle has not answered while driving, and on how many drives in a row. After 3 a\n\
     # recording leaves them out, for 30 days. Delete this file to have them all asked again.\n";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Entry {
    module: u32,
    /// The module's address byte behind a gateway.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ext: Option<u8>,
    service: u8,
    ident: u16,
    drives: u32,
    /// The last of those drives (YYYY-MM-DD).
    last: String,
}

impl Entry {
    fn key(&self) -> Key {
        ((self.module, self.ext), self.service, self.ident)
    }
}

/// What one vehicle left unanswered. With no file (`path` None: a guest, a VIN that could not be read) nothing is known
/// and nothing is kept.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Silent {
    path: Option<PathBuf>,
    entries: Vec<Entry>,
}

#[derive(Default, Serialize, Deserialize)]
struct Kept {
    #[serde(default, rename = "silent")]
    entries: Vec<Entry>,
}

/// Days since 1970 of a YYYY-MM-DD date.
fn days(date: &str) -> Option<i64> {
    let mut p = date.splitn(3, '-');
    let y = p.next()?.parse().ok()?;
    let m = p.next()?.parse().ok().filter(|m| (1..=12).contains(m))?;
    let d = p.next()?.parse().ok().filter(|d| (1..=31).contains(d))?;
    Some(days_from_civil(y, m, d))
}

impl Silent {
    /// What is kept beside the vehicle's state at `state`. A file that does not read is taken as empty: the worst it
    /// costs is a drive that asks for everything again.
    pub fn beside(state: Option<&Path>) -> Silent {
        let path = state.map(|p| p.with_file_name(FILE));
        let entries = path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| toml::from_str::<Kept>(&t).ok())
            .unwrap_or_default()
            .entries;
        Silent { path, entries }
    }

    /// The requests a recording starting on `today` leaves out, with a set imported on `imported` (empty: not known).
    pub fn left_out(&self, today: &str, imported: &str) -> BTreeSet<Key> {
        let Some(now) = days(today) else {
            return BTreeSet::new();
        };
        let set = days(imported);
        self.entries
            .iter()
            .filter(|e| {
                e.drives >= DRIVES
                    && days(&e.last)
                        .is_some_and(|l| now - l < AGAIN_DAYS && set.is_none_or(|s| s <= l))
            })
            .map(Entry::key)
            .collect()
    }

    /// Keeps what a drive on `today` showed: `answered` forgets a request's silence, `silent` adds a drive to it.
    pub fn keep(
        &mut self,
        answered: &BTreeSet<Key>,
        silent: &BTreeSet<Key>,
        today: &str,
    ) -> Result<(), String> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let before = self.entries.clone();
        self.entries.retain(|e| !answered.contains(&e.key()));
        for k in silent.difference(answered) {
            match self.entries.iter_mut().find(|e| e.key() == *k) {
                Some(e) => {
                    e.drives = e.drives.saturating_add(1);
                    e.last = today.to_string();
                }
                None => self.entries.push(Entry {
                    module: k.0 .0,
                    ext: k.0 .1,
                    service: k.1,
                    ident: k.2,
                    drives: 1,
                    last: today.to_string(),
                }),
            }
        }
        if self.entries == before {
            return Ok(());
        }
        self.entries.sort_by_key(Entry::key);
        let kept = Kept {
            entries: self.entries.clone(),
        };
        let text = toml::to_string(&kept).map_err(|e| e.to_string())?;
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        crate::vehicles::write_replacing(path, &format!("{HEAD}\n{text}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Key = ((0x7E0, None), 0x21, 0x03);
    const B: Key = ((0x750, Some(0x2A)), 0x21, 0x30);

    fn set(keys: &[Key]) -> BTreeSet<Key> {
        keys.iter().copied().collect()
    }

    #[test]
    fn a_request_silent_on_three_drives_is_left_out_until_a_reason_to_ask_again() {
        let dir = crate::TestDir::new("silent");
        let state = dir.join("Definitions/module-data.toml");
        let read = || Silent::beside(Some(&state));
        for day in ["2026-12-01", "2026-12-02"] {
            read().keep(&set(&[]), &set(&[A, B]), day).unwrap();
        }
        assert!(read().left_out("2026-12-03", "2026-11-28").is_empty());
        read().keep(&set(&[]), &set(&[A, B]), "2026-12-03").unwrap();
        assert_eq!(read().left_out("2026-12-04", "2026-11-28"), set(&[A, B]));
        // asked again: a month on, or with a set imported since
        assert!(read().left_out("2027-01-02", "2026-11-28").is_empty());
        assert!(read().left_out("2026-12-04", "2026-12-04").is_empty());
        // one more silent drive then leaves it out again at once; one answer forgets it
        read().keep(&set(&[B]), &set(&[A]), "2027-01-02").unwrap();
        assert_eq!(read().left_out("2027-01-03", ""), set(&[A]));
        // the state beside it is not made or touched
        assert!(!state.exists());
    }

    #[test]
    fn with_no_folder_nothing_is_kept_and_a_broken_file_is_empty() {
        let mut none = Silent::beside(None);
        none.keep(&set(&[]), &set(&[A]), "2026-12-01").unwrap();
        assert_eq!(none, Silent::default());
        let dir = crate::TestDir::new("silent-broken");
        std::fs::write(dir.join(FILE), "not toml at all [").unwrap();
        let s = Silent::beside(Some(&dir.join("module-data.toml")));
        assert!(s.left_out("2026-12-01", "").is_empty());
    }
}
