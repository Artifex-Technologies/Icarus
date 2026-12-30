//! A recording written as a binary log other programs open (ICA-293): EFI Analytics' MLVLG format, version 2, as its
//! maker's document describes it (docs/REFERENCES.md), for MegaLogViewer and the programs that read its logs. Every value
//! goes over as a 32-bit float in the unit it was recorded in, with a Time field of its own (the format's own time stamp
//! wraps every 0.66 s). The format has no empty cell, and a recording asks its slower values only now and then: a cell
//! with no reading repeats the last one, and before the first it is "not a number". Where the vehicle was (GPS position
//! and elevation) is left out unless asked for, and nothing of the recording's `#` lines goes over.

use super::Series;

const FIELD: usize = 89;
const F32: u8 = 7;

/// The columns that say where the vehicle was.
fn is_place(name: &str) -> bool {
    let n = name.to_lowercase();
    n.starts_with("gps") && !n.starts_with("gps speed")
}

/// A recording as an .mlg file, and what was left out of it.
#[derive(Debug, PartialEq)]
pub struct Made {
    pub bytes: Vec<u8>,
    /// The fields written, Time first.
    pub fields: Vec<String>,
    /// Columns with no number in the whole recording (words, raw bytes, never answered).
    pub empty: Vec<String>,
    /// Columns that say where the vehicle was, left out.
    pub place: Vec<String>,
}

/// Text in ASCII, as the format wants it, at most `most` characters: "°" is dropped, any other sign is a "?".
fn ascii(text: &str, most: usize) -> String {
    text.chars()
        .filter(|c| *c != '°')
        .map(|c| match c {
            'λ' => 'l',
            'µ' | 'μ' => 'u',
            c if c.is_ascii() && !c.is_ascii_control() => c,
            _ => '?',
        })
        .take(most)
        .collect::<String>()
        .trim()
        .to_string()
}

/// `text` in a null-terminated field of `len` bytes.
fn put(out: &mut Vec<u8>, text: &str, len: usize) {
    let mut b = text.as_bytes().to_vec();
    b.truncate(len - 1);
    b.resize(len, 0);
    out.extend(b);
}

/// "Coolant temperature [°C]" as its name and unit in the format's lengths; a name another field has already, once cut to
/// length, ends in a number.
fn named(column: &str, taken: &[String]) -> (String, String) {
    let (name, unit) = match column.rsplit_once(" [") {
        Some((n, u)) if u.ends_with(']') => (n, &u[..u.len() - 1]),
        _ => (column, ""),
    };
    let mut short = ascii(name, 33);
    let mut n = 2;
    while taken.contains(&short) {
        let tail = format!("~{n}");
        short = format!("{}{tail}", ascii(name, 33 - tail.len()));
        n += 1;
    }
    (short, ascii(unit, 9))
}

