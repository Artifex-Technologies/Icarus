//! A vehicle's history taken to another computer (ICA-217): its folder in the garage (reports, recordings, tunes, logs,
//! what I entered) and what I told Icarus about it (name, details, tires, live values, Read-Only), as one file.
//!
//! - **Without a passphrase** the file is a plain `.tar.gz` anything opens. It holds the VIN and, where a recording was
//!   made with GPS, where I was; the command says so.
//! - **With one** the same archive is encrypted: `MAGIC`, a 16-byte salt, a 24-byte nonce, then the archive under
//!   XChaCha20-Poly1305 with a key from Argon2id (64 MiB, 3 passes, 1 lane), everything before the ciphertext being
//!   authenticated with it. A wrong passphrase and a damaged file look the same and are both refused whole.
//! - **Never in it:** the backup vault (`backup`), any copy of a backup's secret part found in the folder, and links.
//!   What is left out is named.
//!
//! Bringing one in writes nothing over: every file is unpacked beside the garage first, and one that is there already
//! with other contents stops the whole import, unless I ask to keep mine and take only what is missing. Names in an
//! archive are never trusted: a path that leads out of the folder, a link or a device is refused.

use crate::garage::{self, Details, TireSetting};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

const MAGIC: &[u8] = b"ICARUS-GARAGE-1\n";
const SALT: usize = 16;
const NONCE: usize = 24;
const ABOUT: &str = "icarus-vehicle.toml";
const FOLDER: &str = "folder";
/// The most an archive may be, and may unpack to: far over any garage folder, so a made-up file cannot fill the disk.
const MOST: u64 = 2 << 30;
const MOST_UNPACKED: u64 = 8 << 30;
/// A passphrase shorter than this is refused.
pub const SHORTEST: usize = 8;

/// What Icarus was told about the vehicle, kept outside its folder.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct About {
    pub format: u32,
    pub vin: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default)]
    pub read_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_values: Option<Vec<u8>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Details>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tires: Option<TireSetting>,
}

#[derive(Debug, PartialEq)]
pub struct Exported {
    pub files: usize,
    pub bytes: u64,
    /// Files of the folder that are not in the archive, each with the reason.
    pub left_out: Vec<String>,
}

#[derive(Debug, PartialEq)]
pub struct Imported {
    pub about: About,
    pub dir: PathBuf,
    /// Files written.
    pub new: usize,
    /// Files that were here already, the same.
    pub same: usize,
    /// Files that were here already with other contents, mine kept.
    pub kept: Vec<String>,
}

/// Every regular file under `dir`, by its path from there, sorted; what is not one is named in `left_out`.
fn walk(
    dir: &Path,
    from: &Path,
    out: &mut Vec<PathBuf>,
    left_out: &mut Vec<String>,
) -> Result<(), String> {
    let said = |e: std::io::Error| format!("{}: {e}", dir.display());
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .map_err(said)?
        .collect::<Result<_, _>>()
        .map_err(said)?;
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let (kind, path) = (e.file_type().map_err(said)?, e.path());
        let rel = path.strip_prefix(from).unwrap_or(&path).to_path_buf();
        if kind.is_dir() {
            walk(&path, from, out, left_out)?;
        } else if kind.is_file() {
            out.push(rel);
        } else {
            left_out.push(format!("{} (a link, not a file)", rel.display()));
        }
    }
    Ok(())
}

fn header(len: u64, mode: u32, mtime: u64) -> tar::Header {
    let mut h = tar::Header::new_gnu();
    h.set_entry_type(tar::EntryType::Regular);
    h.set_size(len);
    h.set_mode(mode);
    h.set_mtime(mtime);
    h.set_uid(0);
    h.set_gid(0);
    h
}

