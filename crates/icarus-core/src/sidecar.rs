//! A definition's sidecar and recipe files (ICA-139): small TOML files that belong to one definition file (an `.xdf`, a
//! checksum description), keyed to it by the SHA-256 of its bytes, so a file made for one definition is never read for
//! another, or for the same definition after it was edited.
//!
//! The schema, `format_version = 2`:
//!
//! ```toml
//! format_version = 2          # the schema's version: an Icarus reads only the versions it knows
//! kind = "sidecar"            # "sidecar" or "recipe"
//! definition_sha256 = "..."   # the SHA-256 of the definition file's bytes, 64 lowercase hex digits
//! note = "..."                # optional: what this file is, in my words
//! favorites = [{ id = 1, title = "Spark" }, { title = "Fuel" }]
//!                             # optional (version 2, ICA-138, a sidecar's only): the maps I marked on the Maps page,
//!                             # by the definition's own id where it gives one (an XDF's uniqueid), else by title
//! ```
//!
//! maps = [{ title = "Spark", soft_min = 10.0, soft_max = 35.0, level = "expert", live = "Spark advance",
//!           does = "...", raise = "...", lower = "...", usual = "..." }]
//!                             # optional (version 3, ICA-140, a sidecar's only): per map, by id where the definition
//!                             # gives one (`id = N`) else by title, a soft band (a warning band inside the
//!                             # definition's hard limits that needs a typed reason to cross), a sub-level inside
//!                             # Tuning (`guided` or `expert`; a sidecar can only raise it toward `expert`), the live
//!                             # value that traces it (a log column's name) and plain-word help. A sidecar only narrows:
//!                             # `guard::check_sidecar` refuses a band outside the hard limits and a lowered level.
//!
//! Version 1 is the same without `favorites`. A file is written as the lowest version that holds it (1 with no
//! favorites), so an Icarus that reads only version 1 still reads a file without them. Every key is checked: a newer
//! `format_version` is refused with the reason (written by a newer Icarus, nothing in it read), and so is a key its
//! version does not have, a kind other than the one asked for, or a `definition_sha256` that is not this definition's.
//!
//! Where one lives: beside the definition, as `<definition file name>.sidecar.toml` or `.recipe.toml`; when the
//! definition's folder cannot be written to (a read-only share, a folder of someone else's), in my config folder, under
//! `definitions/<sha256>/sidecar.toml` or `recipe.toml` (`~/.config/icarus/definitions/<sha256>/`; the caller passes
//! the config folder, as `icarus-obd` finds it). A file is written whole or not at all, and one that is there and does
//! not read, or is another definition's, is left as it is, never replaced; another definition's beside a definition in a
//! read-only folder is passed over (said), so it does not hide the config folder's.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// The newest schema this Icarus reads and writes.
pub const FORMAT_VERSION: i64 = 3;

/// The keys of version 1's schema; version 2 adds `favorites`.
const KEYS_1: [&str; 4] = ["format_version", "kind", "definition_sha256", "note"];
const KEYS_3: [&str; 6] = [
    "format_version",
    "kind",
    "definition_sha256",
    "note",
    "favorites",
    "maps",
];
const KEYS_2: [&str; 5] = [
    "format_version",
    "kind",
    "definition_sha256",
    "note",
    "favorites",
];

/// Which file of a definition's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// What belongs to the definition itself.
    Sidecar,
    /// The steps for a family of ECUs the definition is for.
    Recipe,
}

impl Kind {
    /// As the file writes it (`kind = "sidecar"`) and names itself.
    fn word(self) -> &'static str {
        match self {
            Kind::Sidecar => "sidecar",
            Kind::Recipe => "recipe",
        }
    }
}

/// A sidecar or recipe file as read or to be written.
#[derive(Clone, Debug, PartialEq)]
pub struct File {
    pub kind: Kind,
    /// The SHA-256 of the definition file's bytes, in lowercase hex.
    pub definition_sha256: String,
    pub note: Option<String>,
    /// The maps marked as favorites, in the order they were marked (version 2; a sidecar's only).
    pub favorites: Vec<Favorite>,
    /// Per map: soft limits, sub-level, live link and help (version 3, ICA-140; a sidecar's only).
    pub maps: Vec<MapNote>,
}

