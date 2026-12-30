//! What a head unit's update file holds (ICA-288): Toyota's Entune 3.0 `.kwi`, looked at as data on this computer, with no
//! vehicle connected. Its plain header is read (the Model ID it is for, its version, notes and parts) and set against the
//! unit's own Model ID, since one owner was offered another model's file. Of the rest only how random it looks is
//! measured: nothing is decrypted, unpacked, changed or run.
//!
//! The header, big-endian, a text being its length (4 bytes) and its characters: the header's length, where the first
//! section ends, the Model ID, two numbers, the Model ID again, the unit ("Audio", "Navigation"), the kind ("program"),
//! a number, the version, the payload's length and offset; then notes, a count of parts with where each one's record is,
//! and the records (name, unit, "update", size, version). As CassieFox23/entune3-headunits describes it from nine files
//! (docs/REFERENCES.md); what that page calls not established is not read. A navigation file's section end lies past the
//! file on both it read, so there it is not taken for a file cut short. The files of 2016 to 2019 (15T...) have another
//! layout, which nobody describes whole: they are named, their parts not.

use std::fs::File;
use std::io::Read;
use std::os::unix::fs::FileExt;
use std::path::Path;

/// The longest header read; the files known have under 1 KiB.
const MOST_HEADER: u32 = 64 << 10;
const MOST_TEXT: usize = 512;
const MOST_PARTS: usize = 64;
/// A block's size and how many, spread over a section, are measured.
const BLOCK: usize = 64 << 10;
const SAMPLES: u64 = 32;
/// Bits per byte above which a block looks random: every block of the encrypted-looking files is over it.
const RANDOM: f64 = 7.99;

#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub name: String,
    /// As the header gives it; larger than what the file holds of it, so likely unpacked.
    pub size: u32,
    pub version: String,
}

/// How random a stretch of the file looks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Looks {
    /// Every block measured looks random: encrypted, or packed so that it cannot be told from it.
    Random,
    /// This many of the blocks measured do not.
    Partly(usize, usize),
    /// Too short to say.
    Short,
}

#[derive(Clone, Debug, PartialEq)]
pub struct UpdateFile {
    pub model: String,
    /// "Audio", "Navigation".
    pub unit: String,
    pub version: u32,
    pub notes: Vec<String>,
    pub parts: Vec<Part>,
    pub size: u64,
    pub payload: Looks,
    /// What lies after the first section (voice data in one file known): its length and how it looks.
    pub after: Option<(u64, Looks)>,
    /// The Model ID the file's name gives, when it is another one.
    pub named: Option<String>,
}

/// A Model ID in a text's beginning ("17TDT0NA-EA00_1021.kwi"): eight letters or digits, a dash, four more.
fn model_id(s: &str) -> Option<String> {
    let id = s.trim().get(..13)?.to_ascii_uppercase();
    let b = id.as_bytes();
    let ok = b[8] == b'-'
        && b[..2].iter().all(u8::is_ascii_digit)
        && b[2] == b'T'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 8 || c.is_ascii_alphanumeric());
    ok.then_some(id)
}

/// Reads the header from its beginning, field by field.
struct Fields<'a> {
    b: &'a [u8],
    at: usize,
}

impl Fields<'_> {
    fn number(&mut self) -> Option<u32> {
        let v = self.b.get(self.at..self.at + 4)?;
        self.at += 4;
        Some(u32::from_be_bytes(v.try_into().ok()?))
    }

    fn text(&mut self) -> Option<String> {
        let from = self.at;
        let n = self.number()? as usize;
        let t = (1..=MOST_TEXT)
            .contains(&n)
            .then(|| self.b.get(self.at..self.at + n))
            .flatten()
            .filter(|t| t.iter().all(|c| (0x20..0x7F).contains(c)));
        let Some(t) = t else {
            self.at = from;
            return None;
        };
        self.at += n;
        Some(String::from_utf8_lossy(t).trim().to_string())
    }
}

/// The part records' places, when the index of parts is at `at`: a count, then an offset each, the first record right
/// after them and the others in order. That shape is what tells it from a note.
fn index(b: &[u8], at: usize) -> Option<Vec<usize>> {
    let mut f = Fields { b, at };
    let n = f.number()? as usize;
    if !(1..=MOST_PARTS).contains(&n) {
        return None;
    }
    let places: Vec<usize> = (0..n)
        .map(|_| f.number().map(|v| v as usize))
        .collect::<Option<_>>()?;
    let sound =
        places[0] == f.at && places.windows(2).all(|w| w[0] < w[1]) && places[n - 1] < b.len();
    sound.then_some(places)
}