/// The archive of the folder `dir`: `about`, then its files under `FOLDER`. `secret` says which files never go in.
fn pack(
    dir: &Path,
    about: &About,
    secret: &dyn Fn(&Path) -> bool,
) -> Result<(Vec<u8>, Exported), String> {
    let mut files = Vec::new();
    let mut done = Exported {
        files: 0,
        bytes: 0,
        left_out: Vec::new(),
    };
    walk(dir, dir, &mut files, &mut done.left_out)?;
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    let mut tar = tar::Builder::new(gz);
    let text = toml::to_string(about).map_err(|e| e.to_string())?;
    tar.append_data(
        &mut header(text.len() as u64, 0o644, 0),
        ABOUT,
        text.as_bytes(),
    )
    .map_err(|e| e.to_string())?;
    for rel in files {
        let path = dir.join(&rel);
        let said = |e: std::io::Error| format!("{}: {e}", path.display());
        if secret(&path) {
            done.left_out.push(format!(
                "{} (a backup's EEPROM and immobilizer area)",
                rel.display()
            ));
            continue;
        }
        // read whole, so a recording that grows meanwhile still has the length its entry says
        let bytes = std::fs::read(&path).map_err(said)?;
        let m = std::fs::metadata(&path).map_err(said)?;
        let mtime = m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        done.files += 1;
        done.bytes += bytes.len() as u64;
        if done.bytes > MOST {
            return Err("the vehicle's folder is over 2 GiB, more than one file holds here".into());
        }
        tar.append_data(
            &mut header(bytes.len() as u64, m.permissions().mode() & 0o777, mtime),
            Path::new(FOLDER).join(&rel),
            &bytes[..],
        )
        .map_err(said)?;
    }
    let gz = tar.into_inner().map_err(|e| e.to_string())?;
    Ok((gz.finish().map_err(|e| e.to_string())?, done))
}

fn cipher(passphrase: &str, salt: &[u8]) -> Result<XChaCha20Poly1305, String> {
    let params = argon2::Params::new(64 * 1024, 3, 1, Some(32)).map_err(|e| e.to_string())?;
    let mut key = [0u8; 32];
    argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
        .hash_password_into(passphrase.as_bytes(), salt, &mut key)
        .map_err(|e| e.to_string())?;
    Ok(XChaCha20Poly1305::new(Key::from_slice(&key)))
}

fn seal(archive: &[u8], passphrase: &str) -> Result<Vec<u8>, String> {
    if passphrase.chars().count() < SHORTEST {
        return Err(format!("a passphrase is at least {SHORTEST} characters"));
    }
    let mut out = MAGIC.to_vec();
    out.resize(MAGIC.len() + SALT + NONCE, 0);
    getrandom::fill(&mut out[MAGIC.len()..]).map_err(|e| e.to_string())?;
    let (salt, nonce) = out[MAGIC.len()..].split_at(SALT);
    let body = cipher(passphrase, salt)?
        .encrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: archive,
                aad: &out,
            },
        )
        .map_err(|_| "the archive could not be encrypted")?;
    out.extend(body);
    Ok(out)
}

/// Whether a file (its bytes) needs a passphrase.
pub fn encrypted(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC)
}

fn open(bytes: &[u8], passphrase: Option<&str>) -> Result<Vec<u8>, String> {
    if !encrypted(bytes) {
        return Ok(bytes.to_vec());
    }
    let passphrase = passphrase.ok_or("this file is encrypted: it needs its passphrase")?;
    let head = MAGIC.len() + SALT + NONCE;
    if bytes.len() < head {
        return Err("the file is cut short".into());
    }
    let (top, body) = bytes.split_at(head);
    let (salt, nonce) = top[MAGIC.len()..].split_at(SALT);
    cipher(passphrase, salt)?
        .decrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: body,
                aad: top,
            },
        )
        .map_err(|_| "wrong passphrase, or the file is damaged: nothing was imported".into())
}

/// Writes the archive of `dir` to the new file `out`, readable by me alone.
fn export_from(
    dir: &Path,
    about: &About,
    out: &Path,
    passphrase: Option<&str>,
    secret: &dyn Fn(&Path) -> bool,
) -> Result<Exported, String> {
    let (archive, done) = pack(dir, about, secret)?;
    let bytes = match passphrase {
        Some(p) => seal(&archive, p)?,
        None => archive,
    };
    let said = |e: std::io::Error| format!("{}: {e}", out.display());
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(out)
        .map_err(said)?;
    if let Err(e) = f.write_all(&bytes).and_then(|()| f.sync_all()) {
        let _ = std::fs::remove_file(out);
        return Err(said(e));
    }
    Ok(done)
}

/// Exports the vehicle with this VIN to the new file `out`.
pub fn export(vin: &str, out: &Path, passphrase: Option<&str>) -> Result<Exported, String> {
    let vin = vin.trim().to_uppercase();
    let (_, name, dir) = garage::vehicles()
        .into_iter()
        .find(|v| v.0.eq_ignore_ascii_case(&vin))
        .ok_or("this vehicle has no folder in the garage, so there is nothing to export")?;
    let details = garage::details(&vin);
    let about = About {
        format: 1,
        name: garage::load().get(&vin).cloned().or(name),
        read_only: crate::lock::read_only().contains(&vin),
        live_values: garage::cards(&vin),
        details: (details != Details::default()).then_some(details),
        tires: garage::tires(&vin),
        vin,
    };
    let vault = crate::backup::library();
    export_from(&dir, &about, out, passphrase, &|p| {
        crate::backup::is_secret_in(&vault, p)
    })
}

