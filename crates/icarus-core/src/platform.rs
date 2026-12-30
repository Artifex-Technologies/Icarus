//! What the operating systems do differently (ICA-164), in one place: on Linux each function is the call it has always
//! been; on Windows it is the nearest thing Windows has, and where there is none, the comment says what is left out.

use std::fs::{File, OpenOptions};
use std::io;
use std::path::Path;

/// The locale whose measurements are shown ("en_US.UTF-8"): LC_ALL, LC_MEASUREMENT or LANG, the first that is set, else
/// on Windows the region format chosen in its settings, written the same way ("en_US"). Empty when nothing says.
pub fn locale() -> String {
    ["LC_ALL", "LC_MEASUREMENT", "LANG"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .find(|v| !v.is_empty())
        .unwrap_or_else(system_locale)
}

#[cfg(unix)]
fn system_locale() -> String {
    String::new()
}

#[cfg(windows)]
fn system_locale() -> String {
    // the longest name Windows gives, its closing zero included (LOCALE_NAME_MAX_LENGTH)
    let mut name = [0u16; 85];
    // SAFETY: the buffer is this function's own and its real length is given.
    let n = unsafe {
        windows_sys::Win32::Globalization::GetUserDefaultLocaleName(
            name.as_mut_ptr(),
            name.len() as i32,
        )
    };
    let n = usize::try_from(n).unwrap_or(0).saturating_sub(1);
    String::from_utf16_lossy(&name[..n]).replace('-', "_")
}

/// Which file something is, however its path is written: the disk and the file's number on it.
pub type FileId = (u64, u64);

/// The identity of an open file.
#[cfg(unix)]
pub fn file_id(f: &File) -> io::Result<FileId> {
    use std::os::unix::fs::MetadataExt;
    f.metadata().map(|m| (m.dev(), m.ino()))
}

/// The identity of the file at `path`, links followed. Linux only asks for it; Windows opens it with no right to read or
/// write, so a device is never asked (`device_name` first).
#[cfg(unix)]
pub fn path_id(path: &Path) -> io::Result<FileId> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(path).map(|m| (m.dev(), m.ino()))
}

#[cfg(windows)]
pub fn file_id(f: &File) -> io::Result<FileId> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
    };
    // SAFETY: the structure is plain data, filled by the call; the handle is `f`'s and open through it
    let i = unsafe {
        let mut i: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
        if GetFileInformationByHandle(f.as_raw_handle(), &mut i) == 0 {
            return Err(io::Error::last_os_error());
        }
        i
    };
    let number = (u64::from(i.nFileIndexHigh) << 32) | u64::from(i.nFileIndexLow);
    Ok((u64::from(i.dwVolumeSerialNumber), number))
}

#[cfg(windows)]
pub fn path_id(path: &Path) -> io::Result<FileId> {
    use std::os::windows::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;
    if device_name(path) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a device's name, not a file's",
        ));
    }
    // the flag lets a folder be opened too
    let f = OpenOptions::new()
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)?;
    file_id(&f)
}

/// Whether `path` is a name Windows gives a device in every folder (`COM3`, `nul.bin`, `\\.\PhysicalDrive0`): asking
/// Windows about one can open the device, so a file is never looked for there. Pure: it looks at the name alone.
pub fn device_name(path: &Path) -> bool {
    let whole = path.to_string_lossy().replace('/', "\\");
    if whole.starts_with(r"\\.\") || whole.to_ascii_uppercase().starts_with(r"\\?\GLOBALROOT") {
        return true;
    }
    let name = whole.rsplit('\\').next().unwrap_or("");
    let stem = name.split(['.', ':']).next().unwrap_or("");
    let stem = stem.trim_end().to_uppercase();
    let numbered = |of: &str| {
        stem.strip_prefix(of).is_some_and(|n| {
            let mut c = n.chars();
            matches!(
                (c.next(), c.next()),
                (Some('0'..='9' | '\u{b9}' | '\u{b2}' | '\u{b3}'), None)
            )
        })
    };
    matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || numbered("COM")
        || numbered("LPT")
}

