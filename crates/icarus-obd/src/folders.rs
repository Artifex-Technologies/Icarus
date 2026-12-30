//! Where Icarus keeps its own files (ICA-165), in one place: settings, records and downloads each in the folder the
//! operating system has for them, and what is mine to open in Documents.
//!
//! | | Linux | Windows |
//! |---|---|---|
//! | settings | `~/.config/icarus` | `%APPDATA%\icarus` |
//! | records and locks | `~/.local/state/icarus` | `%LOCALAPPDATA%\icarus` |
//! | downloads | `~/.local/share/icarus` | `%LOCALAPPDATA%\icarus` |
//! | garage, recordings, reports, backups | `~/Documents/Icarus` | `%USERPROFILE%\Documents\Icarus` |
//!
//! The XDG variables, when set to a whole path, come first on both. On Windows the last one is the folder on this
//! computer even where OneDrive has taken "Documents" over: a backup of a vehicle's modules must not go to a cloud by
//! itself, and OneDrive would hold a recording's file while it is written.
//!
//! Everything is found through `crate::env`, so a test never finds the real folders.

#[cfg(any(windows, test))]
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// `$var/icarus` when the variable is a whole path, else `under` in the home folder.
fn own(var: &str, under: &[&str]) -> Option<PathBuf> {
    crate::env(var)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(joined(PathBuf::from(crate::env("HOME")?), under)))
        .map(|d| d.join("icarus"))
}

/// One part at a time, so a path shown on Windows has only backslashes.
fn joined(base: PathBuf, parts: &[&str]) -> PathBuf {
    parts.iter().fold(base, |p, s| p.join(s))
}

/// The settings' folder: `$XDG_CONFIG_HOME/icarus`, else `~/.config/icarus`.
pub fn config() -> Option<PathBuf> {
    own("XDG_CONFIG_HOME", &[".config"])
}

/// The folder of records Icarus keeps for itself: `$XDG_STATE_HOME/icarus`, else `~/.local/state/icarus`.
pub fn state() -> Option<PathBuf> {
    own("XDG_STATE_HOME", &[".local", "state"])
}

/// The folder of downloads: `$XDG_DATA_HOME/icarus`, else `~/.local/share/icarus`.
pub fn data() -> Option<PathBuf> {
    own("XDG_DATA_HOME", &[".local", "share"])
}

/// What is mine to open: `~/Documents/Icarus`.
pub fn documents() -> PathBuf {
    documents_in(&crate::env("HOME").map(PathBuf::from).unwrap_or_default())
}

/// `documents` in the home folder `home`.
pub fn documents_in(home: &Path) -> PathBuf {
    joined(home.to_path_buf(), &["Documents", "Icarus"])
}

/// A variable of `crate::env` as Windows has it (`get` reads the environment): the XDG ones as they are when set, else
/// the folder Windows keeps for the same thing. HOME is the user's profile folder even when HOME itself is set: Git's
/// shell sets it, sometimes to another disk, and one garage must not become two.
#[cfg(any(windows, test))]
pub(crate) fn windows_env(name: &str, get: impl Fn(&str) -> Option<OsString>) -> Option<OsString> {
    let set = |n: &str| get(n).filter(|v| !v.is_empty());
    let profile = || set("USERPROFILE").or_else(|| set("HOME"));
    let app = |var: &str, folder: &str| {
        set(var).or_else(|| Some(joined(profile()?.into(), &["AppData", folder]).into_os_string()))
    };
    match name {
        "HOME" => profile(),
        "XDG_CONFIG_HOME" => set(name).or_else(|| app("APPDATA", "Roaming")),
        "XDG_STATE_HOME" | "XDG_DATA_HOME" => set(name).or_else(|| app("LOCALAPPDATA", "Local")),
        _ => get(name),
    }
}

/// `text` with the folders it names (`~/.config/icarus/vehicles`) as this computer has them: as they are on Linux, and
/// as Windows's Explorer takes them there.
pub fn words(text: &str) -> String {
    if cfg!(windows) {
        windows_words(text)
    } else {
        text.to_string()
    }
}