/// Writes `s` as an MLVLG version 2 log; `place` lets the GPS position and elevation through.
pub fn write(s: &Series, place: bool) -> Result<Made, String> {
    let mut made = Made {
        bytes: Vec::new(),
        fields: vec!["Time".into()],
        empty: Vec::new(),
        place: Vec::new(),
    };
    let mut fields = vec![("Time".to_string(), "s".to_string(), 3u8)];
    let mut cols = Vec::new();
    for (name, col) in s.names.iter().zip(&s.cols) {
        if !place && is_place(name) {
            made.place.push(name.clone());
        } else if col.iter().all(Option::is_none) {
            made.empty.push(name.clone());
        } else {
            let (short, unit) = named(name, &made.fields);
            made.fields.push(short.clone());
            // a position needs more than the two decimals the rest is recorded with
            fields.push((short, unit, if is_place(name) { 6 } else { 2 }));
            cols.push(col);
        }
    }
    if cols.is_empty() {
        return Err("no column of this recording has a number to export".into());
    }
    let record = u16::try_from(4 * fields.len()).map_err(|_| "too many columns for this format")?;
    let info = "Exported by Icarus. A cell with no reading repeats the last one.\0";
    let info_at = 24 + FIELD * fields.len();
    let out = &mut made.bytes;
    out.extend(b"MLVLG\0");
    out.extend(2u16.to_be_bytes());
    // when it was recorded: not said
    out.extend(0u32.to_be_bytes());
    out.extend((info_at as u32).to_be_bytes());
    out.extend(((info_at + info.len()) as u32).to_be_bytes());
    out.extend(record.to_be_bytes());
    out.extend((fields.len() as u16).to_be_bytes());
    for (name, unit, digits) in &fields {
        out.push(F32);
        put(out, name, 34);
        put(out, unit, 10);
        out.push(0);
        out.extend(1f32.to_be_bytes());
        out.extend(0f32.to_be_bytes());
        out.push(*digits);
        put(out, "", 34);
    }
    out.extend(info.as_bytes());
    let mut last = vec![f32::NAN; cols.len()];
    for (i, t) in s.t.iter().enumerate() {
        out.push(0);
        // both roll over: one byte of the record's number, two of its time in 10 microsecond steps
        out.push(i as u8);
        out.extend(((t.max(0.0) * 1e5) as u64 as u16).to_be_bytes());
        let from = out.len();
        out.extend((*t as f32).to_be_bytes());
        for (held, col) in last.iter_mut().zip(&cols) {
            if let Some(v) = col.get(i).copied().flatten() {
                *held = v as f32;
            }
            out.extend(held.to_be_bytes());
        }
        let sum = out[from..].iter().fold(0u8, |a, b| a.wrapping_add(*b));
        out.push(sum);
    }
    Ok(made)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = "# vehicle: made up for this test\n\
time_s,\"Engine speed [rpm]\",\"Coolant temperature [°C]\",\"GPS latitude [°]\",\"GPS speed [km/h]\",\"Doors\",\"A very long name of a value of a module, first [V]\",\"A very long name of a value of a module, second [V]\"\n\
0.00,800.00,,46.50,0.00,open,1.00,2.00\n\
0.70,850.25,90.00,46.51,3.60,shut,,2.50\n";

    fn be16(b: &[u8], at: usize) -> usize {
        u16::from_be_bytes([b[at], b[at + 1]]) as usize
    }
    fn be32(b: &[u8], at: usize) -> usize {
        u32::from_be_bytes(b[at..at + 4].try_into().unwrap()) as usize
    }
    fn text(b: &[u8], at: usize, len: usize) -> String {
        let f = &b[at..at + len];
        let end = f.iter().position(|c| *c == 0).expect("null terminated");
        String::from_utf8(f[..end].to_vec()).unwrap()
    }

    /// Read back by the document's offsets, not by the writer's code: the header, each field, both records with their
    /// counter, time and checksum. An empty cell repeats the last reading and is no number before the first.
    #[test]
    fn a_recording_reads_back_by_the_formats_own_offsets() {
        let s = super::super::series(LOG).unwrap();
        let made = write(&s, false).unwrap();
        let b = &made.bytes;
        assert_eq!(&b[..8], b"MLVLG\0\0\x02");
        assert_eq!(be32(b, 8), 0);
        let (info, data, record, n) = (be32(b, 12), be32(b, 16), be16(b, 20), be16(b, 22));
        assert_eq!((n, record, info), (6, 24, 24 + 89 * 6));
        assert!(text(b, info, data - info).starts_with("Exported by Icarus"));
        let fields: Vec<(String, String)> = (0..n)
            .map(|i| {
                let at = 24 + 89 * i;
                assert_eq!((b[at], b[at + 45]), (7, 0));
                assert_eq!(b[at + 46..at + 50], 1f32.to_be_bytes());
                assert_eq!(b[at + 50..at + 54], [0; 4]);
                (text(b, at + 1, 34), text(b, at + 35, 10))
            })
            .collect();
        let want = [
            ("Time", "s"),
            ("Engine speed", "rpm"),
            ("Coolant temperature", "C"),
            ("GPS speed", "km/h"),
            ("A very long name of a value of a", "V"),
            ("A very long name of a value of~2", "V"),
        ];
        assert_eq!(
            fields,
            want.map(|(n, u)| (n.to_string(), u.to_string())),
            "{fields:?}"
        );
        assert_eq!(b.len(), data + 2 * (4 + record + 1));
        let row = |r: usize| -> Vec<f32> {
            let at = data + r * (5 + record);
            assert_eq!((b[at], b[at + 1] as usize), (0, r));
            let body = &b[at + 4..at + 4 + record];
            let sum = body.iter().map(|x| *x as u32).sum::<u32>() % 256;
            assert_eq!(sum, b[at + 4 + record] as u32);
            body.chunks(4)
                .map(|c| f32::from_be_bytes(c.try_into().unwrap()))
                .collect()
        };
        let first = row(0);
        assert!(first[2].is_nan(), "no coolant reading yet");
        assert_eq!((first[1], first[4], first[5]), (800.0, 1.0, 2.0));
        assert_eq!(row(1), vec![0.7, 850.25, 90.0, 3.6, 1.0, 2.5]);
        // 0.70 s is 70,000 steps of 10 microseconds, 4,464 past the 65,536 that two bytes hold
        assert_eq!(be16(b, data + 5 + record + 2), 4464);
        assert_eq!(made.empty, vec!["Doors"]);
        assert_eq!(made.place, vec!["GPS latitude [°]"]);
        assert!(!b.windows(7).any(|w| w == b"vehicle"));
    }

    #[test]
    fn a_position_goes_over_only_when_asked() {
        let s = super::super::series(LOG).unwrap();
        let made = write(&s, true).unwrap();
        assert!(made.place.is_empty());
        assert!(made.fields.contains(&"GPS latitude".to_string()));
        let words = super::super::series("time_s,\"Doors\"\n0.00,open\n").unwrap();
        assert!(write(&words, false).is_err());
    }
}