/// Opens `path` to read without waiting for a pipe's other end and without a terminal becoming this program's.
pub fn open_quietly(path: &Path) -> io::Result<File> {
    let mut o = OpenOptions::new();
    o.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    #[cfg(windows)]
    if device_name(path) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a device's name, not a file's",
        ));
    }
    o.open(path)
}

/// The permissions a new file is made with. Windows has no such bits: a new file takes its folder's access rules, which in
/// a user's own folders are that user's alone.
pub fn mode(o: &mut OpenOptions, mode: u32) -> &mut OpenOptions {
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(o, mode);
    #[cfg(not(unix))]
    let _ = mode;
    o
}

/// A new folder for this user alone (0700; on Windows with its parent's access rules, see `mode`), its parents made too
/// when `parents`.
pub fn private_folder(path: &Path, parents: bool) -> io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(parents);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(path)
}

/// A file's permission bits. Windows knows only read-only or not: 0444 or 0644.
pub fn mode_of(m: &std::fs::Metadata) -> u32 {
    #[cfg(unix)]
    return std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o7777;
    #[cfg(not(unix))]
    if m.permissions().readonly() {
        0o444
    } else {
        0o644
    }
}

/// Gives the file at `path` the permission bits `mode`; on Windows it is made read-only when nobody may write, else not.
pub fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    #[cfg(unix)]
    let p = <std::fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode(mode);
    #[cfg(not(unix))]
    let p = {
        let mut p = std::fs::metadata(path)?.permissions();
        p.set_readonly(mode & 0o222 == 0);
        p
    };
    std::fs::set_permissions(path, p)
}

/// Whether the file with this metadata is a program: Linux's execute bits; on Windows any file (its name says it there).
pub fn runs(m: &std::fs::Metadata) -> bool {
    m.is_file() && (cfg!(not(unix)) || mode_of(m) & 0o111 != 0)
}

/// The file `lock_folder` locks where a folder itself cannot be.
pub const FOLDER_LOCK: &str = ".icarus.lock";

/// Locks the folder `dir` against any other Icarus until the file returned is dropped, waiting for it. Windows cannot
/// lock a folder: a file (`FOLDER_LOCK`) in it is locked instead.
pub fn lock_folder(dir: &Path) -> io::Result<File> {
    #[cfg(unix)]
    let f = File::open(dir)?;
    #[cfg(not(unix))]
    let f = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(FOLDER_LOCK))?;
    f.lock()?;
    Ok(f)
}

/// `from` renamed to `to` only if nothing is at `to`: Linux's `renameat2` with `RENAME_NOREPLACE`, Windows' `MoveFileEx`
/// without the flag that replaces.
#[cfg(unix)]
pub fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt as _;
    let c = |p: &Path| {
        std::ffi::CString::new(p.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a path with a NUL in it"))
    };
    let (from, to) = (c(from)?, c(to)?);
    // SAFETY: both are NUL-terminated strings that live through the call; AT_FDCWD reads them against the current folder
    let r = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if r == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(windows)]