/// A map's sub-level inside Tuning (ICA-140): Guided (a verified recipe and a band exist) is the lowest; Expert is
/// everything else and the untagged maps. A sidecar can only move a map toward Expert.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Sublevel {
    Guided,
    Expert,
}

impl Sublevel {
    pub fn word(self) -> &'static str {
        match self {
            Sublevel::Guided => "guided",
            Sublevel::Expert => "expert",
        }
    }
}

/// What a sidecar says about one map (ICA-140).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MapNote {
    pub id: Option<u32>,
    pub title: String,
    /// The warning band, in the definition's units: crossing it needs a typed reason.
    pub soft_min: Option<f64>,
    pub soft_max: Option<f64>,
    pub level: Option<Sublevel>,
    /// The name of the live value (a log column) that traces this map.
    pub live: Option<String>,
    /// Plain words: what the map does, what raising or lowering does, the usual range.
    pub does: Option<String>,
    pub raise: Option<String>,
    pub lower: Option<String>,
    pub usual: Option<String>,
}

impl MapNote {
    /// Whether it is about the element with this id and title.
    pub fn is(&self, id: Option<u32>, title: &str) -> bool {
        match self.id {
            Some(i) => id == Some(i),
            None => self.title == title,
        }
    }
}

/// A map marked as a favorite: by the definition's own id where it gives one (titles can repeat), else by its title.
/// The title is kept with an id too, so the file reads by hand.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Favorite {
    pub id: Option<u32>,
    pub title: String,
}

impl Favorite {
    /// Whether it marks the element with this id and title.
    pub fn is(&self, id: Option<u32>, title: &str) -> bool {
        match self.id {
            Some(i) => id == Some(i),
            None => self.title == title,
        }
    }
}

impl File {
    /// A new file of `kind` for the definition whose bytes are `definition`.
    pub fn new(kind: Kind, definition: &[u8]) -> File {
        File {
            kind,
            definition_sha256: crate::moddata::sha256_hex(definition),
            note: None,
            favorites: vec![],
            maps: vec![],
        }
    }

    /// What this file says about the element with this id and title.
    pub fn map_note(&self, id: Option<u32>, title: &str) -> Option<&MapNote> {
        self.maps.iter().find(|m| m.is(id, title))
    }
}

/// Reads a sidecar or recipe file's text, or says why it is refused.
pub fn parse(text: &str) -> Result<File, String> {
    let table: toml::Table = text.parse().map_err(|e| format!("not TOML: {e}"))?;
    let version = match table.get("format_version") {
        None => return Err("no format_version: not a sidecar or recipe file Icarus wrote".into()),
        Some(v) => v
            .as_integer()
            .ok_or("format_version is not a whole number")?,
    };
    if version > FORMAT_VERSION {
        return Err(format!(
            "format_version {version} is newer than this Icarus reads (up to {FORMAT_VERSION}): it was written by a \
             newer Icarus, so nothing in it was read; update Icarus to use it"
        ));
    }
    if version < 1 {
        return Err(format!(
            "format_version {version} is no version Icarus writes (1 is the first)"
        ));
    }
    let keys: &[&str] = match version {
        1 => &KEYS_1,
        2 => &KEYS_2,
        _ => &KEYS_3,
    };
    if let Some(key) = table.keys().find(|k| !keys.contains(&k.as_str())) {
        return Err(format!(
            "unknown key {key:?}: format_version {version} has only {}",
            keys.join(", ")
        ));
    }
    let text_of = |key: &str| -> Result<Option<String>, String> {
        table
            .get(key)
            .map(|v| {
                v.as_str()
                    .map(str::to_string)
                    .ok_or(format!("{key} is not text"))
            })
            .transpose()
    };
    let kind = match text_of("kind")?.as_deref() {
        Some("sidecar") => Kind::Sidecar,
        Some("recipe") => Kind::Recipe,
        Some(k) => return Err(format!("kind {k:?} is neither \"sidecar\" nor \"recipe\"")),
        None => return Err("no kind (\"sidecar\" or \"recipe\")".into()),
    };
    let favorites = match table.get("favorites") {
        None => vec![],
        Some(_) if kind == Kind::Recipe => {
            return Err("favorites belong to a definition's sidecar, not to a recipe".into())
        }
        Some(v) => v
            .as_array()
            .ok_or("favorites is not a list of maps ({ id = N, title = \"...\" })")?
            .iter()
            .map(favorite)
            .collect::<Result<Vec<Favorite>, String>>()?,
    };
    let maps = match table.get("maps") {
        None => vec![],
        Some(_) if kind == Kind::Recipe => {
            return Err("maps belong to a definition's sidecar, not to a recipe".into())
        }
        Some(v) => v
            .as_array()
            .ok_or("maps is not a list of tables ({ title = \"...\", soft_min = N, ... })")?
            .iter()
            .map(map_note)
            .collect::<Result<Vec<MapNote>, String>>()?,
    };
    let sha = text_of("definition_sha256")?.ok_or("no definition_sha256")?;
    if sha.len() != 64 || !sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(format!(
            "definition_sha256 {sha:?} is not a SHA-256 (64 lowercase hex digits)"
        ));
    }
    Ok(File {
        kind,
        definition_sha256: sha,
        note: text_of("note")?,
        favorites,
        maps,
    })
}

