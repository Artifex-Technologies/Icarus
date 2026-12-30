//! The whole-ECU backup vault (ICA-156, part 1): `~/Documents/Icarus/Backups/<label>/`. It keeps what an outside tool read
//! out of an engine computer (the main flash, the Sub CPU's or transmission MCU's flash, the EEPROM) byte for byte, each
//! read with its SHA-256, made read-only (0400) in a folder of mine alone (0700), outside any repository. This part sends
//! nothing to any ECU: it only copies files in and out (Icarus's own read is `memread`, which keeps its reads here).
//!
//! - **Verified** only when two independent reads of each part match (DESIGN rule 1). Reads are added to a label one at a
//!   time (`import` onto an existing label appends, never replaces); a part with one read is unverified, and so is one
//!   whose reads differ by a single bit (both are kept, as evidence). `Backup::status` re-reads every file from the disk
//!   and compares it with the SHA-256 kept in `backup.toml`, so a file changed afterwards is damage, not a match. A
//!   backup is verified when it holds the main flash and every part it holds is verified.
//! - **The identity record** (`Identity`): the label's part number, the main and Sub CPUs' calibration IDs and CVNs, the
//!   VIN, the MCU photo's path, and the tool and its version. It is kept in the vault only; `Backup::lines` shows the VIN
//!   masked.
//! - **The EEPROM is secret** (`Part::secret`): the EEPROM and immobilizer area is kept byte for byte, never decoded,
//!   edited or exported; it is stored as `eeprom-N.secret`, its SHA-256 is not shown, and `refuse_secret` is the check any
//!   page that opens a file must ask first (the Maps page does; ICA-149's hex view must): a path in the vault named
//!   `.secret` and a copy elsewhere with the same SHA-256 are both refused. Only a whole restore of the vehicle's own
//!   verified backup, unchanged, may ever write it back (ICA-157's gate; not built).
//! - **Never offered to a model**: nothing here is in `icarus mcp`, and no log, report or action-log line carries a
//!   backup's content, a hash of a secret part or a VIN.

use icarus_core::moddata::sha256_hex;
use serde::{Deserialize, Serialize};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

/// The most one dump may be: a flash is a few MiB; a larger file is not one.
pub const MAX_PART: u64 = 64 << 20;

/// The most reads of one part one import may give, and the most a part may keep: a dump is read a few times, not hundreds.
pub const MAX_READS_PER_IMPORT: usize = 4;
pub const MAX_READS_PER_PART: usize = 8;

/// What the action log gets for an import: nothing was sent to a module.
pub const IMPORT_LOG: &str = "backup-import (files kept only, nothing sent to any module)";

/// A part of an ECU a backup keeps.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Part {
    /// The main CPU's flash.
    Main,
    /// The Sub CPU's (or the transmission MCU's) flash.
    Sub,
    /// The EEPROM and immobilizer area: secret.
    Eeprom,
}

impl Part {
    pub const ALL: [Part; 3] = [Part::Main, Part::Sub, Part::Eeprom];

    pub fn name(self) -> &'static str {
        match self {
            Part::Main => "main",
            Part::Sub => "sub",
            Part::Eeprom => "eeprom",
        }
    }

    pub fn parse(s: &str) -> Result<Part, String> {
        Part::ALL
            .into_iter()
            .find(|p| p.name() == s.trim().to_ascii_lowercase())
            .ok_or(format!("{s:?} is not a part: main, sub or eeprom"))
    }

    /// Kept byte for byte and shown to nothing: the EEPROM and immobilizer area.
    pub fn secret(self) -> bool {
        self == Part::Eeprom
    }

    fn file(self, n: u32) -> String {
        if self.secret() {
            format!("{}-{n}.secret", self.name())
        } else {
            format!("{}-{n}.bin", self.name())
        }
    }
}

/// Who and what a backup is of.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Identity {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part_number: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_calibration_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_cvn: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_calibration_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_cvn: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vin: Option<String>,
    /// Where the photo of the MCU is (a path only; the photo is not copied).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub photo: Option<String>,
    /// The MCU's marking as read off the chip (ICA-157's same-hardware check; ICA-193).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcu_marking: Option<String>,
    /// The bench label (ICA-194) of a spare ECU on the bench; None for a vehicle's own ECU.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bench_label: Option<String>,
}

impl Identity {
    /// Fills what is empty from `new`; a value that differs from one already kept is refused (a backup is of one ECU).
    /// Returns the names of the fields it filled.
    fn merge(&mut self, new: &Identity) -> Result<Vec<&'static str>, String> {
        let mut filled = Vec::new();
        macro_rules! m {
            ($($f:ident),*) => {$(
                match (&self.$f, &new.$f) {
                    (Some(a), Some(b)) if a != b => {
                        return Err(format!("{} is already kept differently for this backup", stringify!($f)))
                    }
                    (None, Some(b)) => {
                        self.$f = Some(b.clone());
                        filled.push(stringify!($f));
                    }
                    _ => {}
                }
            )*};
        }
        m!(
            part_number,
            main_calibration_id,
            main_cvn,
            sub_calibration_id,
            sub_cvn,
            vin,
            photo,
            mcu_marking,
            bench_label
        );
        Ok(filled)
    }
}

/// One read of one part, as kept.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Read {
    pub part: String,
    pub n: u32,
    pub file: String,
    pub size: u64,
    pub sha256: String,
    pub imported: String,
}

/// `backup.toml`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: u32,
    pub label: String,
    pub tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_version: Option<String>,
    pub created: String,
    #[serde(default)]
    pub identity: Identity,
    #[serde(default)]
    pub reads: Vec<Read>,
}

