//! What an image says it is (ICA-143, the check never-brick rule 2 rests on: an image is written only to the module it
//! was made for): its size and CRC-32, the ASCII runs in it shaped like calibration IDs and Toyota ECU part numbers, each
//! with its offset, and its ECU family only when markers make that certain. Read only: nothing here writes a file.
//!
//! The shapes, matched on the bytes as they are:
//!
//! - **A calibration ID** (what SAE J1979 service 09 PID 04 reports, kept zero padded): 8 to 16 characters, each an
//!   uppercase letter, a digit or a dash, with at least one digit and at least three different characters (so filler
//!   such as `00000000` or `--------` is not one), standing alone: the byte before it and the byte after it are not
//!   printable ASCII (a zero, 0xFF, any byte under 0x20 or over 0x7E), or the file's edge. Spaces padding a field at
//!   either end are not part of it (a 16-byte field holding an ID of 12 and four spaces). A run that is a part number
//!   (below) is listed as one, not as both.
//! - **A Toyota ECU part number** (89661 for an engine computer, 8966x for the family): `8966`, one digit, an optional
//!   dash and five uppercase letters or digits, with no letter or digit right before or after it.
//!
//! A vehicle's own calibration ID is looked for exactly (`find`), and only when it has a calibration ID's shape
//! (`calibration_shaped`): a short or filler one ("0", "00000000") would be found in any map's numbers.
//!
//! **The ECU family** is named only when every marker of exactly one family matches (`FAMILY_MARKERS`: bytes at fixed
//! offsets and the image's size); otherwise it is unknown, never guessed from a part number or a run of text. No family's
//! markers are listed yet: a family is listed only once its markers are checked on images of my own on the bench, so
//! every image is "unknown" for now.
//!
//! **Bounded.** `read` takes only a regular file (never a device, a pipe or a folder: checked before it is opened, opened
//! without waiting (`O_NONBLOCK`, so a pipe put in its place meanwhile cannot hold it up) and without becoming a
//! terminal's (`O_NOCTTY`), and checked again on the file opened, which must be the same file) of at most `MAX_BYTES`,
//! and refuses a larger one with the reason; each list is kept to its first `MAX_RUNS`.

use std::io::Read;
use std::path::Path;

/// The largest image read: 32 MiB. Engine computer images are a few MB; a larger file is not one.
pub const MAX_BYTES: u64 = 32 * 1024 * 1024;

/// The most runs of each shape listed; the rest are counted.
pub const MAX_RUNS: usize = 64;

/// One family's markers: what an image of it holds, all of which must match.
#[derive(Clone, Copy, Debug)]
pub struct Family {
    pub name: &'static str,
    /// The image's size in bytes.
    pub size: usize,
    /// Bytes at fixed offsets.
    pub bytes: &'static [(usize, &'static [u8])],
}

/// The families Icarus names, each by markers checked on images of that family. None yet.
pub const FAMILY_MARKERS: &[Family] = &[];

/// A run of text found in an image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub offset: usize,
    pub text: String,
}

/// What an image says it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub size: usize,
    pub crc32: u32,
    /// Runs shaped like calibration IDs, in the order they lie (the first `MAX_RUNS`).
    pub calibration_ids: Vec<Run>,
    /// How many there were in all.
    pub calibration_id_count: usize,
    /// Runs shaped like Toyota ECU part numbers (8966x), in the order they lie (the first `MAX_RUNS`).
    pub part_numbers: Vec<Run>,
    pub part_number_count: usize,
    /// The family, only when its markers make it certain.
    pub family: Option<&'static str>,
}

type OpenGuard = fn(&Path) -> Result<(), String>;
static OPEN_GUARD: std::sync::OnceLock<OpenGuard> = std::sync::OnceLock::new();

/// A check every `read` asks first, set once by the program (icarus-obd's `backup::install_guard`: a backup's secret
/// part is never opened, whichever page or command asks). Later calls change nothing.
pub fn set_open_guard(g: OpenGuard) {
    let _ = OPEN_GUARD.set(g);
}

