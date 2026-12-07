//! `icarus find` and `icarus find-maps` (ICA-149): looking into an image that has no definition. Read only: nothing here
//! writes an image, and the one file it can write is a new XDF of the candidates, never over another file.

use icarus_core::hunt::{self, Candidate, Search};

const FIND_USAGE: &str = "usage: icarus find IMAGE.bin VALUES... [--cell u8|u16|u32] [--be|--le] [--tolerance N]\n       icarus find IMAGE.bin --copies OFFSET:LENGTH";
const MAPS_USAGE: &str =
    "usage: icarus find-maps IMAGE.bin [--vs TUNED.bin] [--xdf OUT.xdf [--force]]";

fn number(s: &str) -> Result<i64, String> {
    let (neg, t) = match s.strip_prefix('-') {
        Some(t) => (true, t),
        None => (false, s),
    };
    let n = match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        Some(h) => i64::from_str_radix(h, 16),
        None => t.parse::<i64>(),
    }
    .map_err(|_| format!("\"{s}\" is not a number (decimal, or hex as 0x1F)"))?;
    Ok(if neg { -n } else { n })
}

fn offset(s: &str) -> Result<usize, String> {
    usize::try_from(number(s)?).map_err(|_| format!("\"{s}\" is not an offset"))
}

fn image(path: &str) -> Result<Vec<u8>, String> {
    let m = std::fs::metadata(path).map_err(|e| format!("{path}: {e}"))?;
    if !m.is_file() || m.len() > 64 << 20 {
        return Err(format!(
            "{path}: not a regular file of at most 64 MiB (an ECU image)"
        ));
    }
    std::fs::read(path).map_err(|e| format!("{path}: {e}"))
}

/// The lines `icarus find` prints.
pub fn find_lines(a: &[String]) -> Result<Vec<String>, String> {
    let args = super::parse_args(a, &["cell", "tolerance", "copies"])?;
    let Some((path, values)) = args.pos.split_first() else {
        return Err(FIND_USAGE.into());
    };
    let img = image(path)?;
    if let Some(spec) = args.opt("copies") {
        if !values.is_empty() {
            return Err(FIND_USAGE.into());
        }
        let (at, len) = spec.split_once(':').ok_or(FIND_USAGE)?;
        let (at, len) = (offset(at)?, offset(len)?);
        if len < 4 || at.checked_add(len).is_none_or(|e| e > img.len()) {
            return Err(format!(
                "{spec}: a block of at least 4 bytes inside the image (0x{:X} bytes) is needed",
                img.len()
            ));
        }
        let found = hunt::copies(&img, at..at + len);
        let mut out = vec![format!(
            "{} cop{} of the {len} bytes at 0x{at:X}",
            found.len(),
            if found.len() == 1 { "y" } else { "ies" }
        )];
        out.extend(found.iter().map(|o| format!("  0x{o:X}")));
        if found.len() == hunt::MAX_COPIES {
            out.push(format!("  (stopped at {})", hunt::MAX_COPIES));
        }
        return Ok(out);
    }
    if values.is_empty() {
        return Err(FIND_USAGE.into());
    }
    let bits = match args.opt("cell").unwrap_or("u8") {
        "u8" => 8,
        "u16" => 16,
        "u32" => 32,
        other => return Err(format!("--cell {other}: u8, u16 or u32")),
    };
    let tolerance = args.opt("tolerance").map(number).transpose()?.unwrap_or(0);
    let tolerance = u64::try_from(tolerance).map_err(|_| "--tolerance is not negative")?;
    let values: Vec<i64> = values.iter().map(|v| number(v)).collect::<Result<_, _>>()?;
    let (be, le) = (args.opt("be").is_some(), args.opt("le").is_some());
    if be && le {
        return Err("--be and --le together: pick one byte order".into());
    }
    // one byte per cell has no order; two or four search both unless one is asked for
    let orders: Vec<bool> = match (bits, be, le) {
        (8, _, _) => vec![false],
        (_, true, _) => vec![false],
        (_, _, true) => vec![true],
        _ => vec![false, true],
    };
    let mut out = Vec::new();
    for le in orders {
        let found = hunt::find(
            &img,
            &Search {
                values: values.clone(),
                bits,
                le,
                tolerance,
            },
        )
        .map_err(|e| format!("--cell u{bits}: {e}"))?;
        let order = match (bits, le) {
            (8, _) => "",
            (_, true) => ", little-endian",
            _ => ", big-endian",
        };
        out.push(format!(
            "{} match{} ({} value(s) as u{bits}{order}, tolerance {tolerance})",
            found.len(),
            if found.len() == 1 { "" } else { "es" },
            values.len()
        ));
        out.extend(found.iter().map(|o| format!("  0x{o:X}")));
    }
    Ok(out)
}

pub fn cmd_find(a: &[String]) -> Result<(), String> {
    for l in find_lines(a)? {
        println!("{l}");
    }
    Ok(())
}

fn candidate_line(c: &Candidate) -> String {
    let axis = |a: hunt::AxisAt| format!("0x{:X} (x{})", a.offset, a.count);
    format!(
        "  {}  columns {}{}",
        c.name(),
        axis(c.x),
        c.y.map_or(String::new(), |y| format!(", rows {}", axis(y)))
    )
}

/// `icarus find-maps IMAGE.bin [--vs TUNED.bin] [--xdf OUT.xdf [--force]]`.
pub fn cmd_find_maps(a: &[String]) -> Result<(), String> {
    let args = super::parse_args(a, &["vs", "xdf"])?;
    let [path] = args.pos.as_slice() else {
        return Err(MAPS_USAGE.into());
    };
    let img = image(path)?;
    let maps: Vec<Candidate> = match args.opt("vs") {
        None => {
            let h = hunt::Hunt::default();
            let maps = hunt::find_maps_with(&img, &h);
            if h.truncated() {
                eprintln!("note: the search stopped at its work limit; the list may be missing candidates");
            }
            println!(
                "{} candidate map(s) in {path} (guesses from the data: rising breakpoints, then smooth cells; nothing is edited)",
                maps.len()
            );
            maps
        }
        Some(tuned) => {
            let t = image(tuned)?;
            if t.len() != img.len() {
                eprintln!(
                    "note: the images are 0x{:X} and 0x{:X} bytes; the shorter length is compared",
                    img.len(),
                    t.len()
                );
            }
            let p = hunt::propose(&img, &t, 8);
            if p.truncated {
                eprintln!("note: the search or the list of changed runs was cut short at its limit; the lists may be missing some");
            }
            println!(
                "{} candidate map(s) changed between {path} and {tuned}, and {} changed run(s) in none",
                p.maps.len(),
                p.runs.len()
            );
            for r in &p.runs {
                println!("  run 0x{:X}..0x{:X} ({} byte(s))", r.start, r.end, r.len());
            }
            p.maps
        }
    };
    for c in &maps {
        println!("{}", candidate_line(c));
    }
    if let Some(out) = args.opt("xdf") {
        if maps.is_empty() {
            return Err("nothing to save: no candidates".into());
        }
        let def = hunt::to_definition("Candidate maps", &maps, img.len());
        icarus_core::xdf::save(
            &def,
            &[],
            std::path::Path::new(out),
            args.opt("force").is_some(),
        )?;
        println!(
            "Wrote {out}: {} candidate(s) as a TunerPro definition to check (never edited until you do).",
            maps.len()
        );
    }
    Ok(())
}