const MAP_KEYS: [&str; 10] = [
    "id", "title", "soft_min", "soft_max", "level", "live", "does", "raise", "lower", "usual",
];

/// One entry of `maps` (ICA-140).
fn map_note(v: &toml::Value) -> Result<MapNote, String> {
    let t = v.as_table().ok_or("an entry of maps is not a table")?;
    if let Some(key) = t.keys().find(|k| !MAP_KEYS.contains(&k.as_str())) {
        return Err(format!(
            "unknown key {key:?} in an entry of maps: it has only {}",
            MAP_KEYS.join(", ")
        ));
    }
    let title = t
        .get("title")
        .and_then(|x| x.as_str())
        .ok_or("an entry of maps has no title")?
        .to_string();
    let id = match t.get("id") {
        None => None,
        Some(x) => Some(
            x.as_integer()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or(format!(
                    "the map {title:?} has an id that is not a whole number of 32 bits"
                ))?,
        ),
    };
    let num = |key: &str| -> Result<Option<f64>, String> {
        match t.get(key) {
            None => Ok(None),
            Some(x) => x
                .as_float()
                .or_else(|| x.as_integer().map(|i| i as f64))
                .filter(|f| f.is_finite())
                .map(Some)
                .ok_or(format!("{key} of {title:?} is not a number")),
        }
    };
    let text = |key: &str| -> Result<Option<String>, String> {
        match t.get(key) {
            None => Ok(None),
            Some(x) => x
                .as_str()
                .map(|s| Some(s.to_string()))
                .ok_or(format!("{key} of {title:?} is not text")),
        }
    };
    let (soft_min, soft_max) = (num("soft_min")?, num("soft_max")?);
    if let (Some(a), Some(b)) = (soft_min, soft_max) {
        if a > b {
            return Err(format!("the band of {title:?} has soft_min above soft_max"));
        }
    }
    let level = match text("level")?.as_deref() {
        None => None,
        Some("guided") => Some(Sublevel::Guided),
        Some("expert") => Some(Sublevel::Expert),
        Some(o) => {
            return Err(format!(
                "level {o:?} of {title:?} is neither \"guided\" nor \"expert\""
            ))
        }
    };
    Ok(MapNote {
        id,
        live: text("live")?,
        does: text("does")?,
        raise: text("raise")?,
        lower: text("lower")?,
        usual: text("usual")?,
        title,
        soft_min,
        soft_max,
        level,
    })
}

/// One entry of `favorites`: a table with a `title` and, optionally, an `id` (a whole number that fits 32 bits).
fn favorite(v: &toml::Value) -> Result<Favorite, String> {
    let t = v
        .as_table()
        .ok_or("a favorite is not a table ({ id = N, title = \"...\" })")?;
    if let Some(key) = t.keys().find(|k| !["id", "title"].contains(&k.as_str())) {
        return Err(format!(
            "unknown key {key:?} in a favorite: it has only id and title"
        ));
    }
    let title = t
        .get("title")
        .and_then(|x| x.as_str())
        .ok_or("a favorite has no title")?
        .to_string();
    let id = match t.get("id") {
        None => None,
        Some(x) => Some(
            x.as_integer()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or(format!(
                    "the favorite {title:?} has an id that is not a whole number of 32 bits"
                ))?,
        ),
    };
    Ok(Favorite { id, title })
}

