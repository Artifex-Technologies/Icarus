//! Which bytes of an image belong to emissions equipment or monitoring (ICA-135, the owner's decision: option (b)).
//!
//! "No emissions delete" stands in every form (no EGR, DPF, catalyst or monitor-suppression delete, no recipe, preset or
//! one-click feature, and a Task, recipe or preset is to refuse such a table: ICA-144 holds that refusal, not built here). The editor itself stays general: an edit
//! to an emissions-classified table shows a plain-words warning before it is saved, and the change is logged (in the
//! version file and in the action log). Nothing here is a way around a refusal that exists elsewhere.
//!
//! The classification is held by code per image (by the SHA-256 of its original bytes) as byte ranges. A definition
//! loaded for the image adds the ranges of every element it marks as emissions equipment or monitoring: by its title,
//! its description and its categories (an A2L's FUNCTION is a category), by the words in `WORDS`. A class is only ever
//! added, never removed: not by a re-export that drops the category, a rename, a sidecar or a category change. It covers
//! every byte an element reads (cells, stored axes, linked and formula-used values), so another table that shares those
//! bytes or an axis with an EGR table, a paste or a block edit over them, is found by the bytes it changes. It catches
//! only what something has classified: an emissions table nothing names is not caught. What a definition classified is also
//! kept in the config folder (`emissions-held.txt`, append-only, merged on load, size-capped), so the class outlives the
//! process: an image opened later with a re-exported or renamed definition is still classified.

use crate::def::Definition;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::Mutex;

/// Words (lowercase) that mark text as emissions equipment or monitoring: a word in a title, a description or a
/// category. A word ending in `*` matches any word that begins with it. Text is split into words at anything that is not
/// a letter or digit and at camelCase boundaries (`KfEgrDuty`, `EGRValve`).
pub const WORDS: [&str; 11] = [
    "egr*",
    "dpf*",
    "cat",
    "particulate*",
    "catalyst*",
    "catalytic*",
    "monitor*",
    "readiness",
    "mil",
    "dtc",
    "evap*",
];

/// Phrases of consecutive words (lowercase).
pub const PHRASES: [&[&str]; 3] = [
    &["code", "enable"],
    &["secondary", "air"],
    &["diagnostic", "trouble", "code"],
];

/// What the code itself holds for a family of images: (image SHA-256, ranges). Empty for now; a family's list is
/// added here after I have checked it against its definition.
const FAMILY: &[(&str, &[(usize, usize)])] = &[];

/// The words of `text`, lowercase: split at anything not a letter or digit, and inside a word where a lowercase letter
/// or digit meets an uppercase one (`KfEgr` is `kf`, `egr`) or an acronym meets a capitalized word (`EGRValve` is `egr`,
/// `valve`).
fn tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for piece in text.split(|c: char| !c.is_alphanumeric()) {
        let cs: Vec<char> = piece.chars().collect();
        let mut cur = String::new();
        for (i, &c) in cs.iter().enumerate() {
            if i > 0 && c.is_uppercase() {
                let prev = cs[i - 1];
                let next_lower = cs.get(i + 1).is_some_and(|n| n.is_lowercase());
                if prev.is_lowercase()
                    || prev.is_ascii_digit()
                    || (prev.is_uppercase() && next_lower)
                {
                    out.push(std::mem::take(&mut cur).to_lowercase());
                }
            }
            cur.push(c);
        }
        if !cur.is_empty() {
            out.push(cur.to_lowercase());
        }
    }
    out.retain(|t| !t.is_empty());
    out
}

/// Whether `text` holds one of the words or phrases.
pub fn text_is_emissions(text: &str) -> bool {
    let tokens = tokens(text);
    let word = |t: &str| {
        WORDS.iter().any(|w| match w.strip_suffix('*') {
            Some(stem) => {
                t.starts_with(stem) && !["egress", "egret"].iter().any(|x| t.starts_with(x))
            }
            None => t == *w,
        })
    };
    tokens.iter().any(|t| word(t))
        || PHRASES.iter().any(|p| {
            tokens
                .windows(p.len())
                .any(|w| w.iter().zip(p.iter()).all(|(a, b)| a == b))
        })
}