/// The folder an import is unpacked in first, removed when it is done with, whatever happened.
struct Staging(PathBuf);

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// An entry's path inside the vehicle's folder; Err for one that is not plainly inside it.
fn inside(path: &Path) -> Result<PathBuf, String> {
    let bad = || format!("the archive holds a path that is not a vehicle's file: {path:?}");
    let rel = path.strip_prefix(FOLDER).map_err(|_| bad())?;
    if rel.as_os_str().is_empty() || !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        return Err(bad());
    }
    Ok(rel.to_path_buf())
}

/// Unpacks an archive into `to`: what it says of the vehicle, and its files.
fn unpack(archive: &[u8], to: &Path) -> Result<(About, Vec<PathBuf>), String> {
    let bad = |e: std::io::Error| format!("the archive does not read: {e}");
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive).take(MOST_UNPACKED));
    let mut about: Option<About> = None;
    let mut files = Vec::new();
    for e in tar.entries().map_err(bad)? {
        let mut e = e.map_err(bad)?;
        let path = e.path().map_err(bad)?.into_owned();
        if e.header().entry_type() != tar::EntryType::Regular {
            return Err(format!(
                "the archive holds something that is not a file: {path:?}"
            ));
        }
        let Some(a) = &about else {
            if path != Path::new(ABOUT) || e.size() > 1 << 20 {
                return Err("this is not a vehicle exported by Icarus".into());
            }
            let mut text = String::new();
            e.read_to_string(&mut text).map_err(bad)?;
            let a: About = toml::from_str(&text).map_err(|x| {
                format!(
                    "what the archive says of its vehicle does not read: {}",
                    x.message()
                )
            })?;
            if a.format != 1 {
                return Err("this file was made by a newer Icarus: update this one first".into());
            }
            garage::unsavable(&a.vin)?;
            about = Some(a);
            continue;
        };
        let _ = a;
        let rel = inside(&path)?;
        let (mode, mtime) = (
            e.header().mode().map_err(bad)?,
            e.header().mtime().map_err(bad)?,
        );
        let target = to.join(&rel);
        let said = |x: std::io::Error| format!("{}: {x}", target.display());
        std::fs::create_dir_all(target.parent().unwrap_or(to)).map_err(said)?;
        let mut f = std::fs::File::create_new(&target).map_err(said)?;
        if std::io::copy(&mut e, &mut f).map_err(bad)? != e.size() {
            return Err("the archive is cut short: nothing was imported".into());
        }
        let _ = f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(mtime));
        // a stock tune stays read-only; nothing becomes a program or readable by more than an ordinary file is
        let mode = if mode & 0o200 == 0 { 0o444 } else { 0o644 };
        f.set_permissions(std::fs::Permissions::from_mode(mode))
            .map_err(said)?;
        files.push(rel);
    }
    Ok((
        about.ok_or("this is not a vehicle exported by Icarus")?,
        files,
    ))
}

