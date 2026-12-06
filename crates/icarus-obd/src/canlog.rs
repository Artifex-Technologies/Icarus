//! Capture files other CAN tools read and write (ICA-247): candump's log format and Vector's ASC. Written from the
//! formats' public descriptions. A bus watch can save what it saw this way and the Bus page can open such a file; nothing
//! here touches a bus.
//!
//! candump: `(1234567890.123456) can0 123#DEADBEEF`, an extended ID as 8 hex digits (`12345678#..`), a remote frame as
//! `123#R` (`123#R4` when its length is given). ASC: a few header lines, then
//! `   0.123456 1  123             Rx   d 4 DE AD BE EF` (a `x` after an extended ID, `r` for a remote frame).

use std::io::Read;

/// The largest capture file read (bytes): a longer one is refused, not read in part.
pub const MAX_BYTES: u64 = 64 * 1024 * 1024;
/// The most frames a capture file read or a watch saved holds: a file with more is refused (with the line the limit was
/// passed at), a watch keeps this many and says the rest were not saved. Bytes alone do not bound it (a tiny line is a
/// frame), and each frame takes memory in the table, the meter and the copy kept for saving.
pub const MAX_RECORDS: usize = 200_000;

#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    /// Seconds: since the watch began (ASC), or as the file's clock says (candump).
    pub at: f64,
    pub id: u32,
    pub ext: bool,
    pub remote: bool,
    /// The data length (a remote frame has this and no data).
    pub dlc: u8,
    pub data: Vec<u8>,
}

impl From<&crate::bus::Frame> for Record {
    fn from(f: &crate::bus::Frame) -> Record {
        Record {
            at: f.at,
            id: f.id,
            ext: f.ext,
            remote: false,
            dlc: f.data.len().min(8) as u8,
            data: f.data.clone(),
        }
    }
}

impl Record {
    /// As a watched frame. A remote frame has no data to show: callers skip those (`remote`) when feeding an analyzer.
    pub fn frame(&self) -> crate::bus::Frame {
        crate::bus::Frame {
            id: self.id,
            ext: self.ext,
            data: self.data.clone(),
            at: self.at,
        }
    }
}

/// The format a file name asks for: `.log` is candump's, `.asc` Vector's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Candump,
    Asc,
}

impl Format {
    pub fn from_path(path: &str) -> Option<Format> {
        let p = path.to_ascii_lowercase();
        if p.ends_with(".log") {
            Some(Format::Candump)
        } else if p.ends_with(".asc") {
            Some(Format::Asc)
        } else {
            None
        }
    }
}

/// `base` is added to each time on writing (candump logs the clock: pass the Unix time the watch began, or 0.0 to keep
/// times as they are).
pub fn write(format: Format, records: &[Record], iface: &str, base: f64) -> String {
    match format {
        Format::Candump => write_candump(records, iface, base),
        Format::Asc => write_asc(records),
    }
}

pub fn read(format: Format, text: &str) -> Result<Vec<Record>, String> {
    read_max(format, text, MAX_RECORDS)
}

/// As `read`, refusing a file of more than `max` frames (the line where it passes them is named).
pub fn read_max(format: Format, text: &str, max: usize) -> Result<Vec<Record>, String> {
    match format {
        Format::Candump => read_candump_max(text, max),
        Format::Asc => read_asc_max(text, max),
    }
}

fn too_many(n: usize, max: usize) -> String {
    bad(n, &format!("more than {max} frames, too many to open"))
}

/// Reads a file of either format (by its name), refusing one over `limit` bytes.
pub fn read_file_limited(path: &str, limit: u64) -> Result<Vec<Record>, String> {
    let format = Format::from_path(path).ok_or("the file name must end in .log or .asc")?;
    let f = std::fs::File::open(path).map_err(|e| format!("{path}: {e}"))?;
    let too_big = || {
        format!(
            "{path}: over {} MiB, too large to open",
            limit / 1024 / 1024
        )
    };
    if f.metadata().map_err(|e| format!("{path}: {e}"))?.len() > limit {
        return Err(too_big());
    }
    let mut text = String::new();
    f.take(limit + 1)
        .read_to_string(&mut text)
        .map_err(|e| format!("{path}: {e}"))?;
    if text.len() as u64 > limit {
        return Err(too_big());
    }
    read(format, &text)
}