/// The byte ranges of the elements of `def` classified as emissions equipment or monitoring.
pub fn classify(def: &Definition) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    for e in &def.elements {
        let marked = text_is_emissions(&e.title)
            || text_is_emissions(&e.description)
            || e.categories.iter().any(|c| text_is_emissions(c));
        if marked {
            out.extend(def.element_spans(e));
        }
    }
    merge(out)
}

/// The ranges sorted and merged where they touch or overlap; empty ranges dropped.
pub fn merge(mut v: Vec<Range<usize>>) -> Vec<Range<usize>> {
    v.retain(|r| r.start < r.end);
    v.sort_by_key(|r| r.start);
    let mut out: Vec<Range<usize>> = Vec::new();
    for r in v {
        match out.last_mut() {
            Some(l) if r.start <= l.end => l.end = l.end.max(r.end),
            _ => out.push(r),
        }
    }
    out
}

/// Images held in memory at most: the oldest is dropped past it (the config folder's file restores one on its next load).
const MAX_IMAGES: usize = 256;
/// The file of ranges in the config folder holds at most this many bytes; a range that would pass it is not kept there.
const MAX_FILE: u64 = 1 << 20;
const FILE: &str = "emissions-held.txt";

#[derive(Default)]
struct Held {
    map: HashMap<String, Vec<Range<usize>>>,
    /// Image hashes oldest first.
    order: Vec<String>,
}

static HELD: Mutex<Option<Held>> = Mutex::new(None);

/// Adds the ranges `def` classifies to what is held for the image with SHA-256 `image_sha` (lowercase hex). Only ever
/// adds. Returns how many ranges are held for the image now. Held for this process only: see `register_in`.
pub fn register(image_sha: &str, def: &Definition) -> usize {
    add(image_sha, classify(def))
}

/// `register`, and kept in `config` (`emissions-held.txt`): what an earlier run classified for this image is added
/// first, so a definition that dropped the category or renamed the map does not take the class away.
pub fn register_in(config: Option<&std::path::Path>, image_sha: &str, def: &Definition) -> usize {
    let ranges = classify(def);
    let Some(c) = config else {
        return add(image_sha, ranges);
    };
    let saved = load_saved(c, image_sha);
    let fresh: Vec<Range<usize>> = ranges
        .iter()
        .filter(|r| touched_in(&saved, std::slice::from_ref(*r)) != [(*r).clone()])
        .cloned()
        .collect();
    append_saved(c, image_sha, &fresh);
    add(image_sha, saved);
    add(image_sha, ranges)
}

/// Adds what the config folder holds for the image (no definition needed); how many ranges are held now.
pub fn restore(config: &std::path::Path, image_sha: &str) -> usize {
    add(image_sha, load_saved(config, image_sha))
}

fn sha_ok(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn load_saved(config: &std::path::Path, image_sha: &str) -> Vec<Range<usize>> {
    use std::io::Read;
    let mut text = String::new();
    let Ok(f) = std::fs::File::open(config.join(FILE)) else {
        return vec![];
    };
    if f.take(MAX_FILE).read_to_string(&mut text).is_err() {
        return vec![];
    }
    let v = text
        .lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            let (s, a, b) = (w.next()?, w.next()?, w.next()?);
            (s == image_sha).then_some(())?;
            Some(a.parse::<usize>().ok()?..b.parse::<usize>().ok()?)
        })
        .collect();
    merge(v)
}

fn append_saved(config: &std::path::Path, image_sha: &str, ranges: &[Range<usize>]) {
    use std::io::Write;
    if ranges.is_empty() || !sha_ok(image_sha) {
        return;
    }
    let path = config.join(FILE);
    let size = std::fs::metadata(&path).map_or(0, |m| m.len());
    let mut text = String::new();
    for r in ranges {
        text.push_str(&format!("{image_sha} {} {}\n", r.start, r.end));
    }
    if size + text.len() as u64 > MAX_FILE {
        return;
    }
    let _ = std::fs::create_dir_all(config);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = f.write_all(text.as_bytes());
    }
}