/// Unpacks `archive` into the garage `lib`. `named`: the name I have for a VIN here already.
fn import_into(
    lib: &Path,
    archive: &[u8],
    keep_mine: bool,
    named: &dyn Fn(&str) -> Option<String>,
) -> Result<Imported, String> {
    std::fs::create_dir_all(lib).map_err(|e| format!("{}: {e}", lib.display()))?;
    let staging = Staging(lib.join(format!(".import-{}", std::process::id())));
    // one level down: a folder in the garage with a vehicle.toml in it is taken for that vehicle's own
    let unpacked = staging.0.join("files");
    std::fs::create_dir(&staging.0)
        .and_then(|()| std::fs::create_dir(&unpacked))
        .map_err(|e| format!("{}: {e}", staging.0.display()))?;
    let (mut about, files) = unpack(archive, &unpacked)?;
    about.vin = about.vin.trim().to_uppercase();
    let dir = garage::vehicles_in(lib)
        .into_iter()
        .find(|v| v.0.eq_ignore_ascii_case(&about.vin))
        .map(|v| v.2)
        .unwrap_or_else(|| {
            let name = named(&about.vin).or(about.name.clone());
            garage::folder_in(lib, &about.vin, name.as_deref())
        });
    let mut done = Imported {
        about,
        dir: dir.clone(),
        new: 0,
        same: 0,
        kept: Vec::new(),
    };
    let mut moves = Vec::new();
    for rel in &files {
        let (from, to) = (unpacked.join(rel), dir.join(rel));
        match std::fs::symlink_metadata(&to) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => moves.push((from, to)),
            Err(e) => return Err(format!("{}: {e}", to.display())),
            Ok(m) => {
                let same = m.is_file()
                    && std::fs::read(&to).map_err(|e| format!("{}: {e}", to.display()))?
                        == std::fs::read(&from).map_err(|e| format!("{}: {e}", from.display()))?;
                if same {
                    done.same += 1;
                } else if rel != Path::new("vehicle.toml") {
                    // the folder's own label follows the name I have for the vehicle here
                    done.kept.push(rel.display().to_string());
                }
            }
        }
    }
    if !done.kept.is_empty() && !keep_mine {
        return Err(format!(
            "{} file(s) are here already with other contents: {}. Nothing was imported; --keep-mine keeps them and brings \
             only what is missing",
            done.kept.len(),
            done.kept.join(", ")
        ));
    }
    for f in garage::FOLDERS {
        let d = dir.join(f);
        std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    for (from, to) in moves {
        let said = |e: std::io::Error| format!("{}: {e}", to.display());
        std::fs::create_dir_all(to.parent().unwrap_or(&dir)).map_err(said)?;
        std::fs::rename(&from, &to).map_err(said)?;
        done.new += 1;
    }
    Ok(done)
}

/// A line from the terminal that is not shown as it is typed; from a pipe, its next line.
pub fn ask_unseen(prompt: &str) -> Result<String, String> {
    /// Puts the terminal back as it was, whatever happens.
    struct Back(libc::termios);
    impl Drop for Back {
        fn drop(&mut self) {
            // SAFETY: standard input's own settings, read below
            unsafe { libc::tcsetattr(0, libc::TCSANOW, &self.0) };
            eprintln!();
        }
    }
    eprint!("{prompt}");
    // SAFETY: termios is plain data, filled by tcgetattr before it is used
    let _back = unsafe {
        let mut t: libc::termios = std::mem::zeroed();
        if libc::isatty(0) == 1 && libc::tcgetattr(0, &mut t) == 0 {
            let back = Back(t);
            t.c_lflag &= !libc::ECHO;
            if libc::tcsetattr(0, libc::TCSAFLUSH, &t) != 0 {
                return Err("the terminal would show the passphrase: nothing was done".into());
            }
            Some(back)
        } else {
            None
        }
    };
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    Ok(line.trim_end_matches(['\n', '\r']).to_string())
}

/// The bytes of a file to import, bounded.
pub fn read(file: &Path) -> Result<Vec<u8>, String> {
    let said = |e: std::io::Error| format!("{}: {e}", file.display());
    let m = std::fs::metadata(file).map_err(said)?;
    if !m.is_file() || m.len() > MOST {
        return Err(format!("{}: not a file, or over 2 GiB", file.display()));
    }
    std::fs::read(file).map_err(said)
}