pub fn read_file(path: &str) -> Result<Vec<Record>, String> {
    read_file_limited(path, MAX_BYTES)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02X}")).collect()
}

pub fn write_candump(records: &[Record], iface: &str, base: f64) -> String {
    let mut out = String::new();
    for r in records {
        let id = if r.ext {
            format!("{:08X}", r.id)
        } else {
            format!("{:03X}", r.id)
        };
        let body = if r.remote {
            if r.dlc > 0 {
                format!("R{}", r.dlc)
            } else {
                "R".to_string()
            }
        } else {
            hex(&r.data)
        };
        out.push_str(&format!("({:.6}) {iface} {id}#{body}\n", base + r.at));
    }
    out
}

fn bad(n: usize, why: &str) -> String {
    format!("line {n}: {why}")
}

fn bytes_of(hexs: &str) -> Option<Vec<u8>> {
    if !hexs.len().is_multiple_of(2) || hexs.len() > 16 || !hexs.is_ascii() {
        return None;
    }
    (0..hexs.len() / 2)
        .map(|i| u8::from_str_radix(&hexs[i * 2..i * 2 + 2], 16).ok())
        .collect()
}

/// candump's log format as `candump -L` writes it. Not read: CAN FD lines (`123##...`) and lines with a trailing flags
/// field, which are refused with their line number.
pub fn read_candump(text: &str) -> Result<Vec<Record>, String> {
    read_candump_max(text, MAX_RECORDS)
}

pub fn read_candump_max(text: &str, max: usize) -> Result<Vec<Record>, String> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let n = i + 1;
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let t: Vec<&str> = line.split_whitespace().collect();
        if t.len() != 3 {
            return Err(bad(n, "expected (time) interface ID#data"));
        }
        let at = t[0]
            .strip_prefix('(')
            .and_then(|s| s.strip_suffix(')'))
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v >= 0.0)
            .ok_or_else(|| bad(n, "the time is not (seconds)"))?;
        let (idt, body) = t[2]
            .split_once('#')
            .ok_or_else(|| bad(n, "no # between the ID and the data"))?;
        let ext = match idt.len() {
            3 => false,
            8 => true,
            _ => return Err(bad(n, "an ID is 3 hex digits, or 8 for an extended one")),
        };
        let id = u32::from_str_radix(idt, 16).map_err(|_| bad(n, "the ID is not hex"))?;
        if (!ext && id > 0x7FF) || (ext && id > 0x1FFF_FFFF) {
            return Err(bad(n, "the ID is out of range"));
        }
        let (remote, dlc, data) = if let Some(r) = body.strip_prefix('R') {
            let dlc = if r.is_empty() {
                0
            } else {
                r.parse::<u8>()
                    .ok()
                    .filter(|d| *d <= 8)
                    .ok_or_else(|| bad(n, "the remote frame's length is not 0 to 8"))?
            };
            (true, dlc, Vec::new())
        } else {
            let d = bytes_of(body).ok_or_else(|| bad(n, "the data is not up to 8 hex bytes"))?;
            (false, d.len() as u8, d)
        };
        if out.len() >= max {
            return Err(too_many(n, max));
        }
        out.push(Record {
            at,
            id,
            ext,
            remote,
            dlc,
            data,
        });
    }
    Ok(out)
}