fn entropy(block: &[u8]) -> f64 {
    let mut n = [0u32; 256];
    for b in block {
        n[*b as usize] += 1;
    }
    let len = block.len() as f64;
    n.iter()
        .filter(|c| **c > 0)
        .map(|c| f64::from(*c) / len)
        .map(|p| -p * p.log2())
        .sum()
}

fn looks(f: &File, from: u64, to: u64) -> std::io::Result<Looks> {
    let blocks = to.saturating_sub(from) / BLOCK as u64;
    if blocks == 0 {
        return Ok(Looks::Short);
    }
    let n = blocks.min(SAMPLES);
    let mut buf = vec![0u8; BLOCK];
    let mut plain = 0;
    for i in 0..n {
        f.read_exact_at(&mut buf, from + i * blocks / n * BLOCK as u64)?;
        plain += usize::from(entropy(&buf) < RANDOM);
    }
    Ok(match plain {
        0 => Looks::Random,
        p => Looks::Partly(p, n as usize),
    })
}

/// Reads an update file's header and measures the rest.
pub fn read(path: &Path) -> Result<UpdateFile, String> {
    let said = |e: std::io::Error| format!("{}: {e}", path.display());
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let size = {
        // looked at before it is opened, so a pipe or a device is never waited on
        let m = std::fs::metadata(path).map_err(said)?;
        if !m.is_file() {
            return Err(format!("{}: not a regular file", path.display()));
        }
        m.len()
    };
    let f = File::open(path).map_err(said)?;
    let mut top = vec![];
    (&f).take(u64::from(MOST_HEADER))
        .read_to_end(&mut top)
        .map_err(said)?;
    if top.starts_with(b"PK\x03\x04") {
        return Err(
            "this is a zip, not a .kwi. Icarus does not look inside one; whether it goes onto the drive as it is or \
             unpacked is in the instructions it came with"
                .into(),
        );
    }
    let older = || {
        (0..top.len().min(1024))
            .find_map(|i| model_id(std::str::from_utf8(top.get(i..i + 13)?).ok()?))
            .filter(|m| m.starts_with("15T"))
    };
    let unknown = || {
        match older() {
        Some(m) => format!(
            "an update file for {m}, in the layout of 2016 to 2019, which nobody describes whole: its parts are not read"
        ),
        None => "not an update file Icarus knows (Toyota's Entune 3.0 .kwi), or its header is damaged".to_string(),
    }
    };
    let mut h = Fields { b: &top, at: 0 };
    let (Some(len), Some(end), Some(model)) = (h.number(), h.number(), h.text()) else {
        return Err(unknown());
    };
    let Some(model) = model_id(&model).filter(|m| m.len() == model.len()) else {
        return Err(unknown());
    };
    let damaged =
        |what: &str| format!("an update file for {model}, but damaged: {what}. Download it again");
    if u64::from(len) > size {
        return Err(damaged("the file ends inside its header"));
    }
    let b = top
        .get(..len as usize)
        .ok_or_else(|| damaged("its header's length is not a header's"))?;
    let mut h = Fields { b, at: h.at };
    let mut rest = || {
        h.number()?;
        h.number()?;
        let again = h.text()?;
        let unit = h.text()?;
        h.text()?;
        h.number()?;
        let version = h.number()?;
        let (long, from) = (h.number()?, h.number()?);
        Some((again, unit, version, long, from, h.at))
    };
    let (again, unit, version, long, from, mut at) =
        rest().ok_or_else(|| damaged("its header does not read"))?;
    if !again.eq_ignore_ascii_case(&model) {
        return Err(damaged(&format!(
            "its header names two units, {model} and {again}"
        )));
    }
    if from != len {
        return Err(damaged("its header and its payload do not meet"));
    }
    let mut notes = vec![];
    let places = loop {
        if let Some(p) = index(b, at) {
            break p;
        }
        let mut f = Fields { b, at };
        match f.text() {
            Some(t) => {
                notes.push(t);
                at = f.at;
            }
            None => at += 1,
        }
        if at >= b.len() {
            return Err(damaged("its header lists no parts"));
        }
    };
    let parts = places
        .iter()
        .map(|&at| {
            let mut f = Fields { b, at };
            let name = f.text()?;
            f.text()?;
            f.text()?;
            Some(Part {
                name,
                size: f.number()?,
                version: f.text()?,
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| damaged("one of its parts does not read"))?;
    let navigation = unit.eq_ignore_ascii_case("Navigation");
    let ends = u64::from(end).max(u64::from(from) + u64::from(long));
    if ends > size && !navigation {
        return Err(damaged(&format!(
            "it is cut short, {size} bytes of at least {ends}"
        )));
    }
    let end = u64::from(end).clamp(u64::from(len), size);
    let after = (end < size)
        .then(|| looks(&f, end, size).map(|l| (size - end, l)))
        .transpose()
        .map_err(said)?;
    Ok(UpdateFile {
        named: model_id(&name).filter(|n| *n != model),
        payload: looks(&f, u64::from(len), end).map_err(said)?,
        model,
        unit,
        version,
        notes,
        parts,
        size,
        after,
    })
}

/// Whether the file is for the unit with this Model ID; Err when `unit` is no Model ID.
pub fn fits(file: &UpdateFile, unit: &str) -> Result<bool, String> {
    // a bulletin and a tired eye both put a space in one ("17TMT2NA-DA 00")
    let unit: String = unit.chars().filter(|c| !c.is_whitespace()).collect();
    match model_id(&unit) {
        Some(m) if unit.len() == 13 => Ok(m == file.model),
        _ => Err(format!(
            "\"{unit}\" is not a whole Model ID (like 17TDT0NA-EA00), so whether the file fits cannot be said. The unit \
             shows its own under Menu, Setup, General, Software Update"
        )),
    }
}

fn say(l: Looks) -> String {
    match l {
        Looks::Random => "looks encrypted (random all through)".into(),
        Looks::Partly(p, n) => {
            format!("not all of it looks encrypted ({p} of {n} places measured)")
        }
        Looks::Short => "too short to say how it looks".into(),
    }
}

/// What the file holds, a line each.
pub fn lines(u: &UpdateFile) -> Vec<String> {
    let mb = |n: u64| format!("{:.1} MB", n as f64 / 1e6);
    let mut out = vec![
        format!("for        {} ({})", u.model, u.unit),
        format!("version    {}", u.version),
        format!("size       {}", mb(u.size)),
    ];
    out.extend(u.notes.iter().map(|n| format!("note       {n}")));
    out.extend(u.parts.iter().map(|p| {
        format!(
            "part       {}, version {}, {} by its header",
            p.name,
            p.version,
            mb(u64::from(p.size))
        )
    }));
    out.push(format!("contents   {}", say(u.payload)));
    if let Some((n, l)) = u.after {
        out.push(format!("after it   {} more: {}", mb(n), say(l)));
    }
    if let Some(n) = &u.named {
        out.push(format!(
            "CAREFUL    its name says {n}, its header {}",
            u.model
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(out: &mut Vec<u8>, s: &str) {
        out.extend((s.len() as u32).to_be_bytes());
        out.extend(s.as_bytes());
    }

    /// A made-up file in the described layout: `payload` after the header, `more` after the first section.
    fn made(model: &str, unit: &str, payload: &[u8], more: &[u8]) -> Vec<u8> {
        let build = |len: u32| {
            let mut b = vec![];
            b.extend(len.to_be_bytes());
            b.extend((len + payload.len() as u32).to_be_bytes());
            text(&mut b, model);
            b.extend([0, 0, 0, 1, 0, 0, 0, 33]);
            text(&mut b, model);
            text(&mut b, unit);
            text(&mut b, "program");
            for n in [1, 1010, payload.len() as u32, len, 1] {
                b.extend(n.to_be_bytes());
            }
            text(&mut b, "Audio : A made-up note");
            text(&mut b, "Various bug fixes");
            let mut records = vec![];
            let mut places = vec![];
            let first = b.len() + 4 + 2 * 4;
            for (name, size) in [("KERNEL", 3_000_000u32), ("SYSTEM", 400_000_000)] {
                places.push((first + records.len()) as u32);
                text(&mut records, name);
                text(&mut records, unit);
                text(&mut records, "update");
                records.extend(size.to_be_bytes());
                text(&mut records, "01202300");
            }
            b.extend(2u32.to_be_bytes());
            places.iter().for_each(|p| b.extend(p.to_be_bytes()));
            b.extend(records);
            b.extend([0xA5; 256]);
            b
        };
        let mut b = build(build(0).len() as u32);
        b.extend(payload);
        b.extend(more);
        b
    }

    /// Bytes that look random (xorshift), the same each run.
    fn noise(n: usize) -> Vec<u8> {
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        (0..n)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x >> 32) as u8
            })
            .collect()
    }

    fn at(dir: &Path, name: &str, b: &[u8]) -> Result<UpdateFile, String> {
        let p = dir.join(name);
        std::fs::write(&p, b).unwrap();
        read(&p)
    }

    #[test]
    fn a_file_shows_its_fields_and_whom_it_is_for() {
        let t = crate::TestDir::new("unitfile");
        let b = made(
            "17TDT0NA-EA00",
            "Audio",
            &noise(BLOCK * 3),
            &[b'v'; BLOCK * 2],
        );
        let u = at(&t, "17TDT0NA-EA00_1010.kwi", &b).unwrap();
        assert_eq!(
            (u.model.as_str(), u.unit.as_str(), u.version),
            ("17TDT0NA-EA00", "Audio", 1010)
        );
        assert_eq!(u.notes, ["Audio : A made-up note", "Various bug fixes"]);
        let parts: Vec<_> = u.parts.iter().map(|p| (p.name.as_str(), p.size)).collect();
        assert_eq!(parts, [("KERNEL", 3_000_000), ("SYSTEM", 400_000_000)]);
        assert_eq!(u.parts[1].version, "01202300");
        assert_eq!(u.payload, Looks::Random);
        assert_eq!(u.after, Some((BLOCK as u64 * 2, Looks::Partly(2, 2))));
        assert_eq!(u.named, None);
        assert_eq!(fits(&u, "17tdt0na-ea 00"), Ok(true));
        assert_eq!(fits(&u, "17TDT0NA-EA12"), Ok(false));
        for no in ["Entune", "17TDT0NA", "17TDT0NA-EA001", ""] {
            assert!(fits(&u, no).is_err(), "{no}");
        }
        // under another model's name: said
        let u = at(&t, "17TDT0NA-EA12_1010.kwi", &b).unwrap();
        assert_eq!(u.named.as_deref(), Some("17TDT0NA-EA12"));
        assert!(lines(&u).iter().any(|l| l.starts_with("CAREFUL")));
        // a navigation file's section may end past the file
        let b = made("17TMT2NA-DA02", "Navigation", &[7; BLOCK * 2], &[]);
        let u = at(&t, "nav.kwi", &b[..b.len() - 10]).unwrap();
        assert_eq!(u.payload, Looks::Partly(1, 1));
    }

    /// Cut anywhere, or with any one byte of its header changed, a file is refused or read, never a crash; cut ones are
    /// always refused.
    #[test]
    fn a_damaged_file_is_refused() {
        let t = crate::TestDir::new("unitfile-bad");
        let b = made("17TDT0NA-EA00", "Audio", &noise(1000), &[]);
        let head = b.len() - 1000;
        for cut in (0..head).step_by(7).chain([head, b.len() - 1]) {
            assert!(at(&t, "x.kwi", &b[..cut]).is_err(), "cut at {cut}");
        }
        for i in 0..head - 256 {
            for v in [0, 0xFF] {
                let mut c = b.clone();
                c[i] = v;
                let _ = at(&t, "x.kwi", &c);
            }
        }
        let short = at(&t, "x.kwi", &b[..b.len() - 1]).unwrap_err();
        assert!(
            short.contains("cut short") && short.contains("17TDT0NA-EA00"),
            "{short}"
        );
        let mut two = b.clone();
        let again = 8 + 4 + 13 + 8 + 4 + 12;
        two[again] = b'9';
        assert!(at(&t, "x.kwi", &two).unwrap_err().contains("two units"));
        for (bytes, why) in [
            (&b"PK\x03\x04rest"[..], "zip"),
            (b"", "not an update file"),
            (
                b"\0\0\0\x20junk and more junk, nothing at all",
                "not an update file",
            ),
            (b"\0\0\x03\x50....15TDDANA-CA01....name", "2016 to 2019"),
        ] {
            let e = at(&t, "x.kwi", bytes).unwrap_err();
            assert!(e.contains(why), "{e}");
        }
        assert!(read(&t).unwrap_err().contains("regular file"));
    }
}