/// The file's text, as `save` writes it: the lowest version that holds it (1 without favorites).
pub fn render(f: &File) -> String {
    let quoted = |s: &str| toml::Value::String(s.to_string()).to_string();
    let version = if !f.maps.is_empty() {
        3
    } else if f.favorites.is_empty() {
        1
    } else {
        2
    };
    let mut out = format!(
        "# Icarus: a definition's {kind} file (docs/DESIGN.md, \"A definition's sidecar and recipe files\").\n\
         format_version = {version}\nkind = {}\ndefinition_sha256 = {}\n",
        quoted(f.kind.word()),
        quoted(&f.definition_sha256),
        kind = f.kind.word(),
    );
    if let Some(n) = &f.note {
        out.push_str(&format!("note = {}\n", quoted(n)));
    }
    if !f.favorites.is_empty() {
        let list: Vec<String> = f
            .favorites
            .iter()
            .map(|x| match x.id {
                Some(id) => format!("{{ id = {id}, title = {} }}", quoted(&x.title)),
                None => format!("{{ title = {} }}", quoted(&x.title)),
            })
            .collect();
        out.push_str(&format!("favorites = [{}]\n", list.join(", ")));
    }
    if !f.maps.is_empty() {
        out.push_str("maps = [\n");
        for m in &f.maps {
            let mut parts = vec![];
            if let Some(id) = m.id {
                parts.push(format!("id = {id}"));
            }
            parts.push(format!("title = {}", quoted(&m.title)));
            for (k, v) in [("soft_min", m.soft_min), ("soft_max", m.soft_max)] {
                if let Some(v) = v {
                    parts.push(format!("{k} = {}", toml::Value::Float(v)));
                }
            }
            if let Some(l) = m.level {
                parts.push(format!("level = {}", quoted(l.word())));
            }
            for (k, v) in [
                ("live", &m.live),
                ("does", &m.does),
                ("raise", &m.raise),
                ("lower", &m.lower),
                ("usual", &m.usual),
            ] {
                if let Some(v) = v {
                    parts.push(format!("{k} = {}", quoted(v)));
                }
            }
            out.push_str(&format!("  {{ {} }},\n", parts.join(", ")));
        }
        out.push_str("]\n");
    }
    out
}

/// Where a `kind` file of the definition at `definition` goes beside it.
fn beside(definition: &Path, kind: Kind) -> Result<PathBuf, String> {
    let name = definition
        .file_name()
        .ok_or_else(|| format!("{} names no file", definition.display()))?;
    let mut name = name.to_os_string();
    name.push(format!(".{}.toml", kind.word()));
    Ok(definition.with_file_name(name))
}

/// Where it goes in the config folder `config` when the definition's folder cannot be written to.
fn fallback(config: &Path, sha: &str, kind: Kind) -> PathBuf {
    config
        .join("definitions")
        .join(sha)
        .join(format!("{}.toml", kind.word()))
}

/// The definition's SHA-256.
fn definition_sha(definition: &Path) -> Result<String, String> {
    std::fs::read(definition)
        .map(|b| crate::moddata::sha256_hex(&b))
        .map_err(|e| format!("{}: {e}", definition.display()))
}

/// What is at a sidecar's or recipe's place, checked against the definition (`read_checked`).
enum There {
    /// Nothing.
    Nothing,
    /// This definition's file.
    Mine(File),
    /// A file of this kind made for another definition (the definition was edited or replaced since): why it is not
    /// this one's.
    Other(String),
}

/// The file at `path`, read and checked against the definition (`kind`, `sha`). An error, with the reason, for one that
/// does not read or is of another kind.
fn read_checked(path: &Path, kind: Kind, sha: &str) -> Result<There, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(There::Nothing),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let f = parse(&text).map_err(|why| format!("{}: {why}", path.display()))?;
    if f.kind != kind {
        return Err(format!(
            "{}: a {} file, not a {}",
            path.display(),
            f.kind.word(),
            kind.word()
        ));
    }
    if f.definition_sha256 != sha {
        return Ok(There::Other(format!(
            "{}: made for another definition (SHA-256 {}...), not this one ({}...): the definition was changed or \
             replaced since",
            path.display(),
            &f.definition_sha256[..12],
            &sha[..12]
        )));
    }
    Ok(There::Mine(f))
}