/// Imports a vehicle from an export's bytes. What I already told this computer about the vehicle stays; only what it
/// does not know is taken over (Read-Only is only ever turned on).
pub fn import(bytes: &[u8], passphrase: Option<&str>, keep_mine: bool) -> Result<Imported, String> {
    crate::guest::writes("a vehicle's folder")?;
    let archive = open(bytes, passphrase)?;
    let names = garage::load();
    let done = import_into(&garage::library(), &archive, keep_mine, &|v| {
        names.get(v).cloned()
    })?;
    let (vin, a) = (&done.about.vin, &done.about);
    if a.read_only && !crate::lock::read_only().contains(vin) {
        crate::lock::set(vin, true)?;
    }
    if let (Some(n), false) = (&a.name, names.contains_key(vin)) {
        garage::set(vin, n)?;
    }
    if let (Some(d), true) = (&a.details, garage::details(vin) == Details::default()) {
        garage::set_details(vin, d)?;
    }
    if let (Some(t), None) = (&a.tires, garage::tires(vin)) {
        garage::set_tires(vin, Some(t.clone()))?;
    }
    if let (Some(c), None) = (&a.live_values, garage::cards(vin)) {
        garage::set_cards(vin, c)?;
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up VIN from the documentation's example.
    const VIN: &str = "1M8GDM9AXKP042788";

    fn about() -> About {
        About {
            format: 1,
            vin: VIN.into(),
            name: Some("1989 Test Coach".into()),
            ..Default::default()
        }
    }

    /// A garage folder with a stock tune (read-only), a nested file, bytes that are no text, and an empty file.
    fn folder(lib: &Path) -> PathBuf {
        let dir = garage::ensure_in(lib, VIN, Some("1989 Test Coach")).unwrap();
        std::fs::write(dir.join("OEM tunes/stock.bin"), [0u8, 255, 10, 13, 0]).unwrap();
        std::fs::set_permissions(
            dir.join("OEM tunes/stock.bin"),
            std::fs::Permissions::from_mode(0o444),
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("Logs/2026")).unwrap();
        std::fs::write(dir.join("Logs/2026/drive é.csv"), "time_s\n0.0\n").unwrap();
        std::fs::write(dir.join("Reports/empty.md"), "").unwrap();
        dir
    }

    fn contents(dir: &Path) -> Vec<(PathBuf, Vec<u8>, u32, u64)> {
        let mut files = Vec::new();
        walk(dir, dir, &mut files, &mut Vec::new()).unwrap();
        files
            .into_iter()
            .map(|f| {
                let p = dir.join(&f);
                let m = std::fs::metadata(&p).unwrap();
                let t = m.modified().unwrap();
                let secs = t.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
                let bytes = std::fs::read(&p).unwrap();
                (f, bytes, m.permissions().mode() & 0o222, secs)
            })
            .collect()
    }

    fn nobody(_: &str) -> Option<String> {
        None
    }

    fn bring(lib: &Path, file: &Path, pass: Option<&str>, keep: bool) -> Result<Imported, String> {
        import_into(lib, &open(&read(file)?, pass)?, keep, &nobody)
    }

    /// Out and back in on another garage, plain and encrypted: every file byte for byte with its date and whether it may
    /// be written. The encrypted file shows nothing of what is in it; a wrong passphrase, none, one bit changed anywhere
    /// and a file cut short are refused, and leave the garage empty.
    #[test]
    fn a_folder_comes_back_byte_for_byte() {
        let t = crate::TestDir::new("garage-move");
        let dir = folder(&t.join("here"));
        for (n, pass) in [None, Some("correct horse battery")]
            .into_iter()
            .enumerate()
        {
            let out = t.join(format!("out{n}"));
            let done = export_from(&dir, &about(), &out, pass, &|_| false).unwrap();
            assert_eq!((done.files, done.left_out.len()), (4, 0));
            assert_eq!(
                std::fs::metadata(&out).unwrap().permissions().mode() & 0o777,
                0o600
            );
            let lib = t.join(format!("there{n}"));
            let got = bring(&lib, &out, pass, false).unwrap();
            assert_eq!((got.new, got.same, got.about), (4, 0, about()));
            assert_eq!(contents(&got.dir), contents(&dir));
            assert!(got.dir.join("Custom tunes").is_dir());
            // again: all the same, nothing done
            let again = bring(&lib, &out, pass, false).unwrap();
            assert_eq!((again.new, again.same), (0, 4));
            assert_eq!(
                std::fs::read_dir(&lib).unwrap().count(),
                1,
                "nothing left behind"
            );
            assert!(export_from(&dir, &about(), &out, pass, &|_| false).is_err());
        }
        let sealed = std::fs::read(t.join("out1")).unwrap();
        assert!(!sealed.windows(VIN.len()).any(|w| w == VIN.as_bytes()));
        assert!(open(&sealed, None).unwrap_err().contains("passphrase"));
        assert!(open(&sealed, Some("correct horse"))
            .unwrap_err()
            .contains("wrong"));
        for at in [
            MAGIC.len(),
            MAGIC.len() + SALT,
            MAGIC.len() + SALT + NONCE,
            sealed.len() - 1,
        ] {
            let mut b = sealed.clone();
            b[at] ^= 1;
            assert!(
                open(&b, Some("correct horse battery")).is_err(),
                "byte {at}"
            );
        }
        assert!(open(&sealed[..30], Some("correct horse battery")).is_err());
        assert!(seal(b"x", "short").is_err());
        let plain = std::fs::read(t.join("out0")).unwrap();
        let lib = t.join("cut");
        assert!(import_into(&lib, &plain[..plain.len() / 2], false, &nobody).is_err());
        assert_eq!(std::fs::read_dir(&lib).unwrap().count(), 0);
    }

    /// A file here with other contents stops the import, naming it, and nothing is written; asked to keep mine, only the
    /// missing ones come.
    #[test]
    fn nothing_of_mine_is_written_over() {
        let t = crate::TestDir::new("garage-move-mine");
        let dir = folder(&t.join("here"));
        let out = t.join("out");
        export_from(&dir, &about(), &out, None, &|_| false).unwrap();
        let lib = t.join("there");
        let mine = garage::ensure_in(&lib, VIN, Some("My own name")).unwrap();
        std::fs::write(mine.join("Reports/empty.md"), "mine").unwrap();
        let before = contents(&mine);
        let e = bring(&lib, &out, None, false).unwrap_err();
        assert!(
            e.contains("Reports/empty.md") && e.contains("--keep-mine"),
            "{e}"
        );
        assert_eq!(contents(&mine), before);
        let got = bring(&lib, &out, None, true).unwrap();
        assert_eq!((got.dir.as_path(), got.new), (mine.as_path(), 2));
        assert_eq!(got.kept, ["Reports/empty.md"]);
        assert_eq!(
            std::fs::read(mine.join("Reports/empty.md")).unwrap(),
            b"mine"
        );
    }

    /// A backup's secret part and a link in the folder are left out, and named.
    #[test]
    fn a_secret_part_and_a_link_are_left_out() {
        let t = crate::TestDir::new("garage-move-secret");
        let dir = folder(&t.join("here"));
        std::fs::write(dir.join("Reports/eeprom.bin"), b"SECRET PART").unwrap();
        std::os::unix::fs::symlink("/etc/hostname", dir.join("Logs/link")).unwrap();
        let out = t.join("out");
        let done = export_from(&dir, &about(), &out, None, &|p| p.ends_with("eeprom.bin")).unwrap();
        assert_eq!((done.files, done.left_out.len()), (4, 2));
        let got = bring(&t.join("there"), &out, None, false).unwrap();
        assert!(!got.dir.join("Reports/eeprom.bin").exists());
        assert!(!got.dir.join("Logs/link").exists());
    }

    /// Archives nobody honest made: a path out of the folder, an absolute one, a link, no word of the vehicle, a VIN that
    /// is none. Each is refused and nothing is written anywhere.
    #[test]
    fn a_made_up_archive_is_refused() {
        let t = crate::TestDir::new("garage-move-bad");
        let make = |about: Option<&str>, path: &[u8], kind: tar::EntryType| -> Vec<u8> {
            let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            let mut b = tar::Builder::new(gz);
            if let Some(a) = about {
                b.append_data(&mut header(a.len() as u64, 0o644, 0), ABOUT, a.as_bytes())
                    .unwrap();
            }
            let mut h = header(4, 0o644, 0);
            h.set_entry_type(kind);
            h.as_mut_bytes()[..path.len()].copy_from_slice(path);
            if kind == tar::EntryType::Symlink {
                h.set_size(0);
                h.set_link_name("/etc").unwrap();
            }
            h.set_cksum();
            let body: &[u8] = if kind == tar::EntryType::Symlink {
                b""
            } else {
                b"evil"
            };
            b.append(&h, body).unwrap();
            b.into_inner().unwrap().finish().unwrap()
        };
        let good = toml::to_string(&about()).unwrap();
        let regular = tar::EntryType::Regular;
        let bad_vin = good.replace(VIN, "../../../etc");
        for (archive, what) in [
            (make(Some(&good), b"folder/../../evil", regular), "out"),
            (make(Some(&good), b"/evil", regular), "absolute"),
            (make(Some(&good), b"evil", regular), "beside the folder"),
            (
                make(Some(&good), b"folder/x", tar::EntryType::Symlink),
                "a link",
            ),
            (make(None, b"folder/x", regular), "no word of the vehicle"),
            (make(Some(&bad_vin), b"folder/x", regular), "no VIN"),
            (b"not an archive".to_vec(), "no archive"),
        ] {
            let lib = t.join("lib");
            assert!(
                import_into(&lib, &archive, true, &nobody).is_err(),
                "{what}"
            );
            assert_eq!(std::fs::read_dir(&lib).unwrap().count(), 0, "{what}");
            assert!(!t.join("evil").exists(), "{what}");
        }
        let fine = make(Some(&good), b"folder/x", regular);
        assert_eq!(
            import_into(&t.join("lib"), &fine, false, &nobody)
                .unwrap()
                .new,
            1
        );
    }
}