/// Where backups are kept: `~/Documents/Icarus/Backups` (through `crate::env`, so a test's own home in tests).
pub fn library() -> PathBuf {
    crate::env("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("Documents/Icarus/Backups")
}

/// The git working tree `p` is in or would be in: the nearest existing folder above it (or itself) with a `.git`. A
/// relative path is made absolute from the current folder first: walked up alone, one that does not exist yet ends at
/// "" and misses the repository it would be made in.
pub(crate) fn work_tree_of(p: &Path) -> Option<PathBuf> {
    let mut at = std::path::absolute(p).ok()?;
    while at.symlink_metadata().is_err() {
        at = at.parent()?.to_path_buf();
    }
    at.canonicalize()
        .ok()?
        .ancestors()
        .find(|d| d.join(".git").symlink_metadata().is_ok())
        .map(Path::to_path_buf)
}

pub(crate) fn outside_repo(p: &Path, what: &str) -> Result<(), String> {
    match work_tree_of(p) {
        Some(t) => Err(format!(
            "{}: {what} is inside a git repository ({}): a backup stays out of repositories",
            p.display(),
            t.display()
        )),
        None => Ok(()),
    }
}

fn label_ok(label: &str) -> Result<(), String> {
    crate::bench::label_ok(label).map_err(|e| e.replace("bench label", "backup label"))
}

/// A file read whole, bounded and as itself: a regular file (checked on the file opened, which is opened without
/// blocking and without becoming a terminal's), not empty, at most `MAX_PART`.
fn read_file(p: &Path) -> Result<Vec<u8>, String> {
    let shown = p.display();
    let meta = std::fs::symlink_metadata(p).map_err(|e| format!("{shown}: {e}"))?;
    if meta.is_dir() {
        return Err(format!("{shown}: a folder, not a dump"));
    }
    let f = icarus_core::platform::open_quietly(p).map_err(|e| format!("{shown}: {e}"))?;
    let m = f.metadata().map_err(|e| format!("{shown}: {e}"))?;
    if !m.is_file() {
        return Err(format!("{shown}: not a regular file"));
    }
    if m.len() == 0 {
        return Err(format!("{shown}: empty"));
    }
    if m.len() > MAX_PART {
        return Err(format!(
            "{shown}: {} bytes is larger than a dump may be ({MAX_PART})",
            m.len()
        ));
    }
    let mut v = Vec::with_capacity(m.len() as usize);
    f.take(MAX_PART + 1)
        .read_to_end(&mut v)
        .map_err(|e| format!("{shown}: {e}"))?;
    if v.len() as u64 != m.len() {
        return Err(format!("{shown}: changed while it was read"));
    }
    Ok(v)
}

/// A new file holding `bytes`, never over another, with `mode`.
fn put(p: &Path, bytes: &[u8], mode: u32) -> Result<(), String> {
    let mut f = icarus_core::platform::mode(
        std::fs::OpenOptions::new().write(true).create_new(true),
        mode,
    )
    .open(p)
    .map_err(|e| format!("{}: {e}", p.display()))?;
    f.write_all(bytes)
        .and_then(|_| f.sync_all())
        // (Linux made it with its mode)
        .and_then(|_| match mode & 0o222 {
            0 if cfg!(windows) => icarus_core::platform::set_mode(p, mode),
            _ => Ok(()),
        })
        .map_err(|e| format!("{}: {e}", p.display()))
}

/// What to import: files of `parts`, each given once per read.
pub struct Import {
    pub label: String,
    pub tool: String,
    pub tool_version: Option<String>,
    pub parts: Vec<(Part, PathBuf)>,
    pub identity: Identity,
}

/// How a part stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// Two or more reads, all the same, all intact.
    Verified,
    /// Why not.
    Unverified(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartStatus {
    pub part: Part,
    pub reads: usize,
    pub state: State,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    pub parts: Vec<PartStatus>,
    pub verified: bool,
    /// Why not, when not.
    pub why: Option<String>,
    /// Things an import noticed but did not refuse (two files that look like copies of one dump). Independence of two
    /// reads is, in the end, my attestation: nothing here can see how a file was made.
    pub warnings: Vec<String>,
}

/// A backup in the vault.
pub struct Backup {
    pub dir: PathBuf,
    pub manifest: Manifest,
}

/// Keeps reads Icarus made itself (`memread`): each is written to a file in a folder of mine alone inside `lib`, taken in
/// by `import_in` under its rules, and that folder is removed.
pub(crate) fn keep_reads(
    lib: &Path,
    label: &str,
    tool: &str,
    part: Part,
    reads: &[Vec<u8>],
    identity: &Identity,
) -> Result<Status, String> {
    crate::guest::writes("a backup")?;
    label_ok(label)?;
    outside_repo(lib, "the backup folder")?;
    let e = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    std::fs::create_dir_all(lib).map_err(|x| e(lib, x))?;
    let tmp = lib.join(format!(".reading-{}", std::process::id()));
    icarus_core::platform::private_folder(&tmp, false).map_err(|x| e(&tmp, x))?;
    let kept = (|| {
        let mut parts = Vec::new();
        for (n, bytes) in reads.iter().enumerate() {
            let p = tmp.join(format!("{}-{}", part.name(), n + 1));
            put(&p, bytes, 0o600)?;
            parts.push((part, p));
        }
        import_in(
            lib,
            &Import {
                label: label.into(),
                tool: tool.into(),
                tool_version: Some(env!("CARGO_PKG_VERSION").into()),
                parts,
                identity: identity.clone(),
            },
        )
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    // the two files are two reads made here one after the other, not copies: the import's warning about their times is not so
    kept.map(|st| Status {
        warnings: vec![],
        ..st
    })
}

fn save_manifest(dir: &Path, m: &Manifest) -> Result<(), String> {
    let text = toml::to_string_pretty(m).map_err(|e| e.to_string())?;
    let tmp = dir.join(".backup.toml.new");
    let _ = std::fs::remove_file(&tmp);
    put(&tmp, text.as_bytes(), 0o600)?;
    std::fs::rename(&tmp, dir.join("backup.toml")).map_err(|e| e.to_string())
}

/// Keeps `req`'s files in `lib` under its label (a new backup, or more reads added to the one there), and says how the
/// backup stands. Refused, in words, in a guest session, for a label not fit to name a folder or differing from another
/// only by case, for a vault inside a git repository, for a file that is not a plain dump, for one file given twice, and
/// for an identity that differs from the one kept. Nothing is replaced; a failure leaves what was there as it was.
pub fn import_in(lib: &Path, req: &Import) -> Result<Status, String> {
    crate::guest::writes("a backup")?;
    label_ok(&req.label)?;
    if req.tool.trim().is_empty() {
        return Err("--tool NAME is needed: the outside tool the dumps came from".into());
    }
    if req.parts.is_empty() {
        return Err("no dump named (PART=FILE, PART one of main, sub, eeprom)".into());
    }
    outside_repo(lib, "the backup folder")?;
    crate::bench::label_free_in(lib, &req.label).map_err(|e| e.replace("bench", "backup"))?;
    let dir = lib.join(&req.label);
    // only a backup.toml that is not there makes a new backup: any other failure (permissions, a folder, bad text)
    // aborts, so the real manifest is never replaced and the read numbering never restarts
    let mut manifest = match std::fs::read_to_string(dir.join("backup.toml")) {
        Ok(t) => {
            let m: Manifest = toml::from_str(&t).map_err(|e| format!("backup.toml: {e}"))?;
            if m.tool != req.tool {
                return Err(format!(
                    "{:?} is kept from the tool {:?}, not {:?}: another label for another tool's dumps",
                    req.label, m.tool, req.tool
                ));
            }
            m
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Manifest {
            format: 1,
            label: req.label.clone(),
            tool: req.tool.clone(),
            tool_version: req.tool_version.clone(),
            created: crate::bench::utc_now().1,
            identity: Identity::default(),
            reads: vec![],
        },
        Err(e) => return Err(format!("{}: {e}", dir.join("backup.toml").display())),
    };
    for part in Part::ALL {
        let kept = manifest
            .reads
            .iter()
            .filter(|r| r.part == part.name())
            .count();
        let given = req.parts.iter().filter(|p| p.0 == part).count();
        if given > MAX_READS_PER_IMPORT || kept + given > MAX_READS_PER_PART {
            return Err(format!(
                "{}: too many reads ({given} given, {kept} kept): at most {MAX_READS_PER_IMPORT} at a time and \
                 {MAX_READS_PER_PART} kept for a part",
                part.name()
            ));
        }
    }
    let was_verified = !manifest.reads.is_empty()
        && Backup {
            dir: dir.clone(),
            manifest: manifest.clone(),
        }
        .status()
        .verified;
    let filled = manifest.identity.merge(&req.identity)?;
    // the restore gate trusts these typed fields: completing a backup's identity after it was verified is shown and logged
    // (the field names only, never the values)
    let late_fill = (was_verified && !filled.is_empty()).then(|| {
        format!(
            "identity field(s) {} filled after the backup was verified: the restore gate trusts them, check each against \
             the ECU's label",
            filled.join(", ")
        )
    });
    std::fs::create_dir_all(lib).map_err(|e| format!("{}: {e}", lib.display()))?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for d in [lib, dir.as_path()] {
        icarus_core::platform::set_mode(d, 0o700).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    // one file at a time: read, hash, write (never every dump in memory at once); a failure removes what this call made
    let mut made = Vec::new();
    let stamp = crate::bench::utc_now().1;
    // what each given file is, to refuse one file twice (path or inode) and to warn about two copies of one dump
    let mut seen: Vec<((u64, u64), PathBuf)> = Vec::new();
    let mut given: Vec<(Part, String, i64)> = Vec::new();
    let mut warnings = Vec::new();
    warnings.extend(late_fill.clone());
    let result = (|| {
        for (part, path) in &req.parts {
            let canon = path
                .canonicalize()
                .map_err(|e| format!("{}: {e}", path.display()))?;
            let meta = std::fs::metadata(&canon).map_err(|e| format!("{}: {e}", path.display()))?;
            let id = icarus_core::platform::path_id(&canon)
                .map_err(|e| format!("{}: {e}", path.display()))?;
            if seen.iter().any(|s| s.0 == id || s.1 == canon) {
                return Err(format!(
                    "{}: given twice (the same file, or a hard link to it): two reads of a part must be two files, or \
                     they prove nothing",
                    path.display()
                ));
            }
            seen.push((id, canon));
            let mtime = icarus_core::platform::modified(&meta);
            let bytes = read_file(path)?;
            let sha = sha256_hex(&bytes);
            if given
                .iter()
                .any(|g| g.0 == *part && g.1 == sha && g.2 == mtime)
            {
                warnings.push(format!(
                    "{}: the same bytes and the same modification time as another {} file in this import: if it is a \
                     copy of one dump, it is not a second read",
                    path.display(),
                    part.name()
                ));
            }
            given.push((*part, sha.clone(), mtime));
            let n = manifest
                .reads
                .iter()
                .filter(|r| r.part == part.name())
                .count() as u32
                + 1;
            let file = part.file(n);
            put(&dir.join(&file), &bytes, 0o400)?;
            made.push(dir.join(&file));
            manifest.reads.push(Read {
                part: part.name().into(),
                n,
                file,
                size: bytes.len() as u64,
                sha256: sha,
                imported: stamp.clone(),
            });
        }
        save_manifest(&dir, &manifest)
    })();
    if let Err(e) = result {
        for f in made {
            let _ = std::fs::remove_file(f);
        }
        // a folder this call made and left empty goes too (it only goes when empty)
        let _ = std::fs::remove_dir(&dir);
        return Err(e);
    }
    let parts: Vec<String> = Part::ALL
        .iter()
        .filter_map(|p| {
            let n = given.iter().filter(|r| r.0 == *p).count();
            (n > 0).then(|| format!("{}:{n}", p.name()))
        })
        .collect();
    crate::audit::log(&format!(
        "{IMPORT_LOG}: label {} parts {}",
        req.label,
        parts.join(",")
    ));
    if let Some(w) = &late_fill {
        crate::audit::log(&format!("{IMPORT_LOG}: label {} {w}", req.label));
    }
    let mut st = Backup { dir, manifest }.status();
    st.warnings = warnings;
    Ok(st)
}

/// The labels kept in `lib`, in order.
pub fn list_in(lib: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(lib)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().join("backup.toml").is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    v.sort();
    v
}

/// The backup kept as `label` in `lib`.
pub fn load_in(lib: &Path, label: &str) -> Result<Backup, String> {
    label_ok(label)?;
    let dir = lib.join(label);
    let text = std::fs::read_to_string(dir.join("backup.toml"))
        .map_err(|_| format!("no backup kept as {label:?}"))?;
    let manifest: Manifest =
        toml::from_str(&text).map_err(|e| format!("{label}: backup.toml: {e}"))?;
    Ok(Backup { dir, manifest })
}

impl Backup {
    fn reads_of(&self, part: Part) -> Vec<&Read> {
        self.manifest
            .reads
            .iter()
            .filter(|r| r.part == part.name())
            .collect()
    }

    /// The bytes of a read, when the file on the disk is still the one kept (its SHA-256 is).
    fn intact(&self, r: &Read) -> Result<Vec<u8>, String> {
        // `file` comes from backup.toml, which can be edited by hand: only the plain name this vault gives is read
        let ok = Part::parse(&r.part).is_ok_and(|p| p.file(r.n) == r.file);
        if !ok {
            return Err(format!(
                "{:?} is not a file name this vault keeps (part-N.bin or part-N.secret)",
                r.file
            ));
        }
        let bytes = read_file(&self.dir.join(&r.file))?;
        if sha256_hex(&bytes) == r.sha256 {
            Ok(bytes)
        } else {
            Err(format!("{} no longer matches its SHA-256", r.file))
        }
    }

    /// How each part and the whole stand, judged from the files as they are now.
    pub fn status(&self) -> Status {
        let mut parts = Vec::new();
        for part in Part::ALL {
            let rs = self.reads_of(part);
            if rs.is_empty() {
                continue;
            }
            let state = if let Some(e) = rs.iter().find_map(|r| self.intact(r).err()) {
                State::Unverified(format!("damaged: {e}"))
            } else if rs.iter().any(|r| r.sha256 != rs[0].sha256) {
                State::Unverified("the reads differ".into())
            } else if rs.len() < 2 {
                State::Unverified("one read only: a second, independent read is needed".into())
            } else {
                State::Verified
            };
            parts.push(PartStatus {
                part,
                reads: rs.len(),
                state,
            });
        }
        let why = if !parts.iter().any(|p| p.part == Part::Main) {
            Some("no main flash kept".to_string())
        } else {
            parts.iter().find_map(|p| match &p.state {
                State::Unverified(w) => Some(format!("{}: {w}", p.part.name())),
                State::Verified => None,
            })
        };
        Status {
            verified: why.is_none(),
            parts,
            why,
            warnings: Vec::new(),
        }
    }

    /// A verified part's bytes, to export. The secret part is never given; an unverified part is not either.
    pub fn bytes_of(&self, part: Part) -> Result<Vec<u8>, String> {
        if part.secret() {
            return Err(format!(
                "{} is secret: kept byte for byte, never shown, exported or edited (only a whole restore of the \
                 vehicle's own verified backup may write it back)",
                part.name()
            ));
        }
        let st = self.status();
        match st.parts.iter().find(|p| p.part == part) {
            None => Err(format!("no {} kept", part.name())),
            Some(PartStatus {
                state: State::Unverified(w),
                ..
            }) => Err(format!("{} is unverified ({w}): not exported", part.name())),
            Some(_) => self.intact(self.reads_of(part)[0]),
        }
    }

    /// A verified part's bytes for a whole restore (`flash`): the secret part too, and only from a part verified now
    /// (two equal reads, every file as kept). Built only with the simulator-only flash code: the default build holds no
    /// way to read the secret part back out.
    #[cfg(any(test, feature = "flash-sim"))]
    pub(crate) fn restore_bytes(&self, part: Part) -> Result<Vec<u8>, String> {
        let st = self.status();
        match st.parts.iter().find(|p| p.part == part) {
            None => Err(format!("no {} kept", part.name())),
            Some(PartStatus {
                state: State::Unverified(w),
                ..
            }) => Err(format!("{} is unverified ({w})", part.name())),
            Some(_) => self.intact(self.reads_of(part)[0]),
        }
    }

    /// The SHA-256 the vault recorded for a part (what a restore's image must hash to).
    #[cfg(any(test, feature = "flash-sim"))]
    pub(crate) fn stored_sha(&self, part: Part) -> Option<String> {
        self.reads_of(part).first().map(|r| r.sha256.clone())
    }

    /// What may be said of it: no secret part's hash, no VIN whole.
    pub fn lines(&self) -> Vec<String> {
        self.lines_with(&self.status())
    }

    /// `lines` for a status already taken (an import's), so the files are not read and hashed again.
    pub fn lines_with(&self, st: &Status) -> Vec<String> {
        let m = &self.manifest;
        let i = &m.identity;
        let mut v = vec![format!(
            "{}: {}",
            m.label,
            if st.verified {
                "verified".to_string()
            } else {
                format!("UNVERIFIED ({})", st.why.clone().unwrap_or_default())
            }
        )];
        v.push(format!(
            "tool {}{}",
            m.tool,
            m.tool_version
                .as_deref()
                .map(|t| format!(" {t}"))
                .unwrap_or_default()
        ));
        let show = |k: &str, o: &Option<String>| o.as_ref().map(|x| format!("{k}: {x}"));
        let vin = i
            .vin
            .as_deref()
            .map(|x| format!("VIN: {}", crate::vin::masked(x)));
        for l in [
            show("label part number", &i.part_number),
            show("main calibration ID", &i.main_calibration_id),
            show("main CVN", &i.main_cvn),
            show("sub calibration ID", &i.sub_calibration_id),
            show("sub CVN", &i.sub_cvn),
            vin,
            show("MCU photo", &i.photo),
            show("MCU marking", &i.mcu_marking),
            show("bench label", &i.bench_label),
        ]
        .into_iter()
        .flatten()
        {
            v.push(l);
        }
        for p in &st.parts {
            let rs = self.reads_of(p.part);
            let hash = if p.part.secret() {
                "secret, kept as is".to_string()
            } else {
                format!("SHA-256 {}", rs[0].sha256)
            };
            v.push(format!(
                "{}: {} bytes, {} read(s), {} ({hash})",
                p.part.name(),
                rs[0].size,
                p.reads,
                match &p.state {
                    State::Verified => "verified".to_string(),
                    State::Unverified(w) => format!("unverified: {w}"),
                }
            ));
        }
        v
    }
}

/// Writes a verified part of `label` to `out`: a new file (never over one), readable by me alone, outside any repository,
/// byte for byte what was imported. The secret part is refused.
pub fn export_in(lib: &Path, label: &str, part: Part, out: &Path) -> Result<String, String> {
    crate::guest::writes("an exported backup")?;
    let b = load_in(lib, label)?;
    let bytes = b.bytes_of(part)?;
    let dir = out
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    outside_repo(dir, "the destination")?;
    put(out, &bytes, 0o600)?;
    Ok(sha256_hex(&bytes))
}

/// How far a copy of a secret read may be shifted (trimmed or padded) and still be taken for it, in bytes.
const SHIFT: usize = 16;

/// Whether `cand` is a secret read `sec` kept whole, trimmed, padded or edited a little: of nearly the same length, and
/// at some small shift at least 90% of the bytes alike.
fn resembles(sec: &[u8], cand: &[u8]) -> bool {
    if sec.is_empty() || sec.len().abs_diff(cand.len()) > SHIFT {
        return false;
    }
    (-(SHIFT as isize)..=SHIFT as isize).any(|d| {
        let mut same = 0usize;
        for (i, b) in sec.iter().enumerate() {
            let j = i as isize + d;
            if j >= 0 && (j as usize) < cand.len() && cand[j as usize] == *b {
                same += 1;
            }
        }
        same * 10 >= sec.len() * 9
    })
}

/// Whether opening `path` must be refused for a vault in `lib`: any file inside the vault folder, whatever its name
/// (the vault is not an image folder: an exported part is opened from where it was exported), or a copy made elsewhere
/// of a secret read: the same SHA-256, or the same bytes trimmed or padded by a few bytes or edited a little
/// (`resembles`). A file that cannot be examined is not called secret here (it cannot be read either).
pub fn is_secret_in(lib: &Path, path: &Path) -> bool {
    let Ok(canon) = path.canonicalize() else {
        return false;
    };
    if let Ok(l) = lib.canonicalize() {
        if canon.starts_with(&l) {
            return true;
        }
    }
    let secrets: Vec<Vec<u8>> = list_in(lib)
        .iter()
        .filter_map(|l| load_in(lib, l).ok())
        .flat_map(|b| {
            b.reads_of(Part::Eeprom)
                .into_iter()
                .filter_map(|r| b.intact(r).ok())
                .collect::<Vec<_>>()
        })
        .collect();
    if secrets.is_empty() {
        return false;
    }
    let Ok(m) = std::fs::metadata(&canon) else {
        return false;
    };
    if !m.is_file()
        || !secrets
            .iter()
            .any(|s| (s.len() as u64).abs_diff(m.len()) <= SHIFT as u64)
    {
        return false;
    }
    read_file(&canon).is_ok_and(|b| secrets.iter().any(|s| *s == b || resembles(s, &b)))
}

/// Makes the check `refuse_secret` the one every open of a user-chosen image file goes through (`identity::read`): the
/// window and the command call it once at the start. Safe to call again.
pub fn install_guard() {
    icarus_core::identity::set_open_guard(refuse_secret);
}

/// The check every page that opens a file asks first (the Maps page and its hex view): Err, in words, for a secret part.
pub fn refuse_secret(path: &Path) -> Result<(), String> {
    if is_secret_in(&library(), path) {
        Err(format!(
            "{}: the EEPROM and immobilizer area of a backup is secret: kept byte for byte, never opened, decoded or \
             edited",
            path.display()
        ))
    } else {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Dir(crate::TestDir);
    impl Dir {
        fn new(tag: &str) -> Dir {
            Dir(crate::TestDir::new(&format!("backup-{tag}")))
        }
        fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
            let p = self.0.join(name);
            std::fs::write(&p, bytes).unwrap();
            p
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn flash(seed: u8, len: usize) -> Vec<u8> {
        (0..len)
            .map(|i| (i as u8).wrapping_mul(seed).wrapping_add(7))
            .collect()
    }

    fn req(label: &str, parts: Vec<(Part, PathBuf)>) -> Import {
        Import {
            label: label.into(),
            tool: "fixture-tool".into(),
            tool_version: Some("1.2".into()),
            parts,
            identity: Identity {
                part_number: Some("89661-00000".into()),
                main_calibration_id: Some("TESTCAL000001".into()),
                main_cvn: Some("AABBCCDD".into()),
                sub_calibration_id: Some("TESTSUB000002".into()),
                sub_cvn: Some("11223344".into()),
                vin: Some(crate::sim::VIN.into()),
                photo: Some("/photos/mcu.jpg".into()),
                mcu_marking: None,
                bench_label: None,
            },
        }
    }

    /// Import then export is byte for byte (SHA-256 equal), the kept files are 0400 in a 0700 folder, and the identity
    /// record holds both calibration IDs.
    #[test]
    fn import_then_export_round_trips_and_keeps_both_calibration_ids() {
        let d = Dir::new("rt");
        let lib = d.0.join("vault");
        let main = flash(3, 4096);
        let (a, b) = (d.file("a.bin", &main), d.file("b.bin", &main));
        let st = import_in(
            &lib,
            &req("spare-1", vec![(Part::Main, a), (Part::Main, b)]),
        )
        .unwrap();
        assert!(st.verified, "{st:?}");
        let backup = load_in(&lib, "spare-1").unwrap();
        let i = &backup.manifest.identity;
        assert_eq!(i.main_calibration_id.as_deref(), Some("TESTCAL000001"));
        assert_eq!(i.sub_calibration_id.as_deref(), Some("TESTSUB000002"));
        let mode =
            |p: &Path| icarus_core::platform::mode_of(&std::fs::metadata(p).unwrap()) & 0o777;
        // (Windows knows only read-only or not)
        let (file, folder) = if cfg!(unix) {
            (0o400, 0o700)
        } else {
            (0o444, 0o644)
        };
        assert_eq!(mode(&backup.dir.join("main-1.bin")), file);
        assert_eq!(mode(&backup.dir), folder);
        let out = d.0.join("out.bin");
        let sha = export_in(&lib, "spare-1", Part::Main, &out).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), main);
        assert_eq!(sha, sha256_hex(&main));
        assert_eq!(sha256_hex(&std::fs::read(&out).unwrap()), sha256_hex(&main));
        // never over a file
        assert!(export_in(&lib, "spare-1", Part::Main, &out).is_err());
        // the identity record round-trips through the file
        assert_eq!(load_in(&lib, "spare-1").unwrap().manifest, backup.manifest);
    }

    /// An identity field filled after the backup was verified is shown as a warning and logged (names only).
    #[test]
    fn an_identity_field_filled_after_verification_is_warned_about() {
        let d = Dir::new("late");
        let lib = d.0.join("vault");
        let main = flash(3, 1024);
        let (a, b) = (d.file("a.bin", &main), d.file("b.bin", &main));
        let st = import_in(
            &lib,
            &req("spare-1", vec![(Part::Main, a), (Part::Main, b)]),
        )
        .unwrap();
        assert!(st.verified, "{st:?}");
        let eep = flash(9, 64);
        let (e1, e2) = (d.file("e1.bin", &eep), d.file("e2.bin", &eep));
        let mut more = req("spare-1", vec![(Part::Eeprom, e1), (Part::Eeprom, e2)]);
        more.identity.mcu_marking = Some("SIMMCU-A".into());
        let st = import_in(&lib, &more).unwrap();
        assert!(
            st.warnings
                .iter()
                .any(|w| w.contains("mcu_marking") && w.contains("after the backup was verified")),
            "{:?}",
            st.warnings
        );
        assert!(
            st.warnings.iter().all(|w| !w.contains("SIMMCU")),
            "no value"
        );
    }

    /// A second read one bit different leaves the backup unverified, and both reads are kept. Adding a matching read
    /// later does not make a mismatch verified.
    #[test]
    fn a_read_one_bit_different_leaves_it_unverified() {
        let d = Dir::new("bit");
        let lib = d.0.join("vault");
        let main = flash(5, 2048);
        let mut other = main.clone();
        other[1000] ^= 0x01;
        let one = d.file("1.bin", &main);
        let st = import_in(&lib, &req("x", vec![(Part::Main, one)])).unwrap();
        assert!(!st.verified && st.why.unwrap().contains("second"));
        let two = d.file("2.bin", &other);
        let st = import_in(&lib, &req("x", vec![(Part::Main, two)])).unwrap();
        assert!(!st.verified);
        assert!(st.why.unwrap().contains("differ"));
        let b = load_in(&lib, "x").unwrap();
        assert_eq!(b.manifest.reads.len(), 2);
        assert!(
            b.bytes_of(Part::Main).is_err(),
            "unverified is not exported"
        );
        let three = d.file("3.bin", &main);
        assert!(
            !import_in(&lib, &req("x", vec![(Part::Main, three)]))
                .unwrap()
                .verified
        );
    }

    /// A file changed after it was kept is damage, not a match; a file given twice, a folder, an empty file and a
    /// device are refused; nothing is left from a refused import.
    #[test]
    fn damage_and_bad_inputs_are_refused() {
        let d = Dir::new("bad");
        let lib = d.0.join("vault");
        let m = flash(9, 1024);
        let (a, b) = (d.file("a.bin", &m), d.file("b.bin", &m));
        import_in(
            &lib,
            &req("y", vec![(Part::Main, a.clone()), (Part::Main, b)]),
        )
        .unwrap();
        let kept = lib.join("y/main-2.bin");
        icarus_core::platform::set_mode(&kept, 0o600).unwrap();
        std::fs::write(&kept, flash(9, 1025)).unwrap();
        let st = load_in(&lib, "y").unwrap().status();
        assert!(!st.verified && st.why.unwrap().contains("damaged"));
        let e = import_in(
            &lib,
            &req("z", vec![(Part::Main, a.clone()), (Part::Main, a.clone())]),
        )
        .unwrap_err();
        assert!(e.contains("given twice"), "{e}");
        assert!(!lib.join("z").exists());
        for bad in [
            d.0.to_path_buf(),
            d.file("empty.bin", b""),
            PathBuf::from("/dev/null"),
        ] {
            assert!(import_in(&lib, &req("w", vec![(Part::Main, bad)])).is_err());
        }
        assert!(!lib.join("w").exists());
        // labels: a path, a VIN, and one differing only by case
        for l in ["../x", "a/b", crate::sim::VIN] {
            assert!(
                import_in(&lib, &req(l, vec![(Part::Main, a.clone())])).is_err(),
                "{l}"
            );
        }
        assert!(import_in(&lib, &req("Y", vec![(Part::Main, a.clone())]))
            .unwrap_err()
            .contains("case"));
        // another tool's dumps do not go under the label
        let mut r = req("y", vec![(Part::Main, a)]);
        r.tool = "other".into();
        assert!(import_in(&lib, &r).is_err());
    }

    /// The vault is never inside a git repository.
    #[test]
    fn a_vault_inside_a_repository_is_refused() {
        let d = Dir::new("git");
        std::fs::create_dir_all(d.0.join("repo/.git")).unwrap();
        let f = d.file("a.bin", &flash(2, 64));
        let e = import_in(
            &d.0.join("repo/deep/vault"),
            &req("a", vec![(Part::Main, f.clone())]),
        )
        .unwrap_err();
        assert!(e.contains("git repository"), "{e}");
        assert!(!d.0.join("repo/deep").exists());
        std::fs::create_dir_all(d.0.join("vault")).unwrap();
        let g = d.file("b.bin", &flash(2, 64));
        import_in(
            &d.0.join("vault"),
            &req("a", vec![(Part::Main, f), (Part::Main, g)]),
        )
        .unwrap();
        let e = export_in(
            &d.0.join("vault"),
            "a",
            Part::Main,
            &d.0.join("repo/out.bin"),
        );
        assert!(e.unwrap_err().contains("git repository"));
    }

    /// A relative path that does not exist yet is judged from the current folder (the crate's, where the tests run): it
    /// is in the working tree the current folder is in, whichever that is. Walked up alone it ended at "" and was taken
    /// to be in none.
    #[test]
    fn a_relative_path_not_there_yet_is_judged_from_the_current_folder() {
        let here = work_tree_of(Path::new("."));
        assert_eq!(work_tree_of(Path::new("not-there-yet")), here);
        assert_eq!(
            work_tree_of(Path::new("not-there-yet/deeper/out.bin")),
            here
        );
        assert_eq!(
            outside_repo(Path::new("not-there-yet/vault"), "the backup folder").is_ok(),
            here.is_none()
        );
    }

    /// The EEPROM is secret: kept byte for byte, never exported, its hash never shown, and a path in the vault or a copy
    /// elsewhere is refused by the check the Maps page asks.
    #[test]
    fn the_eeprom_is_secret() {
        let d = Dir::new("sec");
        let lib = d.0.join("vault");
        let ee = flash(11, 512);
        let (m, e1, e2) = (
            d.file("m.bin", &flash(3, 256)),
            d.file("e1.bin", &ee),
            d.file("e2.bin", &ee),
        );
        let st = import_in(
            &lib,
            &req(
                "s",
                vec![
                    (Part::Main, m),
                    (Part::Eeprom, e1.clone()),
                    (Part::Eeprom, e2),
                ],
            ),
        )
        .unwrap();
        assert!(st
            .parts
            .iter()
            .any(|p| p.part == Part::Eeprom && p.state == State::Verified));
        let b = load_in(&lib, "s").unwrap();
        assert_eq!(std::fs::read(b.dir.join("eeprom-1.secret")).unwrap(), ee);
        assert!(b.bytes_of(Part::Eeprom).unwrap_err().contains("secret"));
        assert!(export_in(&lib, "s", Part::Eeprom, &d.0.join("o.bin")).is_err());
        let said = b.lines().join("\n");
        assert!(!said.contains(&sha256_hex(&ee)), "{said}");
        assert!(said.contains("secret"));
        assert!(!said.contains(crate::sim::VIN), "VIN masked: {said}");
        assert!(is_secret_in(&lib, &b.dir.join("eeprom-1.secret")));
        assert!(is_secret_in(&lib, &e1), "a copy elsewhere");
        // any file in the vault is refused, whatever its name
        assert!(is_secret_in(&lib, &b.dir.join("main-1.bin")));
        assert!(is_secret_in(&lib, &b.dir.join("backup.toml")));
        assert!(!is_secret_in(&lib, &d.0.join("nothing")));
        assert!(!is_secret_in(&lib, &d.file("other.bin", &flash(99, 300))));
    }

    /// The real vault is under the home's Documents/Icarus, a test's own home in tests.
    #[test]
    fn the_vault_is_in_the_documents_folder() {
        assert!(library().ends_with("Documents/Icarus/Backups"));
        assert!(library().starts_with(std::env::temp_dir()));
        refuse_secret(Path::new("/nonexistent")).unwrap();
    }

    fn eeprom_import(d: &Dir, lib: &Path, label: &str, ee: &[u8]) {
        let (m, e1, e2) = (
            d.file("m.bin", &flash(3, 256)),
            d.file("e1.bin", ee),
            d.file("e2.bin", ee),
        );
        import_in(
            lib,
            &req(
                label,
                vec![(Part::Main, m), (Part::Eeprom, e1), (Part::Eeprom, e2)],
            ),
        )
        .unwrap();
    }

    /// A copy of the EEPROM that was trimmed, padded or edited by a byte is still refused.
    #[test]
    fn a_trimmed_padded_or_edited_eeprom_copy_is_refused() {
        let d = Dir::new("sec2");
        let lib = d.0.join("vault");
        let ee = flash(11, 512);
        eeprom_import(&d, &lib, "s", &ee);
        let mut padded = ee.clone();
        padded.push(0);
        let trimmed = ee[..ee.len() - 1].to_vec();
        let mut edited = ee.clone();
        edited[100] ^= 0xFF;
        let mut shifted = vec![0xFF];
        shifted.extend_from_slice(&ee);
        for (name, bytes) in [
            ("padded", padded),
            ("trimmed", trimmed),
            ("edited", edited),
            ("shifted", shifted),
        ] {
            assert!(
                is_secret_in(&lib, &d.file(&format!("{name}.bin"), &bytes)),
                "{name}"
            );
        }
        // an unrelated file of the same size, and a flash image, are not
        assert!(!is_secret_in(&lib, &d.file("x.bin", &flash(77, 512))));
        assert!(!is_secret_in(&lib, &d.file("big.bin", &flash(3, 4096))));
    }

    /// `identity::read`, the one reader of a chosen image file, asks the guard: a vault file, an EEPROM copy with a byte
    /// appended and a sidecar-style read all fail, in the real vault of this test's home.
    #[test]
    fn the_shared_image_reader_refuses_a_secret_copy() {
        install_guard();
        let d = Dir::new("sec3");
        let lib = library();
        let ee = flash(21, 300);
        let (e1, e2) = (d.file("e1.bin", &ee), d.file("e2.bin", &ee));
        let st = import_in(
            &lib,
            &Import {
                label: "guardtest".into(),
                tool: "fixture-tool".into(),
                tool_version: None,
                parts: vec![(Part::Eeprom, e1), (Part::Eeprom, e2)],
                identity: Identity::default(),
            },
        )
        .unwrap();
        assert!(!st.verified);
        let kept = lib.join("guardtest/eeprom-1.secret");
        let mut plus = ee.clone();
        plus.push(7);
        let extra = d.file("plus.bin", &plus);
        let plain = d.file("plain.bin", &flash(5, 300));
        let r = [
            icarus_core::identity::read(&kept),
            icarus_core::identity::read(&extra),
            icarus_core::identity::read(&lib.join("guardtest/backup.toml")),
        ];
        let ok = icarus_core::identity::read(&plain);
        let _ = std::fs::remove_dir_all(lib.join("guardtest"));
        for e in r {
            assert!(e.unwrap_err().contains("secret"));
        }
        assert!(ok.is_ok());
    }

    #[test]
    fn an_unreadable_manifest_aborts_an_import_instead_of_starting_over() {
        let d = Dir::new("mf");
        let lib = d.0.join("vault");
        eeprom_import(&d, &lib, "k", &flash(11, 512));
        let man = lib.join("k/backup.toml");
        let before = std::fs::read(&man).unwrap();
        icarus_core::platform::set_mode(&man, 0o000).unwrap();
        if std::fs::read(&man).is_ok() {
            return; // running with powers that ignore the mode: nothing to show
        }
        let r = import_in(
            &lib,
            &req("k", vec![(Part::Main, d.file("m2.bin", &flash(3, 256)))]),
        );
        icarus_core::platform::set_mode(&man, 0o600).unwrap();
        assert!(r.is_err());
        assert_eq!(std::fs::read(&man).unwrap(), before);
        assert!(!lib.join("k/main-3.bin").exists());
    }

    #[test]
    fn too_many_reads_are_refused_and_a_file_name_from_the_manifest_is_checked() {
        let d = Dir::new("cap");
        let lib = d.0.join("vault");
        let files: Vec<_> = (0..=MAX_READS_PER_IMPORT)
            .map(|i| {
                (
                    Part::Main,
                    d.file(&format!("f{i}.bin"), &flash(i as u8, 64)),
                )
            })
            .collect();
        let e = import_in(&lib, &req("c", files)).unwrap_err();
        assert!(e.contains("too many"), "{e}");
        assert!(!lib.join("c").exists() || !lib.join("c/backup.toml").exists());
        // a hand-edited manifest pointing outside the vault is damage, never a read of that file
        eeprom_import(&d, &lib, "k", &flash(11, 512));
        let secretish = d.file("outside.bin", &flash(11, 256));
        let b = load_in(&lib, "k").unwrap();
        let mut m = b.manifest.clone();
        let r = m.reads.iter_mut().find(|r| r.part == "main").unwrap();
        r.file = "../../outside.bin".into();
        let bad = Backup {
            dir: b.dir.clone(),
            manifest: m,
        };
        let st = bad.status();
        assert!(!st.verified);
        assert!(st.why.unwrap().contains("not a file name"), "outside read");
        let _ = secretish;
    }

    #[test]
    fn one_file_given_twice_by_link_is_refused_and_copies_are_warned_about() {
        let d = Dir::new("dup");
        let lib = d.0.join("vault");
        let a = d.file("a.bin", &flash(3, 256));
        let link = d.0.join("link.bin");
        std::fs::hard_link(&a, &link).unwrap();
        let e = import_in(
            &lib,
            &req("h", vec![(Part::Main, a.clone()), (Part::Main, link)]),
        )
        .unwrap_err();
        assert!(e.contains("given twice"), "{e}");
        assert!(!lib.join("h/backup.toml").exists());
        // two copies with the same bytes and the same modification time: kept, with a warning
        let b = d.file("b.bin", &flash(3, 256));
        let t = std::fs::metadata(&a).unwrap().modified().unwrap();
        std::fs::File::options()
            .write(true)
            .open(&b)
            .unwrap()
            .set_modified(t)
            .unwrap();
        let st = import_in(&lib, &req("w", vec![(Part::Main, a), (Part::Main, b)])).unwrap();
        assert_eq!(st.warnings.len(), 1, "{:?}", st.warnings);
        assert!(st.warnings[0].contains("not a second read"));
    }
}