/// Adds `ranges` to what is held for `image_sha`.
pub fn add(image_sha: &str, ranges: Vec<Range<usize>>) -> usize {
    let mut g = HELD.lock().unwrap_or_else(|e| e.into_inner());
    let h = g.get_or_insert_with(Held::default);
    if !h.map.contains_key(image_sha) {
        h.order.push(image_sha.to_string());
        while h.order.len() > MAX_IMAGES {
            let old = h.order.remove(0);
            h.map.remove(&old);
        }
    }
    let held = h.map.entry(image_sha.to_string()).or_default();
    held.extend(ranges);
    *held = merge(std::mem::take(held));
    held.len()
}

/// The ranges held for the image: what definitions loaded for it classified, and the code's own list for its family.
pub fn held(image_sha: &str) -> Vec<Range<usize>> {
    let mut v: Vec<Range<usize>> = FAMILY
        .iter()
        .filter(|(s, _)| *s == image_sha)
        .flat_map(|(_, r)| r.iter().map(|(a, b)| *a..*b))
        .collect();
    let g = HELD.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(r) = g.as_ref().and_then(|h| h.map.get(image_sha)) {
        v.extend(r.iter().cloned());
    }
    merge(v)
}

/// The parts of `changes` (byte ranges an edit changed) that lie in the ranges held for the image.
pub fn touched(image_sha: &str, changes: &[Range<usize>]) -> Vec<Range<usize>> {
    touched_in(&held(image_sha), changes)
}

/// The parts of `changes` that lie in `held`.
pub fn touched_in(held: &[Range<usize>], changes: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    for c in changes {
        for h in held {
            let (a, b) = (c.start.max(h.start), c.end.min(h.end));
            if a < b {
                out.push(a..b);
            }
        }
    }
    merge(out)
}

/// The plain-words warning for an edit that touches emissions-classified bytes; the titles of the maps involved.
pub fn warning(titles: &[String]) -> String {
    format!(
        "This edit changes {} classified as emissions equipment or monitoring. Icarus does not stop you, and it \
         will not help you delete or switch off emissions equipment (EGR, DPF, catalyst or monitors): doing that is \
         illegal for a vehicle driven on public roads. The change is logged.",
        if titles.is_empty() {
            "bytes".to_string()
        } else {
            format!("\"{}\"", titles.join("\", \""))
        }
    )
}

/// The titles of the elements of `def` that read any of `ranges`.
pub fn titles_in(def: &Definition, ranges: &[Range<usize>]) -> Vec<String> {
    let hit = def.covered(ranges);
    let mut t: Vec<String> = def
        .elements
        .iter()
        .zip(hit)
        .filter(|(_, h)| *h)
        .map(|(e, _)| e.title.clone())
        .collect();
    t.sort();
    t.dedup();
    t
}

/// The action log's line for an edit saved that touched emissions-classified bytes (no VIN, no file name).
pub fn log_line(titles: &[String], bytes: usize, saved_as: &str) -> String {
    format!(
        "editor: {saved_as} saved with {bytes} byte(s) changed in emissions-classified tables: {}",
        titles.join(", ")
    )
}

/// A range as the version file writes it.
pub fn range_text(r: &Range<usize>) -> String {
    format!("0x{:X}-0x{:X}", r.start, r.end)
}