pub fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt as _;
    use windows_sys::Win32::Storage::FileSystem::MoveFileExW;
    let c = |p: &Path| {
        let mut w: Vec<u16> = p.as_os_str().encode_wide().collect();
        if w.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a path with a NUL in it",
            ));
        }
        w.push(0);
        Ok(w)
    };
    let (from, to) = (c(from)?, c(to)?);
    // SAFETY: both are NUL-terminated strings that live through the call
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Writes `text` to `path` whole or not at all: into a new file beside it, flushed to the disk, then renamed over `path` and
/// the folder flushed, so a crash or a full disk midway leaves the old file as it was. The new file's name is this call's
/// alone (the process and a count), so two saves of one file at once, in one program or two, never write into one
/// another's: the last one renamed is the file. It is taken away on any error.
pub fn replace(path: &Path, text: impl AsRef<[u8]>) -> io::Result<()> {
    use std::io::Write as _;
    use std::sync::atomic::{AtomicU64, Ordering};
    static SAVES: AtomicU64 = AtomicU64::new(0);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let new = path.with_file_name(format!(
        ".{name}.new-{}-{}",
        std::process::id(),
        SAVES.fetch_add(1, Ordering::Relaxed)
    ));
    let written = (|| {
        let mut f = File::create(&new)?;
        f.write_all(text.as_ref())?;
        f.sync_all()?;
        drop(f);
        rename_over(&new, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&new);
        return written;
    }
    // the rename itself, on the disk
    if let Some(d) = path.parent().and_then(|d| File::open(d).ok()) {
        let _ = d.sync_all();
    }
    Ok(())
}

/// A rename over the file there. Windows refuses one for a moment while another program (a virus scanner, another save)
/// has the file: tried again for up to half a second.
fn rename_over(from: &Path, to: &Path) -> io::Result<()> {
    let mut tries = 0;
    loop {
        match std::fs::rename(from, to) {
            Err(e)
                if cfg!(windows) && e.kind() == io::ErrorKind::PermissionDenied && tries < 25 =>
            {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            r => return r,
        }
    }
}

/// A date and a time of day.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Civil {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

impl Civil {
    fn of(tm: &libc::tm) -> Civil {
        Civil {
            year: tm.tm_year as i64 + 1900,
            month: (tm.tm_mon + 1) as u32,
            day: tm.tm_mday as u32,
            hour: tm.tm_hour as u32,
            minute: tm.tm_min as u32,
            second: tm.tm_sec as u32,
        }
    }
}

/// Local time `secs` seconds after 1970.
pub fn local(secs: i64) -> Civil {
    let t = secs as libc::time_t;
    // SAFETY: tm is plain data, filled by the call; both pointers live through it
    unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        #[cfg(unix)]
        libc::localtime_r(&t, &mut tm);
        #[cfg(windows)]
        libc::localtime_s(&mut tm, &t);
        Civil::of(&tm)
    }
}

/// Now, local time.
pub fn local_now() -> Civil {
    // SAFETY: a null pointer asks for the answer alone
    local(unsafe { libc::time(std::ptr::null_mut()) } as i64)
}

/// Now, in UTC.
pub fn utc_now() -> Civil {
    // SAFETY: tm is plain data, filled by the call; the pointers live through it
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        #[cfg(unix)]
        libc::gmtime_r(&t, &mut tm);
        #[cfg(windows)]
        libc::gmtime_s(&mut tm, &t);
        Civil::of(&tm)
    }
}

/// When the file was last changed, in seconds after 1970 (0: not known, or before it).
pub fn modified(m: &std::fs::Metadata) -> i64 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64)
}

/// Fills `buf` from `at` bytes into the file. (On Windows this moves the file's own place too: seek before reading on.)
pub fn read_at(f: &File, buf: &mut [u8], at: u64) -> io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::FileExt::read_exact_at(f, buf, at);
    #[cfg(windows)]
    {
        let mut done = 0;
        while done < buf.len() {
            let n =
                std::os::windows::fs::FileExt::seek_read(f, &mut buf[done..], at + done as u64)?;
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            done += n;
        }
        Ok(())
    }
}