/// The image at `path`, read whole: a regular file of at most `MAX_BYTES`, else refused with the reason (and refused
/// first by the open guard, when one is set).
pub fn read(path: &Path) -> Result<Vec<u8>, String> {
    if let Some(g) = OPEN_GUARD.get() {
        g(path)?;
    }
    let named = |e: std::io::Error| format!("{}: {e}", path.display());
    let regular = |m: &std::fs::Metadata| -> Result<(), String> {
        if !m.file_type().is_file() {
            return Err(format!(
                "{}: not a regular file (a device, a pipe or a folder): only an image file is read",
                path.display()
            ));
        }
        if m.len() > MAX_BYTES {
            return Err(format!(
                "{}: {} bytes, over the {} MiB an image is read up to: an engine computer's image is a few MB, so \
                 this is not one",
                path.display(),
                m.len(),
                MAX_BYTES / (1024 * 1024)
            ));
        }
        Ok(())
    };
    // Windows: even asking about a device's name can open it
    if cfg!(windows) && crate::platform::device_name(path) {
        return Err(format!(
            "{}: a device's name, not a regular file: only an image file is read",
            path.display()
        ));
    }
    // before opening: a device or a pipe is never opened (opening one can block, or change what it drives)
    let before = std::fs::metadata(path).map_err(named)?;
    regular(&before)?;
    let id = crate::platform::path_id(path).map_err(named)?;
    let f = crate::platform::open_quietly(path).map_err(named)?;
    let opened = f.metadata().map_err(named)?;
    regular(&opened)?;
    if crate::platform::file_id(&f).map_err(named)? != id {
        return Err(format!(
            "{}: the file changed while it was opened; try again",
            path.display()
        ));
    }
    let mut bytes = Vec::with_capacity(opened.len() as usize);
    f.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(named)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(format!(
            "{}: grew past the {} MiB an image is read up to while it was read",
            path.display(),
            MAX_BYTES / (1024 * 1024)
        ));
    }
    Ok(bytes)
}

/// The image's CRC-32 (the common one: reflected, polynomial 0xEDB88320, as zip and `crc32` give it).
pub fn crc32(bytes: &[u8]) -> u32 {
    crate::checksum::crc32(bytes.iter().copied()) as u32
}

fn printable(b: u8) -> bool {
    (0x20..=0x7E).contains(&b)
}

fn id_char(b: u8) -> bool {
    b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-'
}

fn alnum(b: u8) -> bool {
    b.is_ascii_alphanumeric()
}

/// Whether `id` is shaped like a calibration ID: 8 to 16 uppercase letters, digits and dashes, a digit among them and at
/// least three different characters. A kept ID that is not is too short or too plain to look for in an image.
pub fn calibration_shaped(id: &str) -> bool {
    shaped(id.as_bytes())
}

fn shaped(run: &[u8]) -> bool {
    let mut seen: Vec<u8> = run.to_vec();
    seen.sort_unstable();
    seen.dedup();
    (8..=16).contains(&run.len())
        && run.iter().all(|b| id_char(*b))
        && run.iter().any(u8::is_ascii_digit)
        && seen.len() >= 3
}