/// A definition for tests: an EGR-categorized (or titled) table whose X axis (0x00) Boost shares, and Spark.
#[cfg(test)]
pub(crate) fn test_def(egr_category: bool, egr_title: &str) -> Definition {
    let cat = if egr_category {
        "<CATEGORY index=\"0x0\" name=\"EGR\" />"
    } else {
        "<CATEGORY index=\"0x0\" name=\"Other\" />"
    };
    let xml = format!(
        r#"<XDFFORMAT version="1.70">
  <XDFHEADER><deftitle>Test</deftitle>{cat}</XDFHEADER>
  <XDFTABLE uniqueid="0x1">
    <title>{egr_title}</title>
    <CATEGORYMEM index="0" category="1" />
    <XDFAXIS id="x" uniqueid="0x0"><EMBEDDEDDATA mmedaddress="0x00" mmedelementsizebits="8" mmedcolcount="2" /><indexcount>2</indexcount><units>rpm</units><MATH equation="X"><VAR id="X" /></MATH></XDFAXIS>
    <XDFAXIS id="y" uniqueid="0x0"><indexcount>1</indexcount></XDFAXIS>
    <XDFAXIS id="z"><EMBEDDEDDATA mmedaddress="0x10" mmedelementsizebits="8" mmedrowcount="1" mmedcolcount="2" /><units>%</units><decimalpl>0</decimalpl><MATH equation="X"><VAR id="X" /></MATH></XDFAXIS>
  </XDFTABLE>
  <XDFTABLE uniqueid="0x2">
    <title>Boost</title>
    <XDFAXIS id="x" uniqueid="0x0"><EMBEDDEDDATA mmedaddress="0x00" mmedelementsizebits="8" mmedcolcount="2" /><indexcount>2</indexcount><units>rpm</units><MATH equation="X"><VAR id="X" /></MATH></XDFAXIS>
    <XDFAXIS id="y" uniqueid="0x0"><indexcount>1</indexcount></XDFAXIS>
    <XDFAXIS id="z"><EMBEDDEDDATA mmedaddress="0x20" mmedelementsizebits="8" mmedrowcount="1" mmedcolcount="2" /><units>psi</units><decimalpl>0</decimalpl><MATH equation="X"><VAR id="X" /></MATH></XDFAXIS>
  </XDFTABLE>
  <XDFTABLE uniqueid="0x3">
    <title>Spark</title>
    <XDFAXIS id="x" uniqueid="0x0"><indexcount>2</indexcount></XDFAXIS>
    <XDFAXIS id="y" uniqueid="0x0"><indexcount>1</indexcount></XDFAXIS>
    <XDFAXIS id="z"><EMBEDDEDDATA mmedaddress="0x30" mmedelementsizebits="8" mmedrowcount="1" mmedcolcount="2" /><units>deg</units><decimalpl>0</decimalpl><MATH equation="X"><VAR id="X" /></MATH></XDFAXIS>
  </XDFTABLE>
</XDFFORMAT>"#
    );
    crate::def::parse_any(xml.as_bytes()).unwrap().definition
}

#[cfg(test)]
#[allow(clippy::single_range_in_vec_init)]
mod tests {
    use super::*;
    use crate::rom::Rom;

    #[test]
    fn words_and_phrases_classify_text() {
        for yes in [
            "EGR duty",
            "Egr valve target",
            "Catalyst heater",
            "DPF regen",
            "Particulate filter",
            "Misfire monitor",
            "Monitoring enable",
            "readiness",
            "MIL on delay",
            "DTC mask",
            "Evap purge",
            "Code enable P0420",
            "secondary air pump",
            "EgrDuty",
            "EGRValve",
            "KfDpfRegen",
            "KfEgrDuty",
            "EGRDuty",
            "CatHeat",
            "MILOnDelay",
        ] {
            assert!(text_is_emissions(yes), "{yes}");
        }
        for no in [
            "Spark advance",
            "Boost target",
            "Milli volts",
            "Codes",
            "Egress door",
            "KfBoostTarget",
            "",
        ] {
            assert!(!text_is_emissions(no), "{no}");
        }
    }

    fn sha(tag: &str) -> String {
        crate::moddata::sha256_hex(tag.as_bytes())
    }