/// The terminal as it was before `hide_typing`.
pub struct Hidden(#[cfg(unix)] libc::termios, #[cfg(windows)] u32);

impl Hidden {
    /// Shows what is typed again.
    pub fn show(&self) {
        // SAFETY: standard input's own settings, as `hide_typing` read them
        #[cfg(unix)]
        unsafe {
            libc::tcsetattr(0, libc::TCSANOW, &self.0)
        };
        #[cfg(windows)]
        unsafe {
            use windows_sys::Win32::System::Console::{
                GetStdHandle, SetConsoleMode, STD_INPUT_HANDLE,
            };
            SetConsoleMode(GetStdHandle(STD_INPUT_HANDLE), self.0)
        };
    }
}

/// Stops the terminal showing what is typed, until `Hidden::show`. None when standard input is no terminal; an error when
/// it is one and would go on showing it.
pub fn hide_typing() -> io::Result<Option<Hidden>> {
    // SAFETY: termios is plain data, filled by tcgetattr before it is used
    #[cfg(unix)]
    unsafe {
        let mut t: libc::termios = std::mem::zeroed();
        if libc::isatty(0) != 1 || libc::tcgetattr(0, &mut t) != 0 {
            return Ok(None);
        }
        let was = Hidden(t);
        t.c_lflag &= !libc::ECHO;
        if libc::tcsetattr(0, libc::TCSAFLUSH, &t) != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Some(was))
    }
    // SAFETY: the handle is this process's own standard input; the mode is a number the call fills
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Console::{
            GetConsoleMode, GetStdHandle, SetConsoleMode, ENABLE_ECHO_INPUT, STD_INPUT_HANDLE,
        };
        let input = GetStdHandle(STD_INPUT_HANDLE);
        let mut mode = 0;
        if GetConsoleMode(input, &mut mode) == 0 {
            return Ok(None);
        }
        if SetConsoleMode(input, mode & !ENABLE_ECHO_INPUT) == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Some(Hidden(mode)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_devices_name_is_known_in_any_folder() {
        for d in [
            "COM3",
            "com3.bin",
            r"C:\dumps\NUL",
            "C:/dumps/aux.txt",
            r"\\.\COM12",
            r"\\.\PhysicalDrive0",
            "LPT1:",
            "con ",
        ] {
            assert!(device_name(Path::new(d)), "{d}");
        }
        for f in [
            "stock.bin",
            "COM.bin",
            "COM12.bin",
            "console.bin",
            r"C:\COM3\stock.bin",
            "",
        ] {
            assert!(!device_name(Path::new(f)), "{f}");
        }
    }

    #[test]
    fn a_file_is_itself_however_its_path_is_written() {
        let d = crate::TestDir::new("platform");
        std::fs::create_dir_all(d.join("sub")).unwrap();
        let (a, b) = (d.join("a"), d.join("b"));
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "a").unwrap();
        std::fs::hard_link(&a, d.join("a2")).unwrap();
        let id = path_id(&a).unwrap();
        assert_eq!(id, path_id(&d.join("sub/../a")).unwrap());
        assert_eq!(id, path_id(&d.join("a2")).unwrap());
        assert_eq!(id, file_id(&open_quietly(&a).unwrap()).unwrap());
        assert_ne!(id, path_id(&b).unwrap());
        assert!(path_id(&d.join("none")).is_err());
    }

    #[test]
    fn a_rename_never_replaces() {
        let d = crate::TestDir::new("platform-rename");
        let (a, b, c) = (d.join("a"), d.join("b"), d.join("c"));
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();
        assert_eq!(
            rename_new(&a, &b).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read(&b).unwrap(), b"b");
        rename_new(&a, &c).unwrap();
        assert!(!a.exists() && c.exists());
    }

    /// Many saves of one file at once all succeed, and what is left is one of them whole, with nothing beside it.
    #[test]
    fn saves_at_once_do_not_meet() {
        let d = crate::TestDir::new("platform-replace");
        let a = d.join("list.toml");
        let texts: Vec<String> = (0..8).map(|n| format!("{n}").repeat(20_000 + n)).collect();
        std::thread::scope(|s| {
            for t in &texts {
                let a = &a;
                s.spawn(move || {
                    for _ in 0..10 {
                        replace(a, t).unwrap();
                    }
                });
            }
        });
        assert!(texts.contains(&std::fs::read_to_string(&a).unwrap()));
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
        assert!(replace(&d.join("none/list.toml"), "x").is_err());
    }

    #[test]
    fn read_only_is_kept_and_a_folder_locks() {
        let d = crate::TestDir::new("platform-mode");
        let a = d.join("a");
        std::fs::write(&a, "a").unwrap();
        set_mode(&a, 0o444).unwrap();
        assert_eq!(mode_of(&std::fs::metadata(&a).unwrap()), 0o444);
        set_mode(&a, 0o644).unwrap();
        assert_eq!(mode_of(&std::fs::metadata(&a).unwrap()), 0o644);
        drop(lock_folder(&d).unwrap());
        drop(lock_folder(&d).unwrap());
    }

    #[test]
    fn local_time_is_a_date() {
        // whatever the time zone, this instant (2026-07-01 12:00 UTC) is on 30 June to 2 July
        let c = local(1_782_907_200);
        assert_eq!(c.year, 2026);
        assert!(matches!((c.month, c.day), (6, 30) | (7, 1 | 2)), "{c:?}");
        assert!(c.hour < 24 && c.minute < 60 && c.second == 0);
        assert!(local_now().year >= 2026);
    }
}