/// The length of the Toyota part number starting at `i`, if one does: `8966`, a digit, an optional dash, five
/// uppercase letters or digits, nothing alphanumeric on either side.
fn part_number_at(bytes: &[u8], i: usize) -> Option<usize> {
    if i > 0 && alnum(bytes[i - 1]) {
        return None;
    }
    let rest = bytes.get(i..)?;
    if !rest.starts_with(b"8966") || !rest.get(4)?.is_ascii_digit() {
        return None;
    }
    let dash = usize::from(rest.get(5) == Some(&b'-'));
    let tail = rest.get(5 + dash..10 + dash)?;
    if !tail
        .iter()
        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    {
        return None;
    }
    let len = 10 + dash;
    if rest.get(len).is_some_and(|b| alnum(*b)) {
        return None;
    }
    Some(len)
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// What the image says it is: its size, CRC-32, the runs shaped like calibration IDs and part numbers, and its family
/// when `FAMILY_MARKERS` make it certain.
pub fn identify(bytes: &[u8]) -> Identity {
    identify_with(bytes, FAMILY_MARKERS)
}

/// `identify`, the family named from `families`.
pub fn identify_with(bytes: &[u8], families: &[Family]) -> Identity {
    let mut parts: Vec<Run> = vec![];
    let mut i = 0;
    while i < bytes.len() {
        match part_number_at(bytes, i) {
            Some(len) => {
                parts.push(Run {
                    offset: i,
                    text: text(&bytes[i..i + len]),
                });
                i += len;
            }
            None => i += 1,
        }
    }
    // runs of printable text standing alone, each looked at whole
    let mut ids: Vec<Run> = vec![];
    let mut i = 0;
    while i < bytes.len() {
        if !printable(bytes[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && printable(bytes[i]) {
            i += 1;
        }
        // spaces padding a field are not part of what it holds
        let lead = bytes[start..i].iter().take_while(|b| **b == b' ').count();
        let at = start + lead;
        let run = bytes[at..i].trim_ascii_end();
        let a_part_number = parts
            .iter()
            .any(|p| p.offset == at && p.text.len() == run.len());
        if shaped(run) && !a_part_number {
            ids.push(Run {
                offset: at,
                text: text(run),
            });
        }
    }
    let (calibration_id_count, part_number_count) = (ids.len(), parts.len());
    ids.truncate(MAX_RUNS);
    parts.truncate(MAX_RUNS);
    Identity {
        size: bytes.len(),
        crc32: crc32(bytes),
        calibration_ids: ids,
        calibration_id_count,
        part_numbers: parts,
        part_number_count,
        family: family_of(bytes, families),
    }
}

/// The one family in `families` whose every marker matches; None when none does, or more than one (then which is not
/// certain).
fn family_of(bytes: &[u8], families: &[Family]) -> Option<&'static str> {
    let matching: Vec<&Family> = families
        .iter()
        .filter(|f| {
            f.size == bytes.len()
                && f.bytes
                    .iter()
                    .all(|(at, want)| bytes.get(*at..at + want.len()) == Some(*want))
        })
        .collect();
    match matching.as_slice() {
        [one] => Some(one.name),
        _ => None,
    }
}

/// Where `id` lies in the image, standing as a whole (no letter, digit or dash right before or after it, so an ID is
/// not found inside a longer one): every offset. An empty `id` is found nowhere.
pub fn find(bytes: &[u8], id: &str) -> Vec<usize> {
    let id = id.as_bytes();
    if id.is_empty() || id.len() > bytes.len() {
        return vec![];
    }
    let joined = |b: u8| alnum(b) || b == b'-';
    (0..=bytes.len() - id.len())
        .filter(|&i| {
            &bytes[i..i + id.len()] == id
                && (i == 0 || !joined(bytes[i - 1]))
                && bytes.get(i + id.len()).is_none_or(|b| !joined(*b))
        })
        .collect()
}

impl Identity {
    /// The image in lines, as `icarus image id` and the Maps page say it.
    pub fn lines(&self) -> Vec<String> {
        let runs = |what: &str, v: &[Run], all: usize| -> String {
            if v.is_empty() {
                return format!("{what}: none found");
            }
            let shown: Vec<String> = v
                .iter()
                .map(|r| format!("{} at 0x{:X}", r.text, r.offset))
                .collect();
            let more = if all > v.len() {
                format!(" (and {} more)", all - v.len())
            } else {
                String::new()
            };
            format!("{what}: {}{more}", shown.join(", "))
        };
        vec![
            format!("{} bytes (0x{:X}), CRC-32 {:08X}", self.size, self.size, self.crc32),
            runs(
                "Shaped like calibration IDs",
                &self.calibration_ids,
                self.calibration_id_count,
            ),
            runs(
                "Shaped like Toyota part numbers (8966x)",
                &self.part_numbers,
                self.part_number_count,
            ),
            format!(
                "ECU family: {}",
                self.family.unwrap_or(
                    "unknown (named only when its markers make it certain; no family's markers are known yet)"
                )
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up image: zeros, with `put` written at each offset.
    fn image(len: usize, put: &[(usize, &[u8])]) -> Vec<u8> {
        let mut b = vec![0u8; len];
        for (at, what) in put {
            b[*at..at + what.len()].copy_from_slice(what);
        }
        b
    }

    /// The common CRC-32's check value (the bytes "123456789"), and an image's size.
    #[test]
    fn size_and_crc32() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        let id = identify(&[0u8; 0x40]);
        assert_eq!((id.size, id.calibration_ids.len()), (0x40, 0));
        assert!(id.lines()[0].starts_with("64 bytes (0x40), CRC-32 "));
    }

    /// Calibration IDs by their shape, each with its offset (spaces padding a field left out); filler, runs inside
    /// longer text, too short or too long, lowercase, and runs with no digit are not; a part number is listed as one,
    /// not as an ID too. Every ID and part number here is made up.
    #[test]
    fn runs_shaped_like_calibration_ids_and_part_numbers() {
        let b = image(
            0x200,
            &[
                (0x10, b"ICARUS-SIM-CAL01"),
                (0x30, b"MADEUP12"),
                (0x40, &[0xFF]),
                (0x41, b"ZZ-TEST-9"),
                (0x4A, &[0xFF]),
                (0x60, b"00000000"),
                (0x70, b"SHORT12"),
                (0x80, b"THIS-IS-TOO-LONG-1234"),
                (0xA0, b"lower-case-12"),
                (0xB0, b"NODIGITSHERE"),
                (0xC0, b"in text MADEUP34 here"),
                (0xE0, b"89661-TEST0"),
                (0x100, b"Made up ECU 89663TEST1 for a test"),
                (0x140, b"x189661-TEST2"),
                (0x150, b"PAD-12345   "),
                (0x170, b"  LEAD-6789"),
            ],
        );
        let id = identify(&b);
        let found = |v: &[Run]| {
            v.iter()
                .map(|r| (r.offset, r.text.clone()))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            found(&id.calibration_ids),
            [
                (0x10, "ICARUS-SIM-CAL01".to_string()),
                (0x30, "MADEUP12".to_string()),
                (0x41, "ZZ-TEST-9".to_string()),
                (0x150, "PAD-12345".to_string()),
                (0x172, "LEAD-6789".to_string()),
            ]
        );
        assert_eq!(
            found(&id.part_numbers),
            [
                (0xE0, "89661-TEST0".to_string()),
                (0x10C, "89663TEST1".to_string()),
            ]
        );
        assert_eq!(id.family, None);
        let lines = id.lines();
        assert!(
            lines[1].contains("ICARUS-SIM-CAL01 at 0x10")
                && lines[2].contains("89661-TEST0 at 0xE0"),
            "{lines:?}"
        );
        assert!(lines[3].starts_with("ECU family: unknown"), "{lines:?}");
    }

    /// Only the first `MAX_RUNS` of each shape are listed; the rest are counted and said.
    #[test]
    fn a_long_list_is_cut_and_counted() {
        let mut b = vec![0u8; (MAX_RUNS + 5) * 16];
        for k in 0..MAX_RUNS + 5 {
            let t = format!("MADEUP{k:04}");
            b[k * 16..k * 16 + t.len()].copy_from_slice(t.as_bytes());
        }
        let id = identify(&b);
        assert_eq!(
            (id.calibration_ids.len(), id.calibration_id_count),
            (MAX_RUNS, MAX_RUNS + 5)
        );
        assert!(id.lines()[1].ends_with("(and 5 more)"), "{}", id.lines()[1]);
    }

    /// The vehicle's ID is found exactly and whole, never inside a longer ID.
    #[test]
    fn an_id_is_found_whole() {
        let b = image(
            0x80,
            &[
                (0x08, b"ICARUS-SIM-CAL01"),
                (0x30, b"ICARUS-SIM-CAL012"),
                (0x50, b"XICARUS-SIM-CAL01"),
            ],
        );
        assert_eq!(find(&b, "ICARUS-SIM-CAL01"), [0x08]);
        assert!(find(&b, "").is_empty());
        assert!(find(&b[..4], "ICARUS-SIM-CAL01").is_empty());
    }

    /// A family is named only when every marker of exactly one family matches: the size and each byte string. Two
    /// families matching, or a marker off by one byte, is unknown. The families are made up.
    #[test]
    fn a_family_only_when_its_markers_are_certain() {
        const A: Family = Family {
            name: "made-up A",
            size: 0x40,
            bytes: &[(0x00, b"\x12\x34"), (0x20, b"MU")],
        };
        const B: Family = Family {
            name: "made-up B",
            size: 0x40,
            bytes: &[(0x00, b"\x12\x34")],
        };
        let b = image(0x40, &[(0x00, b"\x12\x34"), (0x20, b"MU")]);
        assert_eq!(identify_with(&b, &[A]).family, Some("made-up A"));
        assert_eq!(identify_with(&b, &[A, B]).family, None, "two match");
        let off = image(0x40, &[(0x00, b"\x12\x34"), (0x20, b"MV")]);
        assert_eq!(identify_with(&off, &[A]).family, None);
        let longer = image(0x41, &[(0x00, b"\x12\x34"), (0x20, b"MU")]);
        assert_eq!(identify_with(&longer, &[A]).family, None);
        assert!(FAMILY_MARKERS.is_empty());
        // the shape a kept ID needs to be looked for
        assert!(calibration_shaped("ICARUS-SIM-CAL01"));
        for plain in ["0", "1", "00000000", "ABCDEFGH", "AB1", "lower-case-12"] {
            assert!(!calibration_shaped(plain), "{plain}");
        }
        assert_eq!(identify(&b).family, None);
    }

    /// `read`: a small file whole; a folder and a file that is not a regular one (a socket made for the test stands in
    /// for a device: no device is touched) refused before anything is opened, with the reason; a file past the limit
    /// refused by its size (a sparse file: nothing is written to the disk).
    #[test]
    fn only_a_regular_file_within_the_limit_is_read() {
        let d = crate::TestDir::new("identity");
        let small = d.join("made-up.bin");
        std::fs::write(&small, b"made up").unwrap();
        assert_eq!(read(&small).unwrap(), b"made up");
        let why = read(&d).unwrap_err();
        assert!(why.contains("not a regular file"), "{why}");
        // not a regular file: refused on what it is, never opened
        #[cfg(unix)]
        {
            let socket = d.join("made-up.sock");
            let _listening = std::os::unix::net::UnixListener::bind(&socket).unwrap();
            let why = read(&socket).unwrap_err();
            assert!(why.contains("not a regular file"), "{why}");
        }
        #[cfg(windows)]
        for device in ["NUL", "COM250", r"\\.\COM250"] {
            let why = read(Path::new(device)).unwrap_err();
            assert!(why.contains("not a"), "{why}");
        }
        let big = d.join("too-big.bin");
        let f = std::fs::File::create(&big).unwrap();
        f.set_len(MAX_BYTES + 1).unwrap();
        let why = read(&big).unwrap_err();
        assert!(why.contains("over the 32 MiB"), "{why}");
        let why = read(&d.join("missing.bin")).unwrap_err();
        assert!(why.contains("missing.bin"), "{why}");
        let _ = std::fs::remove_dir_all(&d);
    }
}