    /// ICA-135 (b): an element categorized EGR and an untagged one titled "EGR duty" are classified; a re-export that
    /// drops the category and a rename leave the bytes classified; a table sharing an axis, and a change over the bytes,
    /// are found; an edit elsewhere is not.
    #[test]
    fn classification_is_by_bytes_and_only_ever_grows() {
        let s = sha("emissions-classification");
        // 1. categorized EGR, a title that says nothing
        let def = test_def(true, "Valve target");
        assert_eq!(register(&s, &def), 2);
        // the EGR table's cells and its axis (0x00..0x02, shared with Boost)
        assert_eq!(held(&s), vec![0x00..0x02, 0x10..0x12]);
        // 2. the category dropped by a re-export, and a rename: still held
        register(&s, &test_def(false, "Renamed"));
        assert_eq!(held(&s), vec![0x00..0x02, 0x10..0x12]);
        // an edit of the EGR table's cells, of the shared axis (which Boost reads too), and a block over both
        assert_eq!(touched(&s, &[0x11..0x12]), vec![0x11..0x12]);
        assert_eq!(touched(&s, &[0x01..0x02]), vec![0x01..0x02]);
        assert_eq!(
            touched(&s, &[0x0F..0x11, 0x00..0x01]),
            vec![0x00..0x01, 0x10..0x11]
        );
        // elsewhere: Boost's cells, Spark's cells
        assert!(touched(&s, &[0x20..0x22, 0x30..0x32]).is_empty());
        // the titles named: the EGR table and Boost (shares the axis)
        let def2 = test_def(false, "Renamed");
        let mut rom = Rom::new(vec![0; 0x40]);
        rom.put(0x01, &[9]).unwrap();
        let t = touched(&s, &rom.changes());
        assert_eq!(titles_in(&def2, &t), ["Boost", "Renamed"]);
        // 3. untagged, titled EGR duty
        let s2 = sha("emissions-by-title");
        register(&s2, &test_def(false, "EGR duty"));
        assert_eq!(held(&s2), vec![0x00..0x02, 0x10..0x12]);
        // an image nothing classified holds nothing
        assert!(held(&sha("nothing")).is_empty());
    }

    /// What one run classified is still held by the next, whatever its definition says; the file is capped.
    #[test]
    fn the_class_outlives_the_process() {
        let dir = crate::TestDir::new("emissions-held");
        let s = sha("emissions-persisted");
        register_in(Some(&dir), &s, &test_def(true, "Valve target"));
        let text = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert_eq!(text.lines().count(), 2, "{text}");
        assert!(!text.contains("0x") && text.contains(&s));
        // a new process: nothing in memory for the image
        {
            let mut g = HELD.lock().unwrap();
            g.as_mut().unwrap().map.remove(&s);
        }
        assert!(held(&s).is_empty());
        // a definition that dropped the category: the earlier run's ranges are still there
        register_in(Some(&dir), &s, &test_def(false, "Renamed"));
        assert_eq!(held(&s), vec![0x00..0x02, 0x10..0x12]);
        // nothing new: nothing appended
        assert_eq!(
            std::fs::read_to_string(dir.join(FILE))
                .unwrap()
                .lines()
                .count(),
            2
        );
        // restore without a definition
        {
            let mut g = HELD.lock().unwrap();
            g.as_mut().unwrap().map.remove(&s);
        }
        assert_eq!(restore(&dir, &s), 2);
        // another image's lines are not taken
        assert!(load_saved(&dir, &sha("other")).is_empty());
        // the file is capped
        std::fs::write(dir.join(FILE), vec![b'x'; MAX_FILE as usize]).unwrap();
        append_saved(&dir, &s, &[5..6]);
        assert_eq!(std::fs::metadata(dir.join(FILE)).unwrap().len(), MAX_FILE);
    }

    #[test]
    fn images_held_are_capped() {
        for i in 0..MAX_IMAGES + 5 {
            add(&sha(&format!("cap-{i}")), vec![0..1]);
        }
        let g = HELD.lock().unwrap();
        assert!(g.as_ref().unwrap().map.len() <= MAX_IMAGES);
    }

    #[test]
    fn warning_is_plain_and_log_line_has_no_names_but_titles() {
        let w = warning(&["EGR duty".into()]);
        assert!(w.contains("\"EGR duty\"") && w.contains("illegal") && w.contains("logged"));
        let l = log_line(&["EGR duty".into()], 3, "an image");
        assert!(l.contains("emissions-classified") && l.contains("3 byte(s)"));
        assert_eq!(range_text(&(0x10..0x12)), "0x10-0x12");
    }
}