/// Whether a file can be made in the folder `dir`: a probe file is made there and taken away again.
fn writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".icarus-probe-{}", std::process::id()));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// The folder a definition lies in.
fn folder_of(definition: &Path) -> &Path {
    definition
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// What `load` found.
#[derive(Clone, Debug, PartialEq)]
pub struct Loaded {
    /// The definition's file and where it was; None when there is none.
    pub file: Option<(File, PathBuf)>,
    /// A file beside the definition that was passed over, and why: another definition's, in a folder that cannot be
    /// written to (so it cannot be replaced, and the config folder's file is the one that counts).
    pub passed_over: Option<String>,
}

/// The `kind` file of the definition at `definition`, and where it was: beside the definition, else in the config
/// folder `config` (`definitions/<sha256>/`). An error, with the reason, for one that does not read, and for another
/// definition's beside it in a folder that can be written to (it is to be moved or removed by hand); in a folder that
/// cannot, that one is passed over, said in `passed_over`, and the config folder's file read.
pub fn load(definition: &Path, config: &Path, kind: Kind) -> Result<Loaded, String> {
    let sha = definition_sha(definition)?;
    let mut passed_over = None;
    match read_checked(&beside(definition, kind)?, kind, &sha)? {
        There::Mine(f) => {
            return Ok(Loaded {
                file: Some((f, beside(definition, kind)?)),
                passed_over,
            })
        }
        There::Other(why) if writable(folder_of(definition)) => return Err(why),
        There::Other(why) => {
            passed_over = Some(format!(
                "{why}; the folder is read-only, so it is passed over and the config folder's file counts"
            ))
        }
        There::Nothing => {}
    }
    let far = fallback(config, &sha, kind);
    let file = match read_checked(&far, kind, &sha)? {
        There::Mine(f) => Some((f, far)),
        There::Nothing => None,
        There::Other(why) => return Err(why),
    };
    Ok(Loaded { file, passed_over })
}

/// Writes `f` for the definition at `definition`: beside it, or, when its folder cannot be written to, in the config
/// folder `config` (`definitions/<sha256>/`, made if needed). Returns where it went. Refused when `f` is not this
/// definition's; when a file there does not read, or (in a folder that can be written to) is another definition's: left
/// as it is, since it may be a newer Icarus's or hold what belonged to the definition before it was edited; and when
/// the folder is read-only with this definition's file beside it already (one in the config folder would be hidden by
/// it). Another definition's file beside the definition in a read-only folder does not hide the config folder's
/// (`load` passes it over), so the file goes there.
pub fn save(definition: &Path, config: &Path, f: &File) -> Result<PathBuf, String> {
    let sha = definition_sha(definition)?;
    if f.definition_sha256 != sha {
        return Err(format!(
            "this {} file is for another definition (SHA-256 {}...), not {}",
            f.kind.word(),
            f.definition_sha256
                .get(..12)
                .unwrap_or(&f.definition_sha256),
            definition.display()
        ));
    }
    let text = render(f);
    let near = beside(definition, f.kind)?;
    match read_checked(&near, f.kind, &sha)? {
        There::Other(why) if writable(folder_of(definition)) => return Err(why),
        There::Other(_) => {}
        There::Mine(_) | There::Nothing => match write_whole(&near, &text) {
            Ok(()) => return Ok(near),
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem
                ) =>
            {
                if near.exists() {
                    return Err(format!(
                        "{}: the definition's folder is read-only and this definition's file is there already; one \
                         written in the config folder would be hidden by it",
                        near.display()
                    ));
                }
            }
            Err(e) => return Err(format!("{}: {e}", near.display())),
        },
    }
    let far = fallback(config, &sha, f.kind);
    if let There::Other(why) = read_checked(&far, f.kind, &sha)? {
        return Err(why);
    }
    if let Some(dir) = far.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    write_whole(&far, &text).map_err(|e| format!("{}: {e}", far.display()))?;
    Ok(far)
}