/// ASC's times are seconds from the start of the watch; the header's date is the Unix epoch's (a start time is not kept,
/// so another tool shows the capture as starting then).
pub fn write_asc(records: &[Record]) -> String {
    let mut out = String::from(
        "date Thu Jan  1 12:00:00 am 1970\nbase hex  timestamps absolute\nno internal events logged\n",
    );
    for r in records {
        let id = format!("{:X}{}", r.id, if r.ext { "x" } else { "" });
        let tail = if r.remote {
            format!("r {}", r.dlc)
        } else {
            format!(
                "d {} {}",
                r.data.len(),
                r.data
                    .iter()
                    .map(|b| format!("{b:02X}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            )
        };
        out.push_str(&format!("{:11.6} 1  {id:<15} Rx   {tail}\n", r.at));
    }
    out
}

pub fn read_asc(text: &str) -> Result<Vec<Record>, String> {
    read_asc_max(text, MAX_RECORDS)
}

pub fn read_asc_max(text: &str, max: usize) -> Result<Vec<Record>, String> {
    let mut out = Vec::new();
    let mut hex_ids = true;
    for (i, line) in text.lines().enumerate() {
        let n = i + 1;
        let line = line.trim();
        if line.is_empty() || line.starts_with("//") {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("base ") {
            hex_ids = lower.split_whitespace().nth(1) != Some("dec");
            continue;
        }
        if lower.starts_with("date ")
            || lower.starts_with("no internal")
            || lower.starts_with("internal events")
            || lower.starts_with("begin ")
            || lower.starts_with("end ")
        {
            continue;
        }
        // events that are not frames
        if lower.contains("errorframe") || lower.contains("statistic") || lower.contains("status") {
            continue;
        }
        let t: Vec<&str> = line.split_whitespace().collect();
        if t.len() < 5 {
            return Err(bad(n, "expected time channel ID direction d/r ..."));
        }
        let at = t[0]
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v >= 0.0)
            .ok_or_else(|| bad(n, "the time is not seconds"))?;
        if t[1].parse::<u32>().is_err() {
            return Err(bad(n, "the channel is not a number"));
        }
        let (idt, ext) = match t[2].strip_suffix(['x', 'X']) {
            Some(s) => (s, true),
            None => (t[2], false),
        };
        let id = if hex_ids {
            u32::from_str_radix(idt, 16)
        } else {
            idt.parse::<u32>()
        }
        .map_err(|_| bad(n, "the ID does not read"))?;
        if (!ext && id > 0x7FF) || (ext && id > 0x1FFF_FFFF) {
            return Err(bad(n, "the ID is out of range"));
        }
        if !matches!(t[3], "Rx" | "Tx" | "RX" | "TX") {
            return Err(bad(n, "the direction is not Rx or Tx"));
        }
        if out.len() >= max {
            return Err(too_many(n, max));
        }
        match t[4] {
            "r" | "R" => {
                let dlc = match t.get(5) {
                    None => 0,
                    Some(d) => d
                        .parse::<u8>()
                        .ok()
                        .filter(|d| *d <= 8)
                        .ok_or_else(|| bad(n, "the remote frame's length is not 0 to 8"))?,
                };
                out.push(Record {
                    at,
                    id,
                    ext,
                    remote: true,
                    dlc,
                    data: Vec::new(),
                });
            }
            "d" | "D" => {
                let len = t
                    .get(5)
                    .and_then(|d| d.parse::<usize>().ok())
                    .filter(|d| *d <= 8)
                    .ok_or_else(|| bad(n, "the length is not 0 to 8"))?;
                let bytes = &t[6..];
                if bytes.len() < len {
                    return Err(bad(n, "fewer data bytes than the length says"));
                }
                let data: Option<Vec<u8>> = bytes[..len]
                    .iter()
                    .map(|b| {
                        if b.len() == 2 {
                            u8::from_str_radix(b, 16).ok()
                        } else {
                            None
                        }
                    })
                    .collect();
                out.push(Record {
                    at,
                    id,
                    ext,
                    remote: false,
                    dlc: len as u8,
                    data: data.ok_or_else(|| bad(n, "a data byte is not 2 hex digits"))?,
                });
            }
            _ => return Err(bad(n, "expected d or r")),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<Record> {
        vec![
            Record {
                at: 0.0,
                id: 0x123,
                ext: false,
                remote: false,
                dlc: 4,
                data: vec![0xDE, 0xAD, 0xBE, 0xEF],
            },
            Record {
                at: 0.012345,
                id: 0x18DA_F110,
                ext: true,
                remote: false,
                dlc: 2,
                data: vec![0x03, 0x41],
            },
            Record {
                at: 1.5,
                id: 0x7FF,
                ext: false,
                remote: true,
                dlc: 3,
                data: vec![],
            },
            Record {
                at: 2.000001,
                id: 0x1,
                ext: true,
                remote: false,
                dlc: 0,
                data: vec![],
            },
        ]
    }

    #[test]
    fn candump_round_trips() {
        let t = write_candump(&sample(), "can0", 0.0);
        assert!(t.starts_with("(0.000000) can0 123#DEADBEEF\n"));
        assert!(t.contains("18DAF110#0341"));
        assert!(t.contains("7FF#R3"));
        assert_eq!(read_candump(&t).unwrap(), sample());
    }

    #[test]
    fn asc_round_trips() {
        let t = write_asc(&sample());
        assert!(t.contains("base hex"));
        assert!(t.contains("Rx   d 4 DE AD BE EF"));
        assert!(t.contains("18DAF110x"));
        assert_eq!(read_asc(&t).unwrap(), sample());
    }

    #[test]
    fn asc_reads_a_tools_own_lines() {
        let t = "date Mon Jan 1 10:00:00 am 2024\nbase hex  timestamps absolute\nno internal events logged\n// c\n   0.5 1 ErrorFrame\n   1.250000 2  1A0             Tx   d 2 01 02\n";
        let r = read_asc(t).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(
            (r[0].id, r[0].at, r[0].data.clone()),
            (0x1A0, 1.25, vec![1, 2])
        );
    }

    #[test]
    fn malformed_lines_are_refused_with_the_line_number() {
        let e = read_candump("(1.0) can0 123#00\n\n(2.0) can0 12#00\n").unwrap_err();
        assert!(e.starts_with("line 3:"), "{e}");
        assert!(read_candump("(1.0) can0 123#0\n").is_err());
        assert!(read_candump("(1.0) can0 123#000102030405060708\n").is_err());
        assert!(read_candump("(x) can0 123#00\n").is_err());
        assert!(read_candump("(1.0) can0 800#00\n").is_err());
        let e = read_asc("base hex\n   1.0 1  123  Rx   d 3 01 02\n").unwrap_err();
        assert!(e.starts_with("line 2:"), "{e}");
        assert!(read_asc("   1.0 1  123  Rx   q 0\n").is_err());
        assert!(read_asc("   1.0 1  123  Rx   d 2 0G 02\n").is_err());
    }

    #[test]
    fn more_frames_than_the_limit_are_refused_with_the_line() {
        let c = "(1.0) can0 123#00\n".repeat(5);
        let e = read_max(Format::Candump, &c, 4).unwrap_err();
        assert!(e.starts_with("line 5:") && e.contains("more than 4"), "{e}");
        assert_eq!(read_max(Format::Candump, &c, 5).unwrap().len(), 5);
        let a = format!("base hex\n{}", "   1.0 1  123  Rx   d 1 00\n".repeat(3));
        let e = read_max(Format::Asc, &a, 2).unwrap_err();
        assert!(e.starts_with("line 4:"), "{e}");
        assert_eq!(read_max(Format::Asc, &a, 3).unwrap().len(), 3);
    }

    #[test]
    fn candump_fd_and_flag_lines_are_refused() {
        assert!(read_candump("(1.0) can0 123##1DEADBEEF\n").is_err());
        assert!(read_candump("(1.0) can0 123#00 B\n").is_err());
    }

    #[test]
    fn format_follows_the_extension() {
        assert_eq!(Format::from_path("a.LOG"), Some(Format::Candump));
        assert_eq!(Format::from_path("a.asc"), Some(Format::Asc));
        assert_eq!(Format::from_path("a.txt"), None);
    }

    #[test]
    fn files_are_read_and_a_big_one_refused() {
        let dir = crate::TestDir::new("canlog");
        let p = dir.path().join("a.log");
        std::fs::write(&p, write_candump(&sample(), "can0", 0.0)).unwrap();
        let ps = p.to_str().unwrap();
        assert_eq!(read_file(ps).unwrap(), sample());
        let e = read_file_limited(ps, 10).unwrap_err();
        assert!(e.contains("too large"), "{e}");
        assert!(read_file(dir.path().join("a.txt").to_str().unwrap()).is_err());
    }
}