/// `words` on Windows: each path from `~/` on gets the variable of its folder and backslashes, up to the first character
/// that ends it.
fn windows_words(text: &str) -> String {
    const FOLDERS: [(&str, &str); 4] = [
        ("~/.config", "%APPDATA%"),
        ("~/.local/state", "%LOCALAPPDATA%"),
        ("~/.local/share", "%LOCALAPPDATA%"),
        ("~", "%USERPROFILE%"),
    ];
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("~/") {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest
            .find(|c: char| {
                c.is_whitespace() || matches!(c, ',' | ';' | ':' | ')' | '(' | '"' | '`')
            })
            .unwrap_or(rest.len());
        let path = &rest[..end];
        let (tail, var) = FOLDERS
            .iter()
            .find_map(|(p, v)| {
                let t = path.strip_prefix(p)?;
                (t.is_empty() || t.starts_with('/')).then_some((t, v))
            })
            .expect("the last folder takes every path");
        out.push_str(var);
        out.push_str(&tail.replace('/', "\\"));
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn windows(name: &str, vars: &[(&str, &str)]) -> Option<String> {
        windows_env(name, |n| {
            vars.iter()
                .find(|(k, _)| *k == n)
                .map(|(_, v)| OsString::from(v))
        })
        .map(|v| v.to_string_lossy().replace('/', "\\"))
    }

    #[test]
    fn windows_has_a_folder_for_each() {
        let vars = [
            ("USERPROFILE", r"C:\Users\sam"),
            ("APPDATA", r"C:\Users\sam\AppData\Roaming"),
            ("LOCALAPPDATA", r"C:\Users\sam\AppData\Local"),
            ("HOME", r"H:\sam"),
        ];
        let is = |n: &str| windows(n, &vars).unwrap_or_default();
        assert_eq!(is("HOME"), r"C:\Users\sam");
        assert_eq!(is("XDG_CONFIG_HOME"), r"C:\Users\sam\AppData\Roaming");
        assert_eq!(is("XDG_STATE_HOME"), r"C:\Users\sam\AppData\Local");
        assert_eq!(is("XDG_DATA_HOME"), r"C:\Users\sam\AppData\Local");
        assert_eq!(is("XDG_RUNTIME_DIR"), "");
        // one set on purpose is taken, an empty one is not
        let mine = [("XDG_CONFIG_HOME", r"D:\conf"), ("APPDATA", r"C:\a")];
        assert_eq!(windows("XDG_CONFIG_HOME", &mine).unwrap(), r"D:\conf");
        let empty = [("XDG_CONFIG_HOME", ""), ("APPDATA", r"C:\a")];
        assert_eq!(windows("XDG_CONFIG_HOME", &empty).unwrap(), r"C:\a");
        // without Windows's own two, they are found in the profile folder; with nothing at all, nowhere
        let bare = [("USERPROFILE", r"C:\Users\sam")];
        assert_eq!(
            windows("XDG_STATE_HOME", &bare).unwrap(),
            r"C:\Users\sam\AppData\Local"
        );
        assert_eq!(windows("HOME", &[]), None);
        assert_eq!(windows("XDG_CONFIG_HOME", &[]), None);
    }

    #[test]
    fn paths_in_words_are_windows_ones_there() {
        for (linux, there) in [
            (
                "add it to ~/.config/icarus/vehicles/MAKE.toml, then",
                r"add it to %APPDATA%\icarus\vehicles\MAKE.toml, then",
            ),
            (
                "in ~/.local/state/icarus/actions.log.",
                r"in %LOCALAPPDATA%\icarus\actions.log.",
            ),
            (
                "(~/Documents/Icarus/logs and km/h) or ~/.configs/x",
                r"(%USERPROFILE%\Documents\Icarus\logs and km/h) or %USERPROFILE%\.configs\x",
            ),
            ("about ~5 V/s, no path", "about ~5 V/s, no path"),
        ] {
            assert_eq!(windows_words(linux), there);
            assert_eq!(windows_words(there), there);
        }
    }

    #[test]
    fn each_folder_is_in_the_tests_own_home() {
        let home = crate::test_home();
        assert_eq!(config().unwrap(), home.join(".config").join("icarus"));
        assert_eq!(state().unwrap(), home.join(".local/state/icarus"));
        assert_eq!(data().unwrap(), home.join(".local/share/icarus"));
        assert_eq!(documents(), home.join("Documents/Icarus"));
    }
}