/// Writes `text` to `path` whole or not at all: into a new file of this process in the same folder, flushed to the
/// disk, the folder flushed too, then renamed over `path` and the folder flushed again, so a crash or a full disk
/// midway leaves the file there before as it was. The new file is taken away on any error, a write cut short included.
pub(crate) fn write_whole(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.new-{}", std::process::id()));
    let sync_folder = || match path.parent().map(std::fs::File::open) {
        Some(Ok(d)) => d.sync_all(),
        _ => Ok(()),
    };
    let written = (|| {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        sync_folder()?;
        std::fs::rename(&tmp, path)
    })();
    if let Err(e) = written {
        // nothing of ours is left: a new file made before the error is taken away (one that could not be made is not
        // there, and another program's of the same name is not ours: create_new would have refused it)
        if e.kind() != ErrorKind::AlreadyExists {
            let _ = std::fs::remove_file(&tmp);
        }
        return Err(e);
    }
    sync_folder()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn text(extra: &str) -> String {
        format!("format_version = 1\nkind = \"sidecar\"\ndefinition_sha256 = \"{SHA}\"\n{extra}")
    }

    /// A temporary folder of the test's own, empty.
    fn folder(name: &str) -> crate::TestDir {
        crate::TestDir::new(&format!("sidecar-{name}"))
    }

    /// The schema as documented reads, with and without its note, and what is written reads back the same.
    #[test]
    fn a_file_of_the_schema_reads_and_writes_back() {
        let f = parse(&text("note = \"made up for the test\"\n")).unwrap();
        assert_eq!(
            f,
            File {
                kind: Kind::Sidecar,
                definition_sha256: SHA.into(),
                note: Some("made up for the test".into()),
                favorites: vec![],
                maps: vec![],
            }
        );
        assert_eq!(parse(&render(&f)).unwrap(), f);
        let r = File {
            kind: Kind::Recipe,
            note: Some("quotes \" and\nlines".into()),
            ..f
        };
        assert_eq!(parse(&render(&r)).unwrap(), r);
        assert_eq!(parse(&text("")).unwrap().note, None);
        assert_eq!(File::new(Kind::Sidecar, b"abc").definition_sha256.len(), 64);
    }

    /// Each refusal with its reason: a newer version (nothing read), an unknown key, a missing or wrong field.
    #[test]
    fn what_is_refused_says_why() {
        let newer =
            parse(&text("").replace("format_version = 1", "format_version = 4")).unwrap_err();
        assert!(
            newer.contains("format_version 4 is newer") && newer.contains("update Icarus"),
            "{newer}"
        );
        // a newer file's own keys are not what it is refused for: its version is
        let newer = parse(&format!(
            "{}guard = 1\n",
            text("").replace("= 1\n", "= 4\n")
        ))
        .unwrap_err();
        assert!(newer.contains("format_version 4 is newer"), "{newer}");
        let unknown = parse(&text("guard = 1\n")).unwrap_err();
        assert!(unknown.contains("unknown key \"guard\""), "{unknown}");
        for (bad, why) in [
            (
                text("").replace("format_version = 1\n", ""),
                "no format_version",
            ),
            (text("").replace("= 1\n", "= \"1\"\n"), "not a whole number"),
            (
                text("").replace("= 1\n", "= 0\n"),
                "no version Icarus writes",
            ),
            (text("").replace("\"sidecar\"", "\"tune\""), "neither"),
            (text("").replace(SHA, "ABC"), "not a SHA-256"),
            (
                text("").replace(&format!("definition_sha256 = \"{SHA}\"\n"), ""),
                "no definition_sha256",
            ),
            (text("note = 5\n"), "note is not text"),
            ("format_version = [".into(), "not TOML"),
        ] {
            let got = parse(&bad).unwrap_err();
            assert!(got.contains(why), "{bad:?}: {got}");
        }
    }

    /// ICA-138: favorites round-trip through the sidecar beside the definition, in the order marked, by id where there
    /// is one, else by title (titles with quotes and other characters kept as they are); a file without favorites is
    /// written as version 1, which an Icarus reading only version 1 still reads; version 1 has no `favorites` key, a
    /// recipe has none, and favorites that are not tables of an id and a title are refused.
    #[test]
    fn favorites_round_trip_through_the_sidecar() {
        let d = folder("favorites");
        let config = d.join("config");
        let def = d.join("made-up.xdf");
        std::fs::write(&def, b"<XDFFORMAT>made up</XDFFORMAT>").unwrap();
        let mut f = File::new(Kind::Sidecar, &std::fs::read(&def).unwrap());
        assert!(render(&f).contains("format_version = 1\n"));
        f.favorites = vec![
            Favorite {
                id: Some(1),
                title: "Spark".into(),
            },
            Favorite {
                id: None,
                title: "Fuel \"main\" [rpm]".into(),
            },
        ];
        let text = render(&f);
        assert!(text.contains("format_version = 2\n"), "{text}");
        let at = save(&def, &config, &f).unwrap();
        assert_eq!(at, d.join("made-up.xdf.sidecar.toml"));
        let back = load(&def, &config, Kind::Sidecar).unwrap().file.unwrap().0;
        assert_eq!(back.favorites, f.favorites);
        assert_eq!(back, f);
        // by id where it has one (another map titled Spark is not it), by title where it has none
        assert!(
            back.favorites[0].is(Some(1), "Renamed") && !back.favorites[0].is(Some(7), "Spark")
        );
        assert!(back.favorites[1].is(None, "Fuel \"main\" [rpm]"));
        let v1 = format!("{}favorites = [\"Spark\"]\n", self::text(""));
        assert!(parse(&v1)
            .unwrap_err()
            .contains("unknown key \"favorites\""));
        let v2 =
            |extra: &str| self::text(extra).replace("format_version = 1\n", "format_version = 2\n");
        for (bad, why) in [
            ("favorites = [1]\n", "not a table"),
            ("favorites = \"Spark\"\n", "not a list of maps"),
            ("favorites = [{ id = 1 }]\n", "has no title"),
            (
                "favorites = [{ id = -1, title = \"Spark\" }]\n",
                "not a whole number of 32 bits",
            ),
            (
                "favorites = [{ title = \"Spark\", page = 2 }]\n",
                "unknown key \"page\"",
            ),
        ] {
            let got = parse(&v2(bad)).unwrap_err();
            assert!(got.contains(why), "{bad}: {got}");
        }
        let recipe =
            v2("favorites = [{ title = \"Spark\" }]\n").replace("\"sidecar\"", "\"recipe\"");
        assert!(parse(&recipe).unwrap_err().contains("not to a recipe"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// What `load` gives with nothing passed over.
    fn found(f: &File, at: &Path) -> Result<Loaded, String> {
        Ok(Loaded {
            file: Some((f.clone(), at.to_path_buf())),
            passed_over: None,
        })
    }

    const NONE: Result<Loaded, String> = Ok(Loaded {
        file: None,
        passed_over: None,
    });

    /// Beside the definition when its folder can be written to; read back only for that definition: once the definition
    /// changes, the file is refused as another definition's. A file there that does not read is left as it is. The new
    /// file a write goes through is never left behind.
    #[test]
    fn a_file_goes_beside_its_definition_and_belongs_to_it() {
        let d = folder("beside");
        let config = d.join("config");
        let def = d.join("made-up.xdf");
        std::fs::write(&def, b"<XDFFORMAT>made up</XDFFORMAT>").unwrap();
        assert_eq!(load(&def, &config, Kind::Sidecar), NONE);
        let f = File::new(Kind::Sidecar, &std::fs::read(&def).unwrap());
        let at = save(&def, &config, &f).unwrap();
        assert_eq!(at, d.join("made-up.xdf.sidecar.toml"));
        assert_eq!(load(&def, &config, Kind::Sidecar), found(&f, &at));
        assert_eq!(load(&def, &config, Kind::Recipe), NONE);
        assert!(!config.exists());
        // written again over itself: still one file, nothing else left in the folder
        save(&def, &config, &f).unwrap();
        let mut names: Vec<_> = std::fs::read_dir(&d)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["made-up.xdf", "made-up.xdf.sidecar.toml"]);
        // another definition's file is not written for this one
        let other = File::new(Kind::Sidecar, b"another definition");
        assert!(save(&def, &config, &other)
            .unwrap_err()
            .contains("another definition"));
        // the definition edited: its old sidecar is refused, with the reason, and not replaced (the folder can be
        // written to, so it is mine to move)
        std::fs::write(&def, b"<XDFFORMAT>edited</XDFFORMAT>").unwrap();
        let why = load(&def, &config, Kind::Sidecar).unwrap_err();
        assert!(why.contains("made for another definition"), "{why}");
        let edited = File::new(Kind::Sidecar, &std::fs::read(&def).unwrap());
        assert!(save(&def, &config, &edited)
            .unwrap_err()
            .contains("made for another definition"));
        // a newer Icarus's file there: refused, and left as it is
        let newer = text("").replace("= 1\n", "= 4\n");
        std::fs::write(&at, &newer).unwrap();
        assert!(save(&def, &config, &edited).unwrap_err().contains("newer"));
        assert_eq!(std::fs::read_to_string(&at).unwrap(), newer);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// `shelf` made read-only (0555); false, with the reason said, when this user can write there anyway
    /// (root), so the test has nothing to show.
    fn read_only(shelf: &Path) -> bool {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(shelf, std::fs::Permissions::from_mode(0o555)).unwrap();
        if writable(shelf) {
            eprintln!(
                "skipped: {} can be written to though it is 0555 (root?)",
                shelf.display()
            );
            return false;
        }
        true
    }

    fn writable_again(shelf: &Path) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(shelf, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// A definition in a folder that cannot be written to: the file goes to the config folder's
    /// `definitions/<sha256>/`, and is read from there; nothing is left in the read-only folder.
    #[test]
    fn a_read_only_definition_folder_uses_the_config_folder() {
        let d = folder("read-only");
        let shelf = d.join("shelf");
        std::fs::create_dir_all(&shelf).unwrap();
        let def = shelf.join("made-up.xdf");
        std::fs::write(&def, b"<XDFFORMAT>made up</XDFFORMAT>").unwrap();
        let config = d.join("config/icarus");
        let f = File::new(Kind::Recipe, &std::fs::read(&def).unwrap());
        if !read_only(&shelf) {
            writable_again(&shelf);
            let _ = std::fs::remove_dir_all(&d);
            return;
        }
        let at = save(&def, &config, &f);
        let read = load(&def, &config, Kind::Recipe);
        let left: Vec<_> = std::fs::read_dir(&shelf)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        writable_again(&shelf);
        let want = config
            .join("definitions")
            .join(&f.definition_sha256)
            .join("recipe.toml");
        assert_eq!(at, Ok(want.clone()));
        assert_eq!(read, found(&f, &want));
        assert_eq!(
            left,
            ["made-up.xdf"],
            "nothing was left in the read-only folder"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Another definition's file beside a definition in a read-only folder (the definition replaced since) does not
    /// hide the config folder's: the write goes there, the read passes the old one over and says so, and the old one is
    /// left as it is.
    #[test]
    fn a_stale_file_beside_a_read_only_definition_is_passed_over() {
        let d = folder("stale");
        let shelf = d.join("shelf");
        std::fs::create_dir_all(&shelf).unwrap();
        let def = shelf.join("made-up.xdf");
        let config = d.join("config/icarus");
        std::fs::write(&def, b"<XDFFORMAT>before</XDFFORMAT>").unwrap();
        let old = File::new(Kind::Sidecar, &std::fs::read(&def).unwrap());
        let stale = save(&def, &config, &old).unwrap();
        std::fs::write(&def, b"<XDFFORMAT>after</XDFFORMAT>").unwrap();
        let f = File::new(Kind::Sidecar, &std::fs::read(&def).unwrap());
        if !read_only(&shelf) {
            writable_again(&shelf);
            let _ = std::fs::remove_dir_all(&d);
            return;
        }
        let before = load(&def, &config, Kind::Sidecar);
        let at = save(&def, &config, &f);
        let after = load(&def, &config, Kind::Sidecar);
        let kept = std::fs::read_to_string(&stale);
        writable_again(&shelf);
        let before = before.unwrap();
        assert_eq!(before.file, None);
        assert!(before.passed_over.as_deref().is_some_and(|w| w
            .contains("made for another definition")
            && w.contains("passed over")));
        let want = config
            .join("definitions")
            .join(&f.definition_sha256)
            .join("sidecar.toml");
        assert_eq!(at, Ok(want.clone()));
        let after = after.unwrap();
        assert_eq!(after.file, Some((f, want)));
        assert!(after.passed_over.is_some());
        assert_eq!(kept.unwrap(), render(&old), "the old file is left as it is");
        let _ = std::fs::remove_dir_all(&d);
    }
}
