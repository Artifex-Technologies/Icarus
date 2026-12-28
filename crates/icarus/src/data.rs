//! Module data on the command line: `icarus import obdb`, `icarus import btlog|buslog` (a capture of another tool at
//! work), `icarus data` (offline) and `icarus obd data` (on the vehicle,
//! read-only: services 21 and 22 only, paced, never on 7DF or an answer ID, airbag modules identity only).

use super::{connect, e, parse_args, profiles, Args};
use icarus_core::moddata::{self as md, capture, obdb, units, ModuleDef, Shown, ValueDef};
use icarus_obd::link::Link;
use icarus_obd::moddata::{self, Loaded, Outcome, Pacer, Scope, State};
use icarus_obd::{
    actuator, garage, j1979, labels, naming, report, sessionread, uds, vehicles, vin,
};
use std::collections::BTreeMap;
use std::io::Write;
use std::time::{Duration, Instant};

fn today() -> String {
    report::now()[..10].to_string()
}

fn hex_id(s: &str) -> Result<u32, String> {
    u32::from_str_radix(s.trim_start_matches("0x"), 16)
        .map_err(|_| format!("{s} is not a module ID in hex"))
}

const CAPTURE_USAGE: &str =
    "usage: icarus import btlog|buslog FILE [--name SET] [--make NAME] [--transcript OUT.csv] \
                             [--keep-vin] [--dry-run] [--replace]";

/// `icarus import obdb FILE.json [--name SET] [--make NAME] [--model WORDS] [--dry-run] [--replace]`, `icarus import abrp FILE.json ...`,
/// `icarus import btlog|buslog FILE ...`
pub fn cmd_import(a: &[String]) -> Result<(), String> {
    let args = parse_args(
        a.get(1..).unwrap_or(&[]),
        &["name", "make", "model", "transcript"],
    )?;
    match a.first().map(String::as_str) {
        Some("obdb") => import_obdb(&args),
        Some("abrp") => import_abrp(&args),
        Some("btlog" | "buslog") => import_capture(&args),
        Some("ddt") => import_ddt(&args),
        _ => Err(format!(
            "usage: icarus import obdb FILE.json [--name SET] [--make NAME] [--model WORDS] [--dry-run] [--replace]\n{ABRP_USAGE}\n{CAPTURE_USAGE}"
        )),
    }
}

/// A module the source names only by its address takes the make's profile's name for it.
fn name_from_profile(imp: &mut moddata::Imported, all: &[vehicles::Profile]) {
    let Some(p) = imp
        .set
        .as_ref()
        .and_then(|s| all.iter().find(|p| p.id == s.make))
    else {
        return;
    };
    for m in imp
        .modules
        .iter_mut()
        .filter(|m| m.module.kind.is_empty() && m.module.ext.is_none())
    {
        if let Some(a) = p
            .modules
            .iter()
            .find(|a| a.tx == m.module.tx && a.ext.is_none())
        {
            m.module.name = a.name.clone();
        }
    }
}

fn import_obdb(args: &Args) -> Result<(), String> {
    let [path] = args.pos.as_slice() else {
        return Err("usage: icarus import obdb FILE.json [--name SET] [--make NAME] [--model WORDS] [--dry-run] [--replace]".into());
    };
    let text = std::fs::read_to_string(path).map_err(|x| format!("{path}: {x}"))?;
    let imp = obdb::parse(
        &text,
        &obdb::Options {
            path: path.clone(),
            name: args.opt("name").map(str::to_string),
            make: args.opt("make").map(str::to_string),
            today: today(),
        },
    )?;
    finish_import("OBDb signal set", path, imp, args)
}

/// `icarus import ddt ECU.xml [--name SET] [--make NAME] [--model WORDS] [--dry-run] [--replace]`: a DDT2000 ECU file (ICA-5), the user's
/// own copy (Renault's material, never shipped with Icarus).
fn import_ddt(args: &Args) -> Result<(), String> {
    let [path] = args.pos.as_slice() else {
        return Err(
            "usage: icarus import ddt ECU.xml [--name SET] [--make NAME] [--model WORDS] [--dry-run] [--replace]"
                .into(),
        );
    };
    let text = std::fs::read_to_string(path).map_err(|x| format!("{path}: {x}"))?;
    let imp = md::ddt::parse(
        &text,
        &md::ddt::Options {
            path: path.clone(),
            name: args.opt("name").map(str::to_string),
            make: args.opt("make").map(str::to_string),
            today: today(),
        },
    )?;
    finish_import("DDT2000 ECU file", path, imp, args)
}

/// `icarus import abrp FILE.json [--name SET] [--make NAME] [--model WORDS] [--dry-run] [--replace]`: an EV PID list from
/// A Better Routeplanner's ev-obd-pids.
fn import_abrp(args: &Args) -> Result<(), String> {
    let [path] = args.pos.as_slice() else {
        return Err(ABRP_USAGE.into());
    };
    let text = std::fs::read_to_string(path).map_err(|x| format!("{path}: {x}"))?;
    let imp = md::abrp::parse(
        &text,
        &md::abrp::Options {
            path: path.clone(),
            name: args.opt("name").map(str::to_string),
            make: args.opt("make").map(str::to_string),
            model: args.opt("model").map(str::to_string),
            today: today(),
        },
    )?;
    finish_import("ABRP PID list", path, imp, args)
}

const ABRP_USAGE: &str =
    "usage: icarus import abrp FILE.json [--name SET] [--make NAME] [--model WORDS] [--dry-run] [--replace]";

/// What an importer made, checked against the vehicle profiles and the gates, listed, and written unless --dry-run.
fn finish_import(
    kind: &str,
    path: &str,
    mut imp: moddata::Imported,
    args: &Args,
) -> Result<(), String> {
    let all = profiles();
    if let Some(set) = imp.set.as_mut() {
        if let Some(m) = args.opt("model") {
            set.models = vec![m.to_string()];
        }
        match vehicles::find(&all, &set.make) {
            Ok(p) => set.make = p.id.clone(),
            Err(_) => eprintln!(
                "note: no vehicle profile named {:?}; the set will only be used with --set (or import with --make NAME, see icarus vehicles)",
                set.make
            ),
        }
    }
    name_from_profile(&mut imp, &all);
    moddata::gate_imported(&mut imp, &all);
    let set = imp.set.clone().ok_or("no set")?;
    println!(
        "{kind} {path}\n  set {:?} for {} {}",
        set.name,
        set.make,
        set.models.join(" ")
    );
    let (mut requests, mut values) = (0, 0);
    for m in &imp.modules {
        let n: usize = m.requests.iter().map(|r| r.values.len()).sum();
        let unv = m
            .requests
            .iter()
            .filter(|r| !r.unverified.is_empty())
            .count();
        requests += m.requests.len();
        values += n;
        let how = match moddata::reachable(m) {
            Ok(()) => String::new(),
            Err(why) => format!("  ({why})"),
        };
        println!(
            "  {:<8} {:<30} {:>3} request(s), {:>4} value(s), {unv} not verified for every year{how}",
            m.module.label(),
            m.module.name,
            m.requests.len(),
            n
        );
    }
    println!(
        "  {requests} request(s), {values} value(s) in {} module(s)",
        imp.modules.len()
    );
    if !imp.left_out.is_empty() {
        let mut why: BTreeMap<&str, usize> = BTreeMap::new();
        for (_, w) in &imp.left_out {
            *why.entry(w.as_str()).or_default() += 1;
        }
        println!("Left out ({}):", imp.left_out.len());
        for (w, n) in why {
            println!("  {n:>4}  {w}");
        }
    }
    if !imp.corrected.is_empty() {
        println!(
            "Corrected, as checked on a vehicle ({}):",
            imp.corrected.len()
        );
        for c in &imp.corrected {
            println!("  {c}");
        }
    }
    if !imp.unchecked.is_empty() {
        println!(
            "Marked unchecked, found wrong on a vehicle and not known yet ({}):",
            imp.unchecked.len()
        );
        for c in &imp.unchecked {
            println!("  {c}");
        }
    }
    if !imp.notes.is_empty() {
        println!("Assumed ({}; the first few):", imp.notes.len());
        for n in imp.notes.iter().take(8) {
            println!("  {n}");
        }
    }
    println!("{}", set.source.attribution);
    if args.opt("dry-run").is_some() {
        println!("(--dry-run: nothing written)");
        return Ok(());
    }
    let root = moddata::user_dir().ok_or("no config folder")?;
    let (dir, copies) = moddata::write_set(&root, &imp, args.opt("replace").is_some())?;
    say_copies(&copies);
    println!("Written to {}", dir.display());
    Ok(())
}

/// The largest capture read: a phone's Bluetooth log of an hour is far smaller, and a bus log is held whole in memory
/// as frames (several times its size).
const MAX_CAPTURE: u64 = 256 << 20;

/// What a capture gave: what was read (VINs masked unless kept, module serial numbers always), the set (gates applied), and
/// where its make came from.
struct Learned {
    read: capture::Read,
    imp: moddata::Imported,
    masked: usize,
    /// Exchanges that held a module's serial number (masked).
    serials: usize,
    make_from: &'static str,
}

/// A capture's bytes as a transcript and a module-data set for `all`'s vehicles (no file written here).
fn learn(
    bytes: &[u8],
    file_name: &str,
    name: Option<&str>,
    make: Option<&str>,
    keep_vin: bool,
    all: &[vehicles::Profile],
) -> Result<Learned, String> {
    let mut read = capture::read(bytes)?;
    // the VIN (never written or shown) says the make and the model year when --make does not
    let vin = capture::find_vin(&read.exchanges);
    let masked = if keep_vin {
        0
    } else {
        capture::mask_vins(&mut read.exchanges)
    };
    // a module's serial number, whatever --keep-vin says: no set's value needs it, and it tells one module (and so one
    // vehicle) from every other (ICA-106)
    let serials = capture::mask_serials(&mut read.exchanges);
    let years: Vec<[u16; 2]> = vin
        .as_deref()
        .and_then(|v| vin::decode(v).ok())
        .and_then(|i| i.year)
        .map(|y| vec![[y, y]])
        .unwrap_or_default();
    let (make, make_from) = match make {
        Some(m) => match vehicles::find(all, m) {
            Ok(p) => (p.id.clone(), "--make"),
            Err(_) => (m.to_lowercase(), "--make (no vehicle profile of that name)"),
        },
        None => match vin.as_deref().and_then(|v| vehicles::for_vin(all, v)) {
            Some(p) => (p.id.clone(), "the VIN in the capture"),
            None => (String::new(), ""),
        },
    };
    let mut imp = capture::build(
        &read.exchanges,
        &capture::Options {
            file_name: file_name.to_string(),
            name: name.map(str::to_string),
            make,
            years,
            today: today(),
            from: read.from.to_string(),
            sha256: capture::digest(bytes),
        },
    )?;
    name_from_profile(&mut imp, all);
    moddata::gate_imported(&mut imp, all);
    // a module left with nothing (every request refused: listed in left_out) gets no file
    imp.modules
        .retain(|m| !m.requests.is_empty() || !m.module.identity.is_empty());
    Ok(Learned {
        read,
        imp,
        masked,
        serials,
        make_from,
    })
}

/// `icarus import btlog|buslog FILE [--name SET] [--make NAME] [--transcript OUT.csv] [--keep-vin] [--dry-run]
/// [--replace]`: either name reads either kind of capture (told apart by its first bytes).
fn import_capture(args: &Args) -> Result<(), String> {
    if args.opt("model").is_some() {
        return Err(
            "--model is not for a capture: its set goes by the vehicle's make and model year"
                .into(),
        );
    }
    let [path] = args.pos.as_slice() else {
        return Err(CAPTURE_USAGE.into());
    };
    let size = std::fs::metadata(path)
        .map_err(|x| format!("{path}: {x}"))?
        .len();
    if size > MAX_CAPTURE {
        return Err(format!(
            "{path}: {size} bytes is more than Icarus reads from one capture ({MAX_CAPTURE}); capture a shorter session"
        ));
    }
    let bytes = std::fs::read(path).map_err(|x| format!("{path}: {x}"))?;
    let file_name = std::path::Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("capture")
        .to_string();
    let all = profiles();
    let keep_vin = args.opt("keep-vin").is_some();
    let l = learn(
        &bytes,
        &file_name,
        args.opt("name"),
        args.opt("make"),
        keep_vin,
        &all,
    )?;
    let set = l.imp.set.clone().ok_or("no set")?;
    // with --transcript -, the CSV alone goes to stdout and everything else to stderr
    let csv_out = args.opt("transcript") == Some("-");
    macro_rules! say {
        ($($t:tt)*) => {
            if csv_out {
                eprintln!($($t)*)
            } else {
                println!($($t)*)
            }
        };
    }
    say!("{} {path} ({})", capitalised(l.read.from), l.read.format);
    for n in &l.read.notes {
        say!("  {n}");
    }
    say!(
        "  Kept: only the diagnostic conversation (each request and what came back). {}",
        if l.read.from.starts_with("Bluetooth") {
            "Bluetooth addresses, device names, link keys and every other Bluetooth channel are never read into any output; adapter commands (AT, ST) are counted, not kept."
        } else {
            "Every other frame on the bus is ignored."
        }
    );
    if keep_vin {
        say!("  VINs kept as they are (--keep-vin): the transcript and the set hold the vehicle's VIN");
    } else if l.masked > 0 {
        say!(
            "  {} exchange(s) held a VIN (or text like one): masked in the transcript and the set (--keep-vin keeps it)",
            l.masked
        );
    }
    if l.serials > 0 {
        say!(
            "  {} exchange(s) held a module's serial number: masked in the transcript and the set",
            l.serials
        );
    }
    // what was asked, by service
    let mut by: BTreeMap<u8, (usize, usize)> = BTreeMap::new();
    for e in &l.read.exchanges {
        if let Some(&s) = e.request.first() {
            let c = by.entry(s).or_default();
            c.0 += 1;
            c.1 += usize::from(
                e.replies
                    .iter()
                    .any(|r| r.data.first() == Some(&s.wrapping_add(0x40))),
            );
        }
    }
    say!("  {} request(s) to the vehicle:", l.read.exchanges.len());
    for (s, (n, ok)) in &by {
        say!(
            "    {s:02X} {:<34} {n:>5} sent, {ok:>5} answered",
            icarus_core::diag::service_name(*s)
        );
    }
    say!(
        "\n  set {:?} for {}{}",
        set.name,
        if set.make.is_empty() {
            "no make (it is used only with --set; and on a make not known, a module of unknown kind is refused: it could be the airbag module; --make NAME)".to_string()
        } else {
            format!("{} (from {})", set.make, l.make_from)
        },
        if set.years.is_empty() {
            String::new()
        } else {
            format!(", model year {}", years(&set.years))
        }
    );
    let mut values = 0;
    for m in &l.imp.modules {
        values += m.requests.len();
        let how = match moddata::reachable(m) {
            Ok(()) => String::new(),
            Err(why) => format!("  ({why})"),
        };
        say!(
            "  {:<12} {:<34} {:>3} identifier(s) kept{how}",
            m.module.label(),
            m.module.name,
            m.requests.len()
        );
    }
    say!(
        "  {values} identifier(s) in {} module(s), each one unnamed placeholder value, not verified",
        l.imp.modules.len()
    );
    if !l.imp.left_out.is_empty() {
        let mut why: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (w, y) in &l.imp.left_out {
            why.entry(y.as_str()).or_default().push(w.as_str());
        }
        say!("Seen, not imported ({}):", l.imp.left_out.len());
        for (y, ws) in why {
            let more = if ws.len() > 6 {
                format!(" and {} more", ws.len() - 6)
            } else {
                String::new()
            };
            say!(
                "  {:>4}  {y}  [{}{more}]",
                ws.len(),
                ws.iter().take(6).copied().collect::<Vec<_>>().join(", ")
            );
        }
    }
    for n in &l.imp.notes {
        say!("Assumed: {n}");
    }
    say!("{}", set.source.attribution);
    if let Some(out) = args.opt("transcript") {
        let csv = capture::transcript_csv(&l.read.exchanges, &|c| uds::nrc(c).to_string());
        if out == "-" {
            print!("{csv}");
        } else {
            std::fs::write(out, csv).map_err(|x| format!("{out}: {x}"))?;
            say!(
                "Transcript: {} exchange(s) written to {out} (time_s from the start of the capture{})",
                l.read.exchanges.len(),
                if l.read.from.starts_with("Bluetooth") {
                    ", clock_utc the phone's clock in UTC"
                } else if l.read.exchanges.iter().any(|e| e.clock.is_some()) {
                    ", clock_utc the logging computer's clock in UTC"
                } else {
                    ""
                }
            );
        }
    }
    if args.opt("dry-run").is_some() {
        say!("(--dry-run: no set written)");
        return Ok(());
    }
    let root = moddata::user_dir().ok_or("no config folder")?;
    let replace = args.opt("replace").is_some();
    let mut imp = l.imp.clone();
    // what I named in the set it replaces is mine: it stays
    let mut kept = 0;
    if replace {
        if let Ok((there, info)) = own_set(&root, &set.name) {
            if capture::made_here(&info.source) {
                let old: Vec<ModuleDef> =
                    module_files(&there)?.0.into_iter().map(|f| f.1).collect();
                kept = moddata::keep_named(&old, &mut imp.modules)?;
            }
        }
    }
    let (dir, copies) = moddata::write_set(&root, &imp, replace)?;
    say_copies(&copies);
    if kept > 0 {
        named_attribution(&dir)?;
        say!(
            "{kept} value(s) named by hand in the set before are kept, laid out as they were (to begin anew, remove the \
             set's folder first)"
        );
    }
    say!(
        "Written to {}. To name a value once you know what it is: icarus data name {} MODULE RAW_... --name TEXT (with \
         --byte, --bits, --mul/--div/--add, --unit), and see it decode the samples with icarus data {} --sample",
        dir.display(),
        set.name,
        set.name
    );
    Ok(())
}

fn capitalised(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
        .unwrap_or_default()
}

fn print_value(v: &ValueDef) {
    let mut how = format!("byte {}", v.byte);
    if v.bit != 0 || !v.bits.is_multiple_of(8) {
        how += &format!(" bit {}", v.bit);
    }
    how += &format!(", {} bit(s)", v.bits);
    if v.order != md::Order::Msb {
        how += &format!(" {}", v.order.word());
    }
    if v.signed {
        how += ", signed";
    }
    let unit = if v.unit.is_empty() {
        String::new()
    } else {
        format!(" [{}]", v.unit)
    };
    println!(
        "      {:<28} {}{unit}  ({how}){}",
        v.id,
        v.name,
        if v.hidden { " hidden" } else { "" }
    );
    if !v.note.is_empty() {
        println!("        note: {}", v.note);
    }
}

fn years(y: &[[u16; 2]]) -> String {
    y.iter()
        .map(|[a, b]| match (a, b) {
            (0, 9999) => "every year".to_string(),
            (0, b) => format!("to {b}"),
            (a, 9999) => format!("{a} on"),
            (a, b) if a == b => a.to_string(),
            (a, b) => format!("{a}-{b}"),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// The options `icarus data` takes with a value.
const DATA_OPTIONS: [&str; 14] = [
    "module", "find", "make", "name", "id", "byte", "bit", "bits", "mul", "div", "add", "unit",
    "kind", "store",
];

const GET_USAGE: &str =
    "usage: icarus data get MAKE [MODEL] | --adapter A | --all [--dry-run] [--replace] (Subaru Forester; the make alone gets a set for the whole make; --all keeps every set of OBDb's for use without the internet)";

/// `icarus data get MAKE [MODEL]` or `icarus data get --adapter A`: OBDb's set for a make and model, or for the vehicle
/// connected, from the internet (ICA-298, `obdb_get`), then imported as `icarus import obdb` does. Only the make and model
/// are sent. A guest's vehicle leaves nothing here, so for one it says the command to run instead.
fn data_get(a: &[String]) -> Result<(), String> {
    use icarus_obd::obdb_get;
    let args = super::parse_args(a.get(1..).unwrap_or(&[]), &["adapter"])?;
    let dir = obdb_get::dir();
    if args.opt("all").is_some() {
        let dir = dir.ok_or("no home folder")?;
        println!("Getting every set from OBDb (github.com/OBDb, CC BY-SA 4.0)...");
        let (n, none) = obdb_get::get_all(&dir)?;
        println!(
            "{n} sets kept in {} ({none} of OBDb's repositories have none yet). A vehicle without a set of its own uses them, as a \
             guest too.",
            dir.display()
        );
        return Ok(());
    }
    let connected = args.opt("adapter").is_some();
    let (make, model) = if connected {
        let mut elm = connect(&args)?;
        let vin = j1979::vin(&mut elm).map_err(e)?.ok_or(
            "the VIN could not be read: name the make and model (icarus data get Subaru Forester)",
        )?;
        if vin == icarus_obd::sim::VIN {
            return Err("the simulated vehicle has its own set".into());
        }
        let make = obdb_get::make_of(&vin).ok_or(
            "this VIN's make is not one Icarus can look up yet: name it (icarus data get Subaru Forester)",
        )?;
        (make.to_string(), garage::model(Some(&vin)))
    } else {
        let make = args.pos.first().ok_or(GET_USAGE)?;
        let model = args.pos[1..].join(" ");
        (make.clone(), (!model.is_empty()).then_some(model))
    };
    if icarus_obd::guest::on() {
        return Err(format!(
            "a guest session keeps nothing, a data set included. To get this vehicle's: icarus data get {make} {}",
            model.unwrap_or_default()
        ));
    }
    let found = obdb_get::find(&make, model.as_deref(), connected, &|r| {
        obdb_get::fetch_or_kept(dir.as_deref(), r)
    })?;
    let whole_make = found.repo == obdb_get::repo(&make, None)?;
    let imp = obdb::parse(
        &found.text,
        &obdb::Options {
            path: obdb_get::path(&found.repo),
            name: whole_make.then(|| format!("{}-all", found.repo.to_lowercase())),
            make: whole_make.then(|| make.clone()),
            today: today(),
        },
    )?;
    finish_import("OBDb signal set", &found.repo, imp, &args)
}

/// `icarus data [SET] [--module ID] [--find TEXT] [--sample] [--refused]`, `icarus data check FILE.toml [--make NAME]`,
/// `icarus data name SET MODULE VALUE_ID --name TEXT ...`, `icarus data proposals [--store NAME]`,
/// `icarus data confirm SET N --name TEXT [--id NEW_ID] [--store NAME]`
pub fn cmd_data(a: &[String]) -> Result<(), String> {
    let args = parse_args(a, &DATA_OPTIONS)?;
    let all = profiles();
    let user = moddata::user_dir();
    match args.pos.first().map(String::as_str) {
        Some("get") => return data_get(a),
        Some("check") => return data_check(&args, &all),
        Some("name") => return data_name(&args),
        Some("proposals") => return data_proposals(&args),
        Some("confirm") => return data_confirm(&args),
        _ => {}
    }
    let Some(name) = args.pos.first() else {
        let (sets, problems) = moddata::load_all(user.as_deref(), &all);
        for p in problems {
            eprintln!("note: {p}");
        }
        // looked for in every set
        if args.opt("find").is_some() || args.opt("module").is_some() {
            let module = args.opt("module").map(hex_id).transpose()?;
            let find = args.opt("find").map(str::to_lowercase);
            let has = |s: &&Loaded| {
                s.modules
                    .iter()
                    .filter(|m| module.is_none_or(|t| m.module.tx == t))
                    .flat_map(|m| &m.requests)
                    .any(|r| {
                        find.as_ref()
                            .is_none_or(|f| r.values.iter().any(|v| is_found(r, v, f)))
                    })
            };
            let found: Vec<&Loaded> = sets.iter().filter(has).collect();
            if found.is_empty() {
                println!("Nothing of that in any of the {} set(s).", sets.len());
            }
            for (i, s) in found.iter().enumerate() {
                if i > 0 {
                    println!();
                }
                print_set(s, &args)?;
            }
            return Ok(());
        }
        if sets.is_empty() {
            println!("No module-data sets yet: icarus data get MAKE MODEL gets one from OBDb (github.com/OBDb), icarus import obdb FILE.json reads one I have.");
        }
        for s in &sets {
            let values: usize = s
                .modules
                .iter()
                .flat_map(|m| &m.requests)
                .map(|r| r.values.len())
                .sum();
            println!(
                "{:<20} {} {}{}: {} module(s), {values} value(s){}  [{}, {}]",
                s.set.name,
                s.set.make,
                s.set.models.join(" "),
                if s.set.years.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", years(&s.set.years))
                },
                s.modules.len(),
                if s.refused.is_empty() {
                    String::new()
                } else {
                    format!(", {} refused", s.refused.len())
                },
                s.set.source.from,
                s.source
            );
            if !s.set.source.attribution.is_empty() {
                println!("{:<20} {}", "", s.set.source.attribution);
            }
        }
        return Ok(());
    };
    print_set(&moddata::load_set(name, user.as_deref(), &all)?, &args)
}

/// Whether `find` (lower case) names a request itself: its number, "1017", or with its service, "22 1017".
fn names_request(r: &md::RequestDef, find: &str) -> bool {
    let label = r.label().to_lowercase();
    find == label
        || find == label.replace(' ', "")
        || label.split_once(' ').is_some_and(|(_, id)| find == id)
}

/// Whether a value of `r` is what `find` (lower case) looks for: in its id, name or path, or its request (`names_request`).
fn is_found(r: &md::RequestDef, v: &ValueDef, find: &str) -> bool {
    names_request(r, find)
        || [&v.id, &v.name, &v.path]
            .iter()
            .any(|t| t.to_lowercase().contains(find))
}

/// `icarus data SET [--module ID] [--find TEXT] [--sample] [--refused]`: a set's values.
fn print_set(s: &Loaded, args: &Args) -> Result<(), String> {
    let module = args.opt("module").map(hex_id).transpose()?;
    let find = args.opt("find").map(str::to_lowercase);
    println!("{} ({}; {})", s.set.name, s.set.source.from, s.source);
    for m in s
        .modules
        .iter()
        .filter(|m| module.is_none_or(|t| m.module.tx == t))
        .filter(|m| {
            find.as_ref().is_none_or(|f| {
                m.requests
                    .iter()
                    .any(|r| r.values.iter().any(|v| is_found(r, v, f)))
            })
        })
    {
        let reach = moddata::reachable(m)
            .err()
            .map(|w| format!("  ({w})"))
            .unwrap_or_default();
        println!(
            "\n{}  {}  (answers from {:X}){}",
            m.module.label(),
            m.module.name,
            m.module.rx(),
            reach
        );
        for r in &m.requests {
            let vals: Vec<&ValueDef> = r
                .values
                .iter()
                .filter(|v| find.as_ref().is_none_or(|f| is_found(r, v, f)))
                .collect();
            if vals.is_empty() {
                continue;
            }
            let mut about = Vec::new();
            if let Some(e) = r.every {
                about.push(format!("every {e} s"));
            }
            if !r.years.is_empty() {
                about.push(format!("years {}", years(&r.years)));
            }
            if !r.unverified.is_empty() {
                about.push(format!("unverified {}", years(&r.unverified)));
            }
            if let Some(n) = &r.needs_session {
                about.push(match sessionread::opens(n) {
                    Ok(()) => format!(
                        "needs session {n}: sent only inside it, for a vehicle with session reads on"
                    ),
                    Err(_) => format!("needs session {n}: never sent"),
                });
            }
            println!("  {}  {}", r.label(), about.join("; "));
            for v in &vals {
                print_value(v);
            }
            if args.opt("sample").is_some() {
                let ids: Vec<&str> = vals.iter().map(|v| v.id.as_str()).collect();
                for l in sample_lines(r, &ids, units::us_customary())? {
                    println!("{l}");
                }
                if let Some(l) = class_line(r)? {
                    println!("{l}");
                }
            }
        }
    }
    if args.opt("refused").is_none() && (module.is_some() || find.is_some()) {
        if !s.refused.is_empty() {
            println!(
                "\n{} refused in this set (--refused lists them)",
                s.refused.len()
            );
        }
    } else if args.opt("refused").is_some() || !s.refused.is_empty() {
        println!("\nRefused ({}):", s.refused.len());
        for (w, why) in &s.refused {
            println!("  {w}: {why}");
        }
    }
    if !s.set.source.attribution.is_empty() {
        println!("\n{}", s.set.source.attribution);
    }
    Ok(())
}

/// What each sample answer of `r` decodes to, for the values `ids`, as `icarus data SET --sample` shows it.
fn sample_lines(r: &md::RequestDef, ids: &[&str], us: bool) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for (i, d) in r.samples_data()?.iter().enumerate() {
        if let Outcome::Values(rs) = moddata::decode_all(r, d, None) {
            for x in rs.iter().filter(|x| ids.contains(&x.id.as_str())) {
                out.push(format!(
                    "      sample{}: {:<20} {}",
                    if i == 0 {
                        String::new()
                    } else {
                        format!(" {}", i + 1)
                    },
                    x.id,
                    x.text(us)
                ));
            }
        }
    }
    Ok(out)
}

/// The fewest sample answers whose bytes are put in classes: with two, every changed byte would look like a switch.
const CLASS_SAMPLES: usize = 3;

/// The class of each byte of `r`'s sample answers (`naming::classify`: constant, counter, a few bits, analog), in the
/// order they were kept, as `icarus data SET --sample` shows it; None with fewer than `CLASS_SAMPLES`.
fn class_line(r: &md::RequestDef) -> Result<Option<String>, String> {
    let samples = r.samples_data()?;
    if samples.len() < CLASS_SAMPLES {
        return Ok(None);
    }
    let len = samples.iter().map(Vec::len).min().unwrap_or(0);
    let classes: Vec<(usize, naming::ByteClass)> = (0..len)
        .filter_map(|b| {
            let values: Vec<u8> = samples.iter().map(|d| d[b]).collect();
            naming::classify(&[values]).map(|c| (b, c))
        })
        .collect();
    Ok((!classes.is_empty()).then(|| {
        format!(
            "      bytes over {} samples: {}",
            samples.len(),
            naming::classes_text(&classes)
        )
    }))
}

const NAME_USAGE: &str =
    "usage: icarus data name SET MODULE VALUE_ID --name TEXT [--id NEW_ID] [--keep] [--byte N] [--bit N] [--bits N] \
     [--signed|--unsigned] [--low-byte-first|--high-byte-first] [--mul X] [--div X] [--add X] [--unit U] \
     [--kind number|text|hex]";

/// A value named by `name_value`: the module file written, the module as read back, and where the value is in it.
struct Named {
    set: String,
    path: std::path::PathBuf,
    module: ModuleDef,
    request: usize,
    id: String,
    /// The files as they were, where they held comments (`write_over`).
    before: Vec<std::path::PathBuf>,
}

/// The folder and the information of the set `set` in `root` (the user's data folder).
fn own_set(root: &std::path::Path, set: &str) -> Result<(std::path::PathBuf, md::SetInfo), String> {
    md::check_set_name(set)?;
    let dir = root.join(set);
    if !dir.join("set.toml").is_file() {
        return Err(format!(
            "no set {set:?} in {} (icarus data lists the sets; a built-in one is never changed)",
            root.display()
        ));
    }
    let (info, _, _) = moddata::read_dir(&dir)?;
    Ok((dir, info))
}

/// Where a set is from, after its name: "came from OBDb", "was written by hand".
fn origin(s: &md::Source) -> String {
    match s.from.as_str() {
        "hand" => "was written by hand".into(),
        from => format!("came from {from}"),
    }
}

/// The module files of the set's folder `dir` as they are written (without the names kept beside them), in order, and why
/// for each that cannot be read.
fn module_files(dir: &std::path::Path) -> Result<Files, String> {
    let mut paths: Vec<std::path::PathBuf> = std::fs::read_dir(dir)
        .map_err(|x| format!("{}: {x}", dir.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension().is_some_and(|x| x == "toml")
                && !p.ends_with("set.toml")
                && !p.ends_with(moddata::OWN_NAMES)
        })
        .collect();
    paths.sort();
    let (mut read, mut unread) = (Vec::new(), Vec::new());
    for p in paths {
        let what = p.display().to_string();
        match std::fs::read_to_string(&p)
            .map_err(|x| format!("{what}: {x}"))
            .and_then(|t| md::parse_module(&t, &what))
        {
            Ok(m) => read.push((p, m)),
            Err(why) => unread.push(why),
        }
    }
    Ok((read, unread))
}

/// Module files read (each with its path), and why for each that could not be.
type Files = (Vec<(std::path::PathBuf, ModuleDef)>, Vec<String>);

/// What ends a message that something is not in a set: the files it may be in, had they been read.
fn unread_too(unread: &[String]) -> String {
    match unread {
        [] => String::new(),
        _ => format!(
            "\nnot looked in, as it cannot be read: {}",
            unread.join("\nand: ")
        ),
    }
}

/// Says which files of a set that could not be read whole, now written anew, are kept, and where (`moddata::write_set`).
pub fn say_copies(copies: &[std::path::PathBuf]) {
    for c in copies {
        eprintln!(
            "note: the set there could not be read whole, so this file of it is kept as it was: {} (mend it, then put what \
             you need of it back)",
            c.display()
        );
    }
}

/// Writes `text` over the file `path`, whole or not at all. Comments are not in what Icarus writes, so a file with any is
/// first kept beside it as it was ("7E0.toml.before-1"), and that copy's path given back.
fn write_over(path: &std::path::Path, text: &str) -> Result<Option<std::path::PathBuf>, String> {
    let e = |p: &std::path::Path, x: std::io::Error| format!("{}: {x}", p.display());
    let now = std::fs::read_to_string(path).map_err(|x| e(path, x))?;
    let commented = |l: &str| l.contains('#') && !text.contains(l);
    let before = now
        .lines()
        .map(str::trim)
        .any(commented)
        .then(|| moddata::before_path(path));
    if let Some(b) = &before {
        std::fs::copy(path, b).map_err(|x| e(b, x))?;
    }
    let tmp = path.with_extension("toml.new");
    std::fs::write(&tmp, text).map_err(|x| e(&tmp, x))?;
    std::fs::rename(&tmp, path).map_err(|x| e(path, x))?;
    Ok(before)
}

/// Writes `m` over its file `path` in the set's folder `dir` (`write_over`), checked as Icarus checks every module file
/// when it reads it, and brings the set's attribution up to date. Returns it as read back, and the copies kept of files
/// with comments.
fn write_module(
    dir: &std::path::Path,
    path: &std::path::Path,
    m: &mut ModuleDef,
) -> Result<(ModuleDef, Vec<std::path::PathBuf>), String> {
    let what = path.display().to_string();
    md::validate(m).map_err(|x| format!("{what}: {x}; nothing written"))?;
    let text = md::module_to_toml(m);
    // as Icarus will read it back
    let back = md::parse_module(&text, &what).map_err(|x| format!("{x}; nothing written"))?;
    let before = write_over(path, &text)?;
    let set = named_attribution(dir)?;
    Ok((back, before.into_iter().chain(set).collect()))
}

/// Names a value of any set but a built-in one, and lays out one of a set learned from a capture (an imported set's
/// value is only named, beside its files: `moddata::name_own`), in `root` (the user's data folder) and writes its module
/// file back, checked as Icarus checks every module file when it reads it. Without `--keep` the value itself is renamed
/// and laid out anew; with it, the value stays and a new one (`--id`) is added beside it, for an answer that holds
/// several values. A layout (`--bit`, `--bits`, `--signed`, `--mul`, `--div`, `--add`, `--unit`) makes it a number
/// unless `--kind` says otherwise. The value stays not checked: that is for the vehicle (`icarus obd data --check`).
fn name_value(root: &std::path::Path, args: &Args, today: &str) -> Result<Named, String> {
    icarus_obd::guest::writes("a module-data set")?;
    let [_, set, module, id] = args.pos.as_slice() else {
        return Err(NAME_USAGE.into());
    };
    let name = args.opt("name").ok_or(NAME_USAGE)?;
    let (dir, info) = own_set(root, set)?;
    // the files of an imported set, or of one written by hand, are not Icarus's to lay out: only a value's name is given,
    // in a file of its own (ICA-270)
    let imported = !capture::made_here(&info.source);
    if imported {
        if let Some((o, _)) = args.opts.iter().find(|o| o.0 != "name") {
            return Err(format!(
                "{set} {}, not made from a capture or a sweep: only a value's --name can be given (--{o} would lay it \
                 out anew: edit this set's files by hand, then icarus data check FILE.toml)",
                origin(&info.source)
            ));
        }
    }
    // the module's file: the one whose module is MODULE ("7E0", "750.40", or its request ID) and holds VALUE_ID
    let wanted_tx = hex_id(module).ok();
    let mut found = Vec::new();
    let (files, unread) = module_files(&dir)?;
    for (p, m) in files {
        let h = &m.module;
        let this =
            h.label().eq_ignore_ascii_case(module) || (h.ext.is_none() && wanted_tx == Some(h.tx));
        let at = m.requests.iter().enumerate().find_map(|(ri, r)| {
            r.values
                .iter()
                .position(|v| v.id.eq_ignore_ascii_case(id))
                .map(|vi| (ri, vi))
        });
        if let (true, Some(at)) = (this, at) {
            found.push((p, m, at));
        }
    }
    let (path, mut m, (ri, vi)) = match found.len() {
        0 => {
            return Err(format!(
                "{set} has no value {id} in module {module} (icarus data {set} --module {module} lists them){}",
                unread_too(&unread)
            ))
        }
        1 => found.remove(0),
        _ => {
            let files: Vec<String> = found.iter().map(|f| f.0.display().to_string()).collect();
            return Err(format!(
                "{module} {id} is in several files ({}): edit the one you mean by hand",
                files.join(", ")
            ));
        }
    };
    let old = m.requests[ri].values[vi].clone();
    if imported {
        let own = moddata::name_own(&dir, &m.module.label(), &old.id, name, today)?;
        m.requests[ri].values[vi].name = name.to_string();
        return Ok(Named {
            set: set.clone(),
            path: own,
            module: m,
            request: ri,
            id: old.id,
            before: vec![],
        });
    }
    let keep = args.opt("keep").is_some();
    let mut v = old.clone();
    match args.opt("id") {
        Some(new) => v.id = new.to_string(),
        None if keep => {
            return Err("--keep keeps the value and adds a new one: give it an --id".into())
        }
        None => {}
    }
    v.name = name.to_string();
    let int = |k: &str| {
        args.opt(k)
            .map(|s| {
                s.parse::<usize>()
                    .map_err(|_| format!("--{k} needs a whole number, not {s:?}"))
            })
            .transpose()
    };
    let num = |k: &str| {
        args.opt(k)
            .map(|s| {
                s.parse::<f64>()
                    .map_err(|_| format!("--{k} needs a number, not {s:?}"))
            })
            .transpose()
    };
    if let Some(b) = int("byte")? {
        v.byte = b;
    }
    let mut layout = false;
    if let Some(b) = int("bit")? {
        v.bit = u8::try_from(b).map_err(|_| "--bit is 0-7".to_string())?;
        layout = true;
    }
    let bits = int("bits")?;
    if let Some(b) = bits {
        v.bits = u16::try_from(b).map_err(|_| format!("--bits {b} is too many"))?;
        layout = true;
    }
    // signed or not, and the byte order, either way (a value named once can be named again the other way)
    let flag = |k: &str| args.opt(k).is_some();
    if flag("signed") && flag("unsigned") {
        return Err("--signed and --unsigned: give one".into());
    }
    if flag("signed") || flag("unsigned") {
        v.signed = flag("signed");
        layout = true;
    }
    if flag("low-byte-first") && flag("high-byte-first") {
        return Err("--low-byte-first and --high-byte-first: give one".into());
    }
    // a number kept low byte first (as obd suggest names a pair "low byte first"): whole bytes from a byte's start, so
    // reversing them is all that is done; one byte has no order
    if flag("low-byte-first") {
        if v.bits <= 8 || !v.bits.is_multiple_of(8) || v.bit != 0 {
            return Err(format!(
                "--low-byte-first is for a number of whole bytes, 16 bits or more, from a byte's start ({} has {} \
                 bit(s) from bit {}): give --bits 16 (or 24, 32...) and --bit 0",
                v.id, v.bits, v.bit
            ));
        }
        v.order = md::Order::LsbBytes;
        layout = true;
    }
    if flag("high-byte-first") {
        v.order = md::Order::Msb;
        layout = true;
    }
    for (k, field) in [
        ("mul", &mut v.mul),
        ("div", &mut v.div),
        ("add", &mut v.add),
    ] {
        if let Some(x) = num(k)? {
            *field = x;
            layout = true;
        }
    }
    if let Some(u) = args.opt("unit") {
        v.unit = u.to_string();
        layout = true;
    }
    let kind = match args.opt("kind") {
        Some("number") => Some(md::ValueKind::Number),
        Some("text") => Some(md::ValueKind::Text),
        Some("hex") => Some(md::ValueKind::Hex),
        Some(_) => return Err(
            "--kind is number, text or hex (a state value needs its states: edit the file by hand)"
                .into(),
        ),
        None => layout.then_some(md::ValueKind::Number),
    };
    if let Some(k) = kind {
        if k == md::ValueKind::Number && old.kind != k && bits.is_none() {
            return Err(format!(
                "{} covers the whole answer ({} bits): give the number's width with --bits (and --byte where it starts)",
                old.id, old.bits
            ));
        }
        v.kind = k;
    }
    v.checked = false;
    v.note = if keep {
        format!(
            "named by hand on {today} from the bytes of {}; not checked",
            old.id
        )
    } else if capture::placeholder(&old) {
        old.note.replace(
            "not named, not checked",
            &format!("named by hand on {today} (was {}), not checked", old.id),
        )
    } else if old.note.contains("named by hand") {
        old.note.clone()
    } else {
        format!("named by hand on {today}; not checked")
    };
    let new_id = v.id.clone();
    if keep {
        m.requests[ri].values.push(v);
    } else {
        m.requests[ri].values[vi] = v;
    }
    let (back, before) = write_module(&dir, &path, &mut m)?;
    if !keep {
        // a name given while this set still counted as an imported one (before 2026-12-23) lies beside its files
        moddata::forget_own(&dir, &back.module.label(), &old.id)?;
    }
    Ok(Named {
        set: set.clone(),
        path,
        module: back,
        request: ri,
        id: new_id,
        before,
    })
}

/// Brings the attribution of a set Icarus made from answers up to date with its naming (ICA-61): how many of its values are
/// named by hand. A hand-written attribution is left alone. Returns the copy kept of a set.toml with comments.
fn named_attribution(dir: &std::path::Path) -> Result<Option<std::path::PathBuf>, String> {
    let (mut info, modules, _) = moddata::read_dir(dir)?;
    let (named, total) = capture::naming_counts(&modules);
    let Some(now) = capture::attribution_named(&info.source.attribution, named, total) else {
        return Ok(None);
    };
    if now == info.source.attribution {
        return Ok(None);
    }
    info.source.attribution = now;
    write_over(&dir.join("set.toml"), &md::set_to_toml(&info))
}

/// `icarus data name SET MODULE VALUE_ID --name TEXT ...` (see `name_value`).
fn data_name(args: &Args) -> Result<(), String> {
    let root = moddata::user_dir().ok_or("no config folder")?;
    show_named(&name_value(&root, args, &today())?)
}

/// What naming a value wrote: the value, what its samples decode to, and how to check it.
fn show_named(n: &Named) -> Result<(), String> {
    let r = &n.module.requests[n.request];
    let label = n.module.module.label();
    println!("{label} {}: written to {}", r.label(), n.path.display());
    for b in &n.before {
        println!(
            "The file as it was, with the comments in it: {}",
            b.display()
        );
    }
    if let Some(v) = r.values.iter().find(|v| v.id == n.id) {
        print_value(v);
    }
    for l in sample_lines(r, &[n.id.as_str()], units::us_customary())? {
        println!("{l}");
    }
    if n.path.ends_with(moddata::OWN_NAMES) {
        println!(
            "Importing the set again keeps this name. A view that finds a value by the name its set gave it (icarus logs \
             observed) does not find it under a new one."
        );
        return Ok(());
    }
    println!(
        "Not checked yet: icarus data {} --sample shows every value; once it matches a gauge or the app on the vehicle, \
         mark it so: icarus obd data --check {} {} --set {} --adapter A",
        n.set,
        n.module.module.label(),
        // as it is typed: an ID given by hand may hold a space
        if n.id.contains(char::is_whitespace) {
            format!("{:?}", n.id)
        } else {
            n.id.clone()
        },
        n.set
    );
    Ok(())
}

const CONFIRM_USAGE: &str =
    "usage: icarus data confirm SET N --name TEXT [--id NEW_ID] [--store NAME] (icarus data proposals numbers them)";

/// `icarus data proposals [--store NAME]` (ICA-129): the proposals `icarus obd dbc` kept, numbered as `icarus data confirm`
/// takes them, each with what it rests on. Only shown: nothing is changed.
fn data_proposals(args: &Args) -> Result<(), String> {
    if args.pos.len() > 1 || args.opts.iter().any(|o| o.0 != "store") {
        return Err("usage: icarus data proposals [--store NAME]".into());
    }
    let dir = labels::proposals_dir().ok_or("no state folder with proposals")?;
    let names = match args.opt("store") {
        Some(n) => vec![n.to_string()],
        None => labels::names_in(&dir),
    };
    let (mut shown, mut unread) = (0, 0);
    for name in &names {
        // one damaged file does not hide the others
        let all = match labels::load_in(&dir, name) {
            Ok(all) => all,
            Err(why) => {
                eprintln!("note: {why}");
                unread += 1;
                continue;
            }
        };
        // one its drive no longer makes keeps its number, unlisted (ICA-303)
        let listed = |p: &&labels::Proposal| p.status != labels::DROPPED;
        if all.iter().any(|p| listed(&p)) {
            println!("{name}:");
        }
        for (i, p) in all.iter().enumerate().filter(|(_, p)| listed(p)) {
            shown += 1;
            println!("  {:>3}  {}", i + 1, p.line());
            for e in &p.evidence {
                println!("         {e}");
            }
        }
    }
    if shown == 0 {
        return match args.opt("store") {
            _ if unread > 0 => Err("no proposals shown: what is kept could not be read".into()),
            Some(name) => Err(labels::no_such(&dir, name)),
            None => {
                println!("{}", labels::no_such(&dir, "latest"));
                Ok(())
            }
        };
    }
    println!(
        "\nEach is a guess to check. To keep number N under the name you type: icarus data confirm SET N --name TEXT, SET \
         being the module-data set it was read with{}. One about a frame on the bus (CAN ...) is only to read: nothing asks \
         for it, so it goes in no set.",
        if names == ["latest"] {
            ""
        } else {
            " (and --store NAME for any list but \"latest\")"
        }
    );
    Ok(())
}

/// The value ID a name gives: its letters and digits in capitals, every other run of characters an underscore, and a number
/// after it when the module has that ID already.
fn id_from(name: &str, taken: &[String]) -> String {
    let words: Vec<String> = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_uppercase)
        .collect();
    let base = if words.is_empty() {
        "VALUE".to_string()
    } else {
        words.join("_")
    };
    let free = |id: &str| !taken.iter().any(|t| t.eq_ignore_ascii_case(id));
    if free(&base) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}_{n}"))
        .find(|id| free(id))
        .expect("some number is free")
}

/// Confirms proposal N of the ones kept in `dir` (`--store`, "latest" as `icarus obd dbc` keeps them): the name I type is
/// the confirmation, and there is no default. The value is added to SET, to the request its bytes answer, laid out as the
/// proposal says and checked as every naming is (`write_module`); then the proposal is marked. Refused, with nothing
/// written: one about a broadcast frame, one read with another set of mine (another vehicle's, it may be), bytes a named
/// value covers already (so confirming twice adds nothing), bytes the set does not know the answer to have, and a set whose
/// files are not Icarus's own. The new value's ID is one no other set has for the module, nor any vehicle's checks
/// (`checked`), which go by the ID alone.
fn confirm_proposal(
    root: &std::path::Path,
    dir: &std::path::Path,
    checked: &dyn Fn(moddata::Place) -> Vec<String>,
    args: &Args,
    today: &str,
) -> Result<(labels::Proposal, Named), String> {
    icarus_obd::guest::writes("a module-data set")?;
    let [_, set, n] = args.pos.as_slice() else {
        return Err(CONFIRM_USAGE.into());
    };
    if let Some((o, _)) = args
        .opts
        .iter()
        .find(|o| !matches!(o.0.as_str(), "name" | "id" | "store"))
    {
        return Err(format!(
            "--{o} is not for confirming (a proposal has its layout; icarus data name lays a value out by hand)\n{CONFIRM_USAGE}"
        ));
    }
    let store = args.opt("store").unwrap_or("latest");
    // as it is typed again
    let kept_as = match args.opt("store") {
        Some(s) => format!(" --store {s}"),
        None => String::new(),
    };
    let n: usize = n
        .parse()
        .map_err(|_| format!("{n:?} is not a proposal's number\n{CONFIRM_USAGE}"))?;
    let p = labels::get_in(dir, store, n)?;
    if p.status == labels::DROPPED {
        return Err(format!(
            "proposal {n} is no longer made: its drive, read again, did not show it (icarus data proposals lists the rest)"
        ));
    }
    let f = p
        .field()
        .map_err(|why| format!("proposal {n} is {}\n{why}", p.line()))?;
    let name = args.opt("name").map(str::trim).unwrap_or_default();
    if name.is_empty() {
        return Err(format!(
            "proposal {n} is {}\nto confirm it, type its name: icarus data confirm {set} {n} --name TEXT{kept_as}",
            p.line()
        ));
    }
    let (mul, div, add) = match &p.scaling {
        None => (1.0, 1.0, 0.0),
        Some(s) => labels::layout(s, &p.unit).ok_or_else(|| {
            format!(
                "Icarus does not have the scaling {s:?}: lay the value out with icarus data name"
            )
        })?,
    };
    let (folder, info) = own_set(root, set)?;
    if !capture::made_here(&info.source) {
        return Err(format!(
            "{set} {}: its files are not Icarus's to add a value to. Confirm it in a set made from a capture or a sweep \
             that asks for the same (icarus import buslog, icarus obd discover)",
            origin(&info.source)
        ));
    }
    // a set of a database's cannot take it, and one that is gone cannot either: then SET is as I say
    if !p.set.is_empty()
        && p.set != *set
        && own_set(root, &p.set).is_ok_and(|(_, i)| capture::made_here(&i.source))
    {
        return Err(format!(
            "proposal {n} was read with the set {}, not {set}: icarus data confirm {} {n} --name TEXT{kept_as}",
            p.set, p.set
        ));
    }
    let mut at: Vec<(std::path::PathBuf, ModuleDef, usize)> = Vec::new();
    let (files, unread) = module_files(&folder)?;
    for (path, m) in files {
        if m.module.label().eq_ignore_ascii_case(&f.module) {
            for (i, r) in m.requests.iter().enumerate() {
                if r.label().eq_ignore_ascii_case(&f.request) {
                    at.push((path.clone(), m.clone(), i));
                }
            }
        }
    }
    let (path, mut m, ri) = match at.len() {
        0 => {
            return Err(format!(
                "{set} does not ask {} for {}: confirm it in a set that does{}{}",
                f.module,
                f.request,
                if p.set.is_empty() || p.set == *set {
                    String::new()
                } else {
                    format!(" (it was read with {})", p.set)
                },
                unread_too(&unread)
            ))
        }
        1 => at.remove(0),
        _ => {
            return Err(format!(
                "{set} asks {} for {} in more than one place (by model year, or in several files): add the value by hand \
                 to the one you mean, then icarus data check FILE.toml",
                f.module, f.request
            ))
        }
    };
    let r = &m.requests[ri];
    let field = f.byte..f.byte + f.bytes;
    // the bytes a value covers, as `naming::named_bytes` counts them
    let covers = |v: &ValueDef| {
        let bits = v.bit as usize + v.bits as usize;
        v.byte..v.byte + bits.div_ceil(8).max(1)
    };
    // as the set is shown: a name kept beside its files is one too
    let (_, shown, _) = moddata::read_dir(&folder)?;
    if let Some(v) = shown
        .iter()
        .filter(|o| moddata::place(o) == moddata::place(&m))
        .flat_map(|o| &o.requests)
        .filter(|o| (o.service, o.ident) == (r.service, r.ident))
        .flat_map(|o| &o.values)
        .filter(|v| !capture::placeholder(v))
        .find(|v| covers(v).start < field.end && field.start < covers(v).end)
    {
        return Err(format!(
            "{} is named already in {set}: {} ({}){}",
            p.place,
            v.name,
            v.id,
            // the whole answer under one name, not laid out yet
            if v.kind == md::ValueKind::Hex && covers(v).len() > field.len() {
                format!(
                    "; it stands for {} bytes: give it its own first (icarus data name {set} {} {} --name TEXT --byte N \
                     --bits 8)",
                    covers(v).len(),
                    f.module,
                    v.id
                )
            } else {
                String::new()
            }
        ));
    }
    let known = r
        .values
        .iter()
        .map(|v| covers(v).end)
        .chain(r.min_len)
        .chain(r.samples_data()?.iter().map(Vec::len))
        .chain(r.sample_data()?.map(|d| d.len()))
        .max()
        .unwrap_or(0);
    if field.end > known {
        return Err(format!(
            "{set} knows {known} byte(s) of that answer, and {} is past them",
            p.place
        ));
    }
    let ids = |m: &ModuleDef| -> Vec<String> {
        let values = m.requests.iter().flat_map(|r| &r.values);
        values.map(|v| v.id.clone()).collect()
    };
    let mut taken = ids(&m);
    taken.extend(checked(moddata::place(&m)));
    for d in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let d = d.path();
        if d != folder && d.join("set.toml").is_file() {
            for (_, o) in module_files(&d)?.0 {
                if moddata::place(&o) == moddata::place(&m) {
                    taken.extend(ids(&o));
                }
            }
        }
    }
    let id = match args.opt("id") {
        Some(id) if taken.iter().any(|t| t.eq_ignore_ascii_case(id)) => {
            return Err(format!(
                "a value of {} is called {id} already, in a set or in the values checked on a vehicle, and a check goes by \
                 the ID alone: give another --id",
                f.module
            ))
        }
        Some(id) => id.to_string(),
        None => id_from(name, &taken),
    };
    let bits = u16::try_from(f.bytes * 8).map_err(|_| format!("{}: too many bytes", p.place))?;
    let mut v = ValueDef::new(&id, name, f.byte, bits);
    (v.mul, v.div, v.add, v.unit) = (mul, div, add, p.unit.clone());
    v.note = format!(
        "named by hand on {today}, laid out as Icarus proposed it ({}){}; not checked",
        p.what,
        if p.set.is_empty() || p.set == *set {
            String::new()
        } else {
            format!(" from reads with the set {}", p.set)
        }
    );
    let r = &mut m.requests[ri];
    r.min_len = r.min_len.max(Some(field.end));
    r.values.push(v);
    let (back, before) = write_module(&folder, &path, &mut m)?;
    let named = Named {
        set: set.clone(),
        path,
        module: back,
        request: ri,
        id,
        before,
    };
    let p = labels::confirm_in(dir, store, n, &format!("{today} as {} in {set}", named.id))
        .map_err(|x| {
            format!(
                "{} is written in {set}, but the proposal could not be marked confirmed: {x}",
                named.id
            )
        })?;
    Ok((p, named))
}

/// `icarus data confirm SET N --name TEXT [--id NEW_ID] [--store NAME]` (see `confirm_proposal`).
fn data_confirm(args: &Args) -> Result<(), String> {
    let root = moddata::user_dir().ok_or("no config folder")?;
    let dir = labels::proposals_dir().ok_or("no state folder with proposals")?;
    let (p, named) = confirm_proposal(&root, &dir, &moddata::checked_ids, args, &today())?;
    println!("{}", p.line());
    for e in &p.evidence {
        println!("      {e}");
    }
    if !p.set.is_empty() && p.set != named.set {
        println!(
            "note: it was read with the set {}, and goes in {} as you said: be sure both are of the same vehicle",
            p.set, named.set
        );
    }
    show_named(&named)
}

fn data_check(args: &Args, all: &[vehicles::Profile]) -> Result<(), String> {
    let [_, path] = args.pos.as_slice() else {
        return Err("usage: icarus data check FILE.toml [--make NAME]".into());
    };
    // the make decides whether a module of unknown kind may be asked (where its profile names no airbag module, not)
    let make = match args.opt("make") {
        Some(m) => vehicles::find(all, m)?.id.clone(),
        None => String::new(),
    };
    let text = std::fs::read_to_string(path).map_err(|x| format!("{path}: {x}"))?;
    let mut m = md::parse_module(&text, path)?;
    println!(
        "{path}: {} at {} (answers from {:X}), the file is well formed",
        m.module.name,
        m.module.label(),
        m.module.rx()
    );
    if let Err(why) = moddata::reachable(&m) {
        println!("  {why}");
    }
    let gates = moddata::Gates::new(all, std::slice::from_ref(&m), &make);
    let refused = moddata::gate(std::slice::from_mut(&mut m), &gates);
    for r in &m.requests {
        let bytes: Vec<String> = r.bytes().iter().map(|b| format!("{b:02X}")).collect();
        println!(
            "  would send {} to {:03X}{}: {} value(s), {} data byte(s) expected",
            bytes.join(" "),
            m.module.tx,
            match r.needs_session.as_deref().map(sessionread::opens) {
                Some(Ok(())) => " (only inside its session, for a vehicle with session reads on)",
                Some(Err(_)) => " (no: it needs a session Icarus never opens)",
                None => "",
            },
            r.values.len(),
            r.min_len.unwrap_or(0)
        );
    }
    for (w, why) in &refused {
        println!("  refused {w}: {why}");
    }
    Ok(())
}

use icarus_obd::vehicledata::choose;

/// The chosen set as used on this vehicle, its note (another make, or an unknown one) said on stderr.
fn on_vehicle(set: &Loaded, all: &[vehicles::Profile], make: Option<&str>) -> Loaded {
    let (set, note) = icarus_obd::vehicledata::on_vehicle(set, all, make);
    if let Some(n) = note {
        eprintln!("note: {n}");
    }
    set
}

/// A CSV column: (module, value id) and its heading; the modules behind one gateway each have their own.
type Column = ((moddata::Place, String), String);

/// The last reading of each (module, value id).
type Last = BTreeMap<(moddata::Place, String), moddata::Reading>;

/// The table's columns, fixed before the first pass so every row lines up with the header: every value of the chosen
/// modules that may be asked for (not those of a module not reachable yet, a request that needs a session or one for
/// other model years), so a value that first answers on a later pass already has its column.
fn columns(
    chosen: &[&ModuleDef],
    scope: &Scope,
    only: &dyn Fn(&ValueDef) -> bool,
    us: bool,
) -> Vec<Column> {
    let mut out: Vec<Column> = Vec::new();
    for m in chosen.iter().filter(|m| moddata::reachable(m).is_ok()) {
        for r in &m.requests {
            let for_year = r.years.is_empty()
                || match scope.year {
                    Some(y) => md::year_in(&r.years, y),
                    None => scope.all_years,
                };
            if r.needs_session.is_some() || !for_year {
                continue;
            }
            for v in r.values.iter().filter(|v| only(v)) {
                let k = (moddata::place(m), v.id.clone());
                if out.iter().any(|c| c.0 == k) {
                    continue;
                }
                let u = units::shown(&v.unit, 0.0, us).1;
                let unit = if u.is_empty() {
                    String::new()
                } else {
                    format!(" [{u}]")
                };
                out.push((k, format!("{} {}{unit}", m.module.label(), v.name)));
            }
        }
    }
    out
}

/// What one request's outcome does to the last readings: its values replace theirs; anything but "not due yet" clears
/// them, so a module that stopped answering, refused or failed shows an empty cell, never its last reading as if live.
fn note_outcome(last: &mut Last, m: &ModuleDef, r: &md::RequestDef, o: &Outcome) {
    match o {
        Outcome::Values(vs) => {
            for v in vs {
                last.insert((moddata::place(m), v.id.clone()), v.clone());
            }
        }
        Outcome::NotDue => {}
        _ => {
            for v in &r.values {
                last.remove(&(moddata::place(m), v.id.clone()));
            }
        }
    }
}

/// The CSV header line (without the line end).
fn csv_header(columns: &[Column]) -> String {
    std::iter::once("time_s".to_string())
        .chain(
            columns
                .iter()
                .map(|c| format!("\"{}\"", c.1.replace('"', "'"))),
        )
        .collect::<Vec<_>>()
        .join(",")
}

/// One row's cells, one per column: the number in the units shown, a state or text in quotes, empty for no reading.
fn row(columns: &[Column], last: &Last, us: bool) -> Vec<String> {
    columns
        .iter()
        .map(|(k, _)| match last.get(k) {
            Some(r) => match (&r.shown, r.number(us)) {
                (_, Some(x)) => format!("{x:.2}"),
                (Shown::NoReading, _) => String::new(),
                _ => format!("\"{}\"", r.text(us).replace('"', "'")),
            },
            None => String::new(),
        })
        .collect()
}

/// One `icarus obd data` reading run: what it reads and how it shows it.
struct Watch<'a> {
    set: &'a Loaded,
    chosen: Vec<&'a ModuleDef>,
    scope: Scope,
    only: &'a dyn Fn(&ValueDef) -> bool,
    us: bool,
    /// --every: passes this far apart until --count, Ctrl+C or a recording.
    every: Option<Duration>,
    count: Option<u64>,
    show_refused: bool,
    today: String,
    /// The set was chosen for this vehicle just now: the state is saved even if nothing else changes.
    new_set: bool,
    /// Session reads are switched on for this vehicle (ICA-189): requests that need the extended session are read inside
    /// it on the first pass (`sessionread`, which checks again before anything is sent).
    session_reads: bool,
    /// `--csv` with `--every` (ICA-180): the rows go to part files, the first the file named; one is closed once no
    /// module has answered for `drive::STOPPED_CLOSE` (the vehicle asleep), and the next begins when one answers again.
    /// None: the rows go to the `csv` given to `run`, one file.
    parts: Option<Parts<'a>>,
}

/// A part file of a watch: written a row at a time, each row flushed as it is written, synced when the part closes.
trait PartFile: Write {
    /// Flushed and synced to the disk: the part is done.
    fn sync(&mut self) -> std::io::Result<()>;
}

impl PartFile for std::io::BufWriter<std::fs::File> {
    fn sync(&mut self) -> std::io::Result<()> {
        self.flush()?;
        self.get_ref().sync_all()
    }
}

/// While a watch's file is closed for a silence (ICA-180), how often the modules that stopped answering are asked
/// again (seconds): a module three reads unanswered is otherwise asked nothing more in the run.
const ASK_AGAIN: f64 = 15.0;

/// Where a watch's rows go part by part (ICA-180), and the clock its stops are timed by.
struct Parts<'a> {
    /// Part `n` (from 1) opened: its file and its name, for what is said.
    open: &'a dyn Fn(u32) -> Result<(Box<dyn PartFile>, String), String>,
    /// Seconds from anywhere (the computer's clock; a test's counted one).
    clock: &'a dyn Fn() -> f64,
}

/// The file for part `n` of `--csv FILE`: the file itself first (replaced, as one pass's `--csv` is), then
/// `FILE-part2.csv` and on beside it, never over a file already there: a name taken (an earlier run's part) gets a
/// number (`FILE-part2-2.csv`), as a drive recording's part does.
fn csv_part(file: &str, n: u32) -> Result<(Box<dyn PartFile>, String), String> {
    let open = |name: &str, new: bool| {
        let mut o = std::fs::OpenOptions::new();
        o.write(true);
        if new {
            o.create_new(true);
        } else {
            o.create(true).truncate(true);
        }
        o.open(name)
    };
    if n == 1 {
        let f = open(file, false).map_err(|x| format!("{file}: {x}"))?;
        return Ok((Box::new(std::io::BufWriter::new(f)), file.to_string()));
    }
    let p = std::path::Path::new(file);
    let stem = p
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut k = 1;
    loop {
        let name = p
            .with_file_name(if k == 1 {
                format!("{stem}-part{n}.csv")
            } else {
                format!("{stem}-part{n}-{k}.csv")
            })
            .display()
            .to_string();
        match open(&name, true) {
            Ok(f) => return Ok((Box::new(std::io::BufWriter::new(f)), name)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && k < 100 => k += 1,
            Err(e) => return Err(format!("{name}: {e}")),
        }
    }
}

/// How a run ended.
#[derive(Debug, PartialEq)]
struct Ran {
    passes: u64,
    /// Why it stopped before it was done (Ctrl+C, a recording that owns the adapter), if it did.
    stopped: Option<String>,
}

impl Watch<'_> {
    /// The passes: the first printed in full, then (with --every or --csv) one row a pass. `save` keeps the vehicle's
    /// state: after the first pass, and at the end however it ends, Ctrl+C included. `wait` sleeps between passes.
    fn run(
        &self,
        link: &mut dyn Link,
        pacer: &mut Pacer,
        state: &mut State,
        save: &mut dyn FnMut(&State) -> Result<(), String>,
        mut csv: Option<&mut dyn Write>,
        wait: &dyn Fn(Duration),
    ) -> Result<Ran, String> {
        let us = self.us;
        let table = self.every.is_some() || csv.is_some();
        let columns = if table {
            columns(&self.chosen, &self.scope, self.only, us)
        } else {
            vec![]
        };
        let mut last = Last::new();
        let mut later = Vec::new();
        let mut changed = self.new_set;
        let start = Instant::now();
        let mut pass = 0u64;
        let mut stopped = None;
        // ICA-180, with `parts`: the part being written (None while closed for a silence), its number, since when no
        // module has answered; and a file that could not be written, which ends the run after the state is saved
        let mut part: Option<(Box<dyn PartFile>, String)> = None;
        let mut part_no = 0u32;
        let mut silent_since: Option<f64> = None;
        let mut looked = 0.0f64;
        let mut failed: Option<String> = None;
        'passes: loop {
            let t0 = Instant::now();
            let first = pass == 0;
            // whether any module gave values this pass (none: asleep, unless every request was not due)
            let (mut gave, mut asked) = (false, false);
            for m in &self.chosen {
                if let Err(why) = moddata::reachable(m) {
                    if first {
                        let why = why.trim_start_matches("not reachable yet: ");
                        later.push(format!("{}  {}: {why}", m.module.label(), m.module.name));
                    }
                    continue;
                }
                if let Some(why) = pacer.stopped() {
                    stopped = Some(why);
                    break 'passes;
                }
                let mut got = moddata::read_module(
                    link,
                    pacer,
                    &self.set.gates,
                    m,
                    &self.scope,
                    Some(self.only),
                );
                // ICA-189: with session reads switched on for this vehicle, the requests that need the extended session
                // are read inside it, on the first pass only (one session a module a run), the module put back after
                let mut notes = Vec::new();
                if first
                    && self.session_reads
                    && m.requests.iter().any(|r| r.needs_session.is_some())
                {
                    let s = sessionread::read_module(
                        link,
                        pacer,
                        &self.set.gates,
                        m,
                        &self.scope,
                        Some(self.only),
                    );
                    if !s.got.is_empty() {
                        got.retain(|(r, _)| r.needs_session.is_none());
                        got.extend(s.got);
                    }
                    notes = s.notes;
                }
                if first {
                    println!("\n{}  {}", m.module.label(), m.module.name);
                    if m.requests.is_empty() {
                        println!(
                            "   no data requests{}",
                            self.set
                                .gates
                                .identity_only(&m.module)
                                .map(|why| format!(" ({why})"))
                                .unwrap_or_default()
                        );
                    }
                }
                for (r, o) in &got {
                    gave |= matches!(o, Outcome::Values(_));
                    asked |= !matches!(o, Outcome::NotDue);
                    changed |= state.record(moddata::key(m, r), o, &self.today);
                    note_outcome(&mut last, m, r, o);
                    match o {
                        Outcome::Values(vs) if first => {
                            for v in vs {
                                let checked =
                                    if state.checked(moddata::place(m), r, &v.id).is_some() {
                                        "  (checked)"
                                    } else {
                                        ""
                                    };
                                println!("   {:<44} {}{checked}", v.name, v.text(us));
                            }
                        }
                        Outcome::Values(_) | Outcome::NotDue => {}
                        Outcome::Skipped(_) if first && !self.show_refused => {}
                        other if first => println!("   {}: {}", r.label(), other.describe()),
                        _ => {}
                    }
                }
                for n in &notes {
                    if n.starts_with("WARNING") {
                        eprintln!("{n}");
                    } else {
                        println!("   note: {n}");
                    }
                }
            }
            if first {
                if !later.is_empty() {
                    println!("\nNot reachable yet:\n  {}", later.join("\n  "));
                }
                if self.show_refused && !self.set.refused.is_empty() {
                    println!("\nRefused by Icarus's gates when the set was loaded:");
                    for (w, why) in &self.set.refused {
                        println!("  {w}: {why}");
                    }
                }
                if !self.set.set.source.attribution.is_empty() {
                    println!("\n{}", self.set.set.source.attribution);
                }
                if changed {
                    save(state)?;
                    changed = false;
                }
                if table {
                    let names: Vec<&str> = columns.iter().map(|c| c.1.as_str()).collect();
                    println!("\ntime_s, {}", names.join(", "));
                    if let Some(f) = csv.as_mut() {
                        if let Err(x) = writeln!(f, "{}", csv_header(&columns)) {
                            failed = Some(x.to_string());
                            break 'passes;
                        }
                    }
                }
            }
            if let Some(p) = &self.parts {
                // nothing answering (the vehicle asleep) closes the part once it has lasted STOPPED_CLOSE; a module
                // answering again begins the next. Engine speed is not asked: a key-on, engine-off watch of the doors
                // and locks goes on, and no request is added to the pass
                let now = (p.clock)();
                if !gave && asked {
                    let since = *silent_since.get_or_insert(now);
                    let after = icarus_obd::drive::STOPPED_CLOSE.as_secs_f64();
                    if now - since >= after {
                        if let Some((mut w, name)) = part.take() {
                            if let Err(x) = w.sync() {
                                failed = Some(format!("{name}: {x}"));
                                break 'passes;
                            }
                            println!(
                                "No module has answered for {after:.0} s: {name} is closed; the rows go on in a new file \
                                 when one answers again (each asked again every {ASK_AGAIN:.0} s)."
                            );
                            looked = now;
                        }
                    }
                }
                // closed for a silence, the modules a silence dropped are asked again now and then (the next pass)
                if part.is_none() && !first && now - looked >= ASK_AGAIN {
                    looked = now;
                    pacer.ask_again();
                }
                if gave {
                    silent_since = None;
                }
                if part.is_none() && (first || gave) {
                    part_no += 1;
                    let opened = (p.open)(part_no).and_then(|(mut w, name)| {
                        writeln!(w, "{}", csv_header(&columns))
                            .and_then(|_| w.flush())
                            .map_err(|x| format!("{name}: {x}"))?;
                        Ok((w, name))
                    });
                    match opened {
                        Ok((w, name)) => {
                            if part_no > 1 {
                                println!("A module answers again: the rows go on in {name}.");
                            }
                            part = Some((w, name));
                        }
                        Err(why) => {
                            failed = Some(why);
                            break 'passes;
                        }
                    }
                }
            }
            if table {
                let cells = row(&columns, &last, us);
                let t = format!("{:.2}", start.elapsed().as_secs_f64());
                println!("{t}, {}", cells.join(", "));
                if let Some(f) = csv.as_mut() {
                    if let Err(x) = writeln!(f, "{t},{}", cells.join(",")) {
                        failed = Some(x.to_string());
                        break 'passes;
                    }
                }
                // each row flushed as it is written, so a crash keeps every row before it
                if let Some((w, name)) = part.as_mut() {
                    if let Err(x) = writeln!(w, "{t},{}", cells.join(",")).and_then(|_| w.flush()) {
                        failed = Some(format!("{name}: {x}"));
                        break 'passes;
                    }
                }
            }
            pass += 1;
            let Some(every) = self.every else { break };
            if self.count.is_some_and(|c| pass >= c) {
                break;
            }
            if let Some(why) = pacer.stopped() {
                stopped = Some(why);
                break;
            }
            if let Some(rest) = every.checked_sub(t0.elapsed()) {
                wait(rest);
            }
        }
        if pass == 0 && !self.set.set.source.attribution.is_empty() {
            println!("\n{}", self.set.set.source.attribution);
        }
        if let Some((mut w, name)) = part.take() {
            if let Err(x) = w.sync() {
                failed.get_or_insert(format!("{name}: {x}"));
            }
        }
        // what the vehicle did is kept however the run ended, a file that could not be written included
        if changed || failed.is_some() {
            save(state)?;
        }
        if let Some(why) = failed {
            return Err(why);
        }
        match stopped {
            // stopped before anything was asked: that is an error (a recording owns the adapter)
            Some(why) if pacer.sent == 0 => Err(why),
            stopped => Ok(Ran {
                passes: pass,
                stopped,
            }),
        }
    }
}

/// `icarus obd data [MODULE...] --adapter A ...` and `icarus obd data --check MODULE VALUE_ID [--note TEXT]`.
/// What `obd data` and `obd suggest` start from: the link, the vehicle's model year, where its state is kept and the
/// state, and the set chosen for it (as used on this vehicle: its gates rebuilt for the make).
struct Opened {
    elm: Box<dyn Link>,
    /// The VIN as read (masked for a replayed capture), for what is kept under it.
    vin: Option<String>,
    year: Option<u16>,
    state_path: Option<std::path::PathBuf>,
    state: State,
    set: Loaded,
    new_set: bool,
}

fn open_set(args: &Args) -> Result<Opened, String> {
    let all = profiles();
    let mut elm = connect(args)?;
    let vin_s = j1979::vin(&mut elm).map_err(e)?;
    super::note_dropped(&mut elm);
    let vin = vin_s.as_deref();
    let year = match args.opt("year") {
        Some(y) => Some(y.parse::<u16>().map_err(|_| "--year needs a model year")?),
        None => garage::model_year(vin),
    };
    let make = match args.opt("make") {
        Some(m) => Some(vehicles::find(&all, m)?.id.clone()),
        None => vin
            .and_then(|v| vehicles::for_vin(&all, v))
            .map(|p| p.id.clone()),
    };
    let model = garage::model(vin);
    let state_path = moddata::state_path(vin)?;
    let mut state = match &state_path {
        Some(p) => State::load(p)?,
        None if icarus_obd::guest::on() => {
            eprintln!(
                "note: {}: what each request does is kept for this run only",
                icarus_obd::guest::SAID
            );
            State::default()
        }
        None if vin.is_some_and(icarus_obd::replay::vin_is_masked) => {
            eprintln!(
                "note: a replayed capture's VIN is masked, so what each request does is kept for this run only"
            );
            State::default()
        }
        None => {
            eprintln!(
                "note: the VIN could not be read, so what each request does is kept for this run only (never shared with \
                 another vehicle's)"
            );
            State::default()
        }
    };
    let user = moddata::user_dir();
    let (mut sets, problems) = moddata::load_all(user.as_deref(), &all);
    for p in problems {
        eprintln!("note: a module-data set was left out: {p}");
    }
    if let Some(n) = icarus_obd::obdb_get::add_stored(
        &mut sets,
        icarus_obd::obdb_get::dir().as_deref(),
        &all,
        make.as_deref(),
        year,
        model.as_deref(),
        vin,
    ) {
        eprintln!("note: {n}");
    }
    let set = choose(
        &sets,
        args.opt("set"),
        &state,
        make.as_deref(),
        year,
        model.as_deref(),
        vin,
    )?;
    // the airbag caution follows the vehicle's make, not only the set's
    let mut set = on_vehicle(set, &all, make.as_deref());
    // of a module with several files in the set (ICA-184), the one named with --variant is read this run, whatever its
    // identity says, and kept for the vehicle (not for a stand-in, nor where the state is kept nowhere)
    let mut run = Vec::new();
    if let Some(v) = args.opt("variant") {
        let (module, file) = v.split_once('=').ok_or(
            "--variant MODULE=FILE, a module's label and one of its files (700=700_708.toml)",
        )?;
        let m = set
            .variants
            .iter()
            .find(|m| m.module.label().eq_ignore_ascii_case(module) && m.file == file)
            .ok_or(format!(
                "{file} is not one of the files of module {module} in the set {} (icarus obd data names them)",
                set.set.name
            ))?;
        let at = moddata::place(m);
        run.push(moddata::VariantChoice {
            module: at.0,
            ext: at.1,
            file: file.to_string(),
            chosen: today(),
            over_identity: false,
        });
    }
    let picked = set.pick_variants(&mut *elm, &state, &run);
    // kept for the vehicle (not for a stand-in), marked as chosen over the identity where it went against the one file
    // the identity matched, so it holds over it from then on
    let chose = !run.is_empty() && elm.stand_in().is_none();
    if chose {
        for c in &run {
            let at = (c.module, c.ext);
            state.choose_variant(at, &c.file, &today(), picked.overridden.contains(&at));
        }
    }
    for n in picked.notes {
        eprintln!("note: {n}");
    }
    for a in &picked.asks {
        eprintln!(
            "note: {}: choose one with --variant {}=FILE (or on the window's Modules page)",
            a.words(),
            a.label
        );
    }
    let new_set = chose || state.set.as_deref() != Some(set.set.name.as_str());
    state.set = Some(set.set.name.clone());
    Ok(Opened {
        vin: vin_s.clone(),
        elm,
        year,
        state_path,
        state,
        set,
        new_set,
    })
}

/// The modules named on the command line ("701", or "750.2A" behind an extended address), or every one with requests.
fn chosen_modules<'s>(set: &'s Loaded, pos: &[String]) -> Result<Vec<&'s ModuleDef>, String> {
    if pos.is_empty() {
        return Ok(set
            .modules
            .iter()
            .filter(|m| !m.requests.is_empty())
            .collect());
    }
    pos.iter().map(|p| named_module(set, p)).collect()
}

/// The module named `p` in `set`: by its label ("701", "750.2A" behind an extended address), else by its request ID.
fn named_module<'s>(set: &'s Loaded, p: &str) -> Result<&'s ModuleDef, String> {
    // of a module with several files in the set, the one picked for the vehicle (the one with requests)
    let labeled = |m: &&ModuleDef| m.module.label().eq_ignore_ascii_case(p);
    if let Some(m) = set
        .modules
        .iter()
        .filter(labeled)
        .find(|m| !m.requests.is_empty())
        .or_else(|| set.modules.iter().find(labeled))
    {
        return Ok(m);
    }
    let missing = |what: String| {
        format!(
            "{} has no module {what} (icarus data {} lists them)",
            set.set.name, set.set.name
        )
    };
    // a module behind a gateway that the set does not have: its name is right all the same
    if let Some((id, address)) = p.split_once('.') {
        if let (Ok(tx), Ok(ext)) = (hex_id(id), u8::from_str_radix(address, 16)) {
            return Err(missing(format!("{tx:03X}.{ext:02X}")));
        }
    }
    let tx = hex_id(p)?;
    set.module(tx).ok_or_else(|| missing(format!("{tx:03X}")))
}

/// `icarus obd suggest [MODULE...] [--seconds N] [--set SET]` (ICA-7, ICA-128, `naming`): the standard values and the
/// set's requests read in turn, then what the bytes no definition names follow; the run's timed reads kept in the
/// vehicle's Logs folder. With `--from FILE...` (`from`), the same from those files (runs kept so, or a capture's
/// transcript CSV) with no adapter. Guesses to check; nothing is named.
pub fn obd_suggest(args: &Args, from: &[String]) -> Result<(), String> {
    if !from.is_empty() {
        return suggest_from(args, from);
    }
    let mut o = open_set(args)?;
    let secs = args
        .opt("seconds")
        .map(|v| v.parse::<f64>().map_err(|_| "--seconds needs a number"))
        .transpose()?
        .unwrap_or(60.0);
    let modules: Vec<ModuleDef> = chosen_modules(&o.set, &args.pos)?
        .into_iter()
        .cloned()
        .collect();
    let scope = Scope {
        year: o.year,
        all_years: args.opt("all-years").is_some(),
        refused_before: o.state.refused_keys(),
        retry: args.opt("all").is_some(),
        ..Default::default()
    };
    // however it is stopped (Ctrl+C, a kill, the terminal closed), the reads so far are kept
    actuator::catch_interrupt();
    actuator::catch_terminate();
    actuator::catch_hangup();
    println!(
        "Reading the standard values and {} module(s) of set {} in turn for {secs} s (Ctrl+C stops early). Keep the engine \
         running; values that rise and fall (rev it, or drive) are what can be matched. To name what changes with \
         something done, type what you are doing as you do it (\"driver door open\") and press Enter: each line is a mark \
         (Enter alone: \"mark 1\", \"mark 2\"...); do each thing twice or more.",
        modules.len(),
        o.set.set.name
    );
    // each line typed is a mark, timed when Enter was pressed
    let (tx, rx) = std::sync::mpsc::channel::<(Instant, String)>();
    std::thread::spawn(move || {
        let mut n = 0;
        for line in std::io::stdin().lines() {
            let Ok(line) = line else { break };
            n += 1;
            let said: String = line
                .trim()
                .chars()
                .filter(|c| !c.is_control())
                .take(60)
                .collect();
            let name = if said.is_empty() {
                format!("mark {n}")
            } else {
                said
            };
            if tx.send((Instant::now(), name)).is_err() {
                break;
            }
        }
    });
    let stand_in = icarus_obd::link::Link::stand_in(&o.elm).is_some();
    let got = naming::sample(
        &mut o.elm,
        &mut Pacer::real(stand_in),
        &o.set.gates,
        &modules,
        &scope,
        naming::PIDS,
        &Instant::now,
        &mut |t| t >= secs || actuator::interrupted(),
        &mut || rx.try_iter().collect(),
    );
    let sessions = [got.session];
    let reads: usize = sessions[0].unknown.iter().map(|u| u.reads.len()).sum();
    println!(
        "{} pass(es): {} standard value(s), {} request(s) with unnamed bytes ({reads} answers).",
        got.passes,
        sessions[0]
            .standard
            .iter()
            .filter(|s| !s.reads.is_empty())
            .count(),
        sessions[0].unknown.len()
    );
    show_found(&sessions);
    for (what, why) in &got.left_out {
        println!("  not read: {what}: {why}");
    }
    let text = naming::reads_text(&sessions[0], &o.set.set.name);
    match naming::keep(o.vin.as_deref(), &text) {
        Ok(naming::Kept::File(p)) => println!(
            "This run's timed reads: {} (icarus obd suggest --from FILE... compares them again, with other runs, no \
             adapter needed)",
            p.display()
        ),
        Ok(naming::Kept::Not(why)) => println!("This run's timed reads are not kept: {why}."),
        Err(x) => eprintln!("note: this run's timed reads were not kept: {x}"),
    }
    Ok(())
}

/// `icarus obd suggest [MODULE...] --from FILE... [--set SET]`: the runs in the files named, pooled, with no adapter.
/// `--set` names the bytes the set's values already cover (a file of timed reads keeps its own).
fn suggest_from(args: &Args, files: &[String]) -> Result<(), String> {
    if args.opt("adapter").is_some() {
        return Err("--from compares files and asks no adapter: leave out --adapter".into());
    }
    let mut sessions = Vec::new();
    for f in files {
        let r = naming::read_file(std::path::Path::new(f)).map_err(|x| format!("{f}: {x}"))?;
        let s = &r.session;
        println!(
            "{f}: {} read(s) of {} standard value(s), {} answer(s) to {} request(s), {} mark(s){}",
            s.standard.iter().map(|x| x.reads.len()).sum::<usize>(),
            s.standard.len(),
            s.unknown.iter().map(|u| u.reads.len()).sum::<usize>(),
            s.unknown.len(),
            s.marks.len(),
            if r.skipped > 0 {
                format!(" ({} line(s) of nothing compared passed over)", r.skipped)
            } else {
                String::new()
            }
        );
        sessions.push(r.session);
    }
    if let Some(name) = args.opt("set") {
        let set = moddata::load_set(name, moddata::user_dir().as_deref(), &profiles())?;
        for u in sessions.iter_mut().flat_map(|s| &mut s.unknown) {
            let r = set
                .modules
                .iter()
                .filter(|m| m.module.label().eq_ignore_ascii_case(&u.module))
                .flat_map(|m| &m.requests)
                .find(|r| r.label() == u.request);
            if let Some(r) = r {
                u.named.extend(naming::named_bytes(r));
            }
        }
    }
    if !args.pos.is_empty() {
        for s in &mut sessions {
            s.unknown
                .retain(|u| args.pos.iter().any(|p| p.eq_ignore_ascii_case(&u.module)));
        }
    }
    show_found(&sessions);
    Ok(())
}

/// What `naming::suggest` finds over `sessions`, as `obd suggest` says it.
fn show_found(sessions: &[naming::Session]) {
    let found = naming::suggest(sessions);
    if found.suggestions.is_empty() && found.sets.is_empty() {
        println!(
            "Nothing follows a standard value closely enough (r {} or more over {} reads), and no byte is one as J1979 \
             scales it. A longer run, with the values moving, may find more; so may runs compared together (--from).",
            naming::MIN_R,
            naming::MIN_READS
        );
    }
    if !found.suggestions.is_empty() {
        println!("Suggestions (guesses to check, not written anywhere; how strong each is said with it):");
        for f in &found.suggestions {
            println!("  {}", f.text(units::us_customary()));
        }
    }
    if !found.sets.is_empty() {
        println!("Guessed sets (never named by themselves):");
        for s in &found.sets {
            println!("  {}", s.text());
        }
    }
    if !found.suggestions.is_empty() || !found.sets.is_empty() {
        println!(
            "To name one: icarus data name SET MODULE VALUE_ID --name TEXT --byte N --bits 8|16 [--signed] \
             [--low-byte-first] [--mul X] [--add Y] [--unit U]"
        );
    }
    let us = units::us_customary();
    if !found.still.is_empty() {
        println!(
            "Left out of matching by how they move (rev it, drive, or let it warm up while reading):"
        );
        for s in &found.still {
            println!("  {}", s.text(us));
        }
    }
    if !found.classes.is_empty() {
        println!("The bytes nothing was matched to:");
        for c in &found.classes {
            println!(
                "  {} {}: {}",
                c.module,
                c.request,
                naming::classes_text(&c.bytes)
            );
        }
    }
    for s in sessions.iter().filter(|s| !s.marks.is_empty()) {
        let by_marks = naming::suggest_marks(&s.unknown, &s.marks, &found);
        println!("{} mark(s).", s.marks.len());
        if by_marks.is_empty() {
            println!(
                "Nothing changed near every mark of a name and at no other time (a change counts from {} s before a mark \
                 to {} s after).",
                naming::MARK_BEFORE,
                naming::MARK_AFTER
            );
        } else {
            println!("Changed with the marks (guesses to check, not written anywhere):");
            for f in &by_marks {
                println!("  {}", f.text());
            }
        }
    }
}

pub fn obd_data(args: &Args) -> Result<(), String> {
    let Opened {
        mut elm,
        vin,
        year,
        state_path,
        mut state,
        set,
        new_set,
    } = open_set(args)?;
    let set = &set;
    let mut save = |st: &State| match &state_path {
        Some(p) => st.save(p),
        None => Ok(()),
    };
    if args.opt("check").is_some() {
        let [module, id] = args.pos.as_slice() else {
            return Err(
                "usage: icarus obd data --check MODULE VALUE_ID [--note TEXT] --adapter A".into(),
            );
        };
        let Some(path) = &state_path else {
            return Err(
                "the VIN could not be read, so there is no vehicle folder to keep the check in"
                    .into(),
            );
        };
        // behind a gateway the module is named with its address byte ("750.2A"): its checks are its own
        let m = named_module(set, module)?;
        let label = m.module.label();
        let (r, v) = m
            .requests
            .iter()
            .flat_map(|r| r.values.iter().map(move |v| (r, v)))
            .find(|(_, v)| v.id.eq_ignore_ascii_case(id))
            .ok_or(format!(
                "{label} has no value {id} (icarus data {} --module {:X})",
                set.set.name, m.module.tx
            ))?;
        state.check(moddata::place(m), r, &v.id, args.opt("note"), &today());
        state.save(path)?;
        println!(
            "{label} {} ({}) marked as checked on this vehicle ({})",
            v.id,
            v.name,
            path.display()
        );
        return Ok(());
    }
    let chosen = chosen_modules(set, &args.pos)?;
    let us = units::us_customary();
    println!(
        "Module data: set {} ({}){}",
        set.set.name,
        set.set.source.from,
        year.map(|y| format!(", model year {y}"))
            .unwrap_or_default()
    );
    // ICA-189: switched on for this vehicle (icarus garage session-reads VIN on), never in a read-only or guest session
    let session_reads = vin.as_deref().is_some_and(sessionread::on_for)
        && !icarus_obd::lock::session_read_only()
        && chosen
            .iter()
            .any(|m| m.requests.iter().any(|r| r.needs_session.is_some()));
    if session_reads {
        println!(
            "Session reads are on for this vehicle: requests that need the extended session (10 03) are read inside it \
             on the first pass, and each module is put back in its default session (10 01) after."
        );
    }
    let find = args.opt("find").map(str::to_lowercase);
    // the values of a request looked for by its number
    let by_number: std::collections::BTreeSet<&str> = chosen
        .iter()
        .flat_map(|m| &m.requests)
        .filter(|r| find.as_ref().is_some_and(|f| names_request(r, f)))
        .flat_map(|r| r.values.iter().map(|v| v.id.as_str()))
        .collect();
    let only = |v: &ValueDef| match &find {
        Some(f) => {
            by_number.contains(v.id.as_str())
                || [&v.id, &v.name, &v.path]
                    .iter()
                    .any(|t| t.to_lowercase().contains(f))
        }
        None => !v.hidden,
    };
    let every = args
        .opt("every")
        .map(|v| v.parse::<u64>().map_err(|_| "--every needs milliseconds"))
        .transpose()?
        .map(Duration::from_millis);
    let count = args
        .opt("count")
        .map(|v| v.parse::<u64>().map_err(|_| "--count needs a number"))
        .transpose()?;
    if every.is_some() {
        actuator::catch_interrupt();
    } else if session_reads {
        // ICA-189 review: a Ctrl+C while a module is in the extended session only marks the run interrupted, so the
        // pacer stops the reads and the module is put back (10 01) before the program ends; a second Ctrl+C ends it
        // as always
        actuator::catch_interrupt_once();
    }
    // ICA-180: watched over time (--every), the file is closed once the engine has been stopped a while and a new one
    // begins beside it when it runs again; one pass writes the one file
    let file = args.opt("csv").map(str::to_string);
    let open_part = |n: u32| csv_part(file.as_deref().unwrap_or_default(), n);
    let t0 = Instant::now();
    let clock = || t0.elapsed().as_secs_f64();
    let parts = (every.is_some() && file.is_some()).then_some(Parts {
        open: &open_part,
        clock: &clock,
    });
    let mut csv = file
        .as_deref()
        .filter(|_| parts.is_none())
        .map(|p| std::fs::File::create(p).map_err(|x| format!("{p}: {x}")))
        .transpose()?;
    let watch = Watch {
        set,
        chosen,
        scope: Scope {
            year,
            all_years: args.opt("all-years").is_some(),
            refused_before: state.refused_keys(),
            retry: args.opt("all").is_some(),
            ..Default::default()
        },
        only: &only,
        us,
        every,
        count,
        show_refused: args.opt("refused").is_some(),
        today: today(),
        new_set,
        session_reads,
        parts,
    };
    let stand_in = icarus_obd::link::Link::stand_in(&elm).is_some();
    let ran = watch.run(
        &mut elm,
        &mut Pacer::real(stand_in),
        &mut state,
        &mut save,
        csv.as_mut().map(|f| f as &mut dyn Write),
        &std::thread::sleep,
    )?;
    if let Some(why) = ran.stopped {
        eprintln!(
            "{why}: stopped after {} pass(es); what the vehicle did is saved",
            ran.passes
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use icarus_obd::elm::Elm;
    use icarus_obd::sim::{SimCar, VIN};
    use std::cell::Cell;

    fn sim() -> Loaded {
        moddata::load_set("sim", None, &vehicles::builtin()).unwrap()
    }

    /// The sim set and a made-up user set for a Toyota "Truck".
    fn sets() -> Vec<Loaded> {
        let mut truck = sim();
        truck.set.name = "toy-truck".into();
        truck.set.models = vec!["Truck".into()];
        vec![sim(), truck]
    }

    fn sim_scope() -> Scope {
        Scope {
            year: Some(2025),
            ..Default::default()
        }
    }

    /// A set without the module asked for says so, also for one behind a gateway: its name is not called wrong.
    #[test]
    fn a_module_the_set_does_not_have_is_named_as_it_was_asked_for() {
        let set = sim();
        let why = |p: &str| named_module(&set, p).err().unwrap();
        assert!(why("750.2a").starts_with("sim has no module 750.2A ("));
        assert!(why("123").starts_with("sim has no module 123 ("));
        assert_eq!(why("tires"), "tires is not a module ID in hex");
        assert_eq!(why("750.tires"), "750.tires is not a module ID in hex");
    }

    #[test]
    fn the_simulated_set_is_never_chosen_for_another_vehicle() {
        let sets = sets();
        let none = State::default();
        let real = Some("JTEXAMPLE00000000");
        for vin in [None, real] {
            let e = choose(
                &sets,
                Some("sim"),
                &none,
                Some("toyota"),
                Some(2025),
                None,
                vin,
            )
            .unwrap_err();
            assert!(e.contains("never sent to another vehicle"), "{vin:?}: {e}");
            // nor because a state remembers it
            let remembered = State {
                set: Some("sim".into()),
                ..Default::default()
            };
            assert!(choose(
                &sets,
                None,
                &remembered,
                Some("toyota"),
                Some(2025),
                None,
                vin
            )
            .is_err());
        }
        let ok = |wanted, vin| {
            choose(
                &sets,
                wanted,
                &none,
                Some("toyota"),
                Some(2017),
                Some("Truck"),
                vin,
            )
            .unwrap()
            .set
            .name
            .clone()
        };
        assert_eq!(ok(Some("sim"), Some(VIN)), "sim");
        assert_eq!(ok(None, Some(VIN)), "sim");
        assert_eq!(ok(None, real), "toy-truck");
        assert_eq!(
            ok(Some("toy-truck"), None),
            "toy-truck",
            "--set works with the VIN unread"
        );
        // the model unknown: never guessed, and the message says how to tell it
        let e = choose(&sets, None, &none, Some("toyota"), Some(2017), None, real).unwrap_err();
        assert!(
            e.contains("model (name the vehicle") && e.contains("--set"),
            "{e}"
        );
        let e = choose(&sets, None, &none, None, None, None, None).unwrap_err();
        assert!(e.contains("make") && e.contains("model year"), "{e}");
    }

    #[test]
    fn the_columns_are_fixed_before_the_first_answer() {
        let set = sim();
        let chosen: Vec<&ModuleDef> = set.modules.iter().collect();
        let all = |_: &ValueDef| true;
        let cols = columns(&chosen, &sim_scope(), &all, true);
        let has = |id: &str| cols.iter().any(|c| c.0 .1 == id);
        assert!(has("SIM_ECT") && has("SIM_ATF") && has("SIM_ISC"));
        let ect = cols.iter().find(|c| c.0 .1 == "SIM_ECT").unwrap();
        assert_eq!(ect.1, "700 coolant temperature [°F]");
        // nothing for a request that is never sent: other years (1F04), a session (1F05)
        let never: Vec<&str> = set.modules[0].requests[3..5]
            .iter()
            .flat_map(|r| &r.values)
            .map(|v| v.id.as_str())
            .collect();
        assert!(
            !never.is_empty() && never.iter().all(|id| !has(id)),
            "{never:?}"
        );
        // --all-years with the year unknown takes 1F04's values too
        let any_year = Scope {
            all_years: true,
            ..Default::default()
        };
        assert!(columns(&chosen, &any_year, &all, true).len() > cols.len());
        assert!(csv_header(&cols).starts_with("time_s,\"700 coolant temperature [°F]\""));
    }

    #[test]
    fn a_reading_that_is_no_longer_live_is_cleared() {
        let set = sim();
        let m = &set.modules[0];
        let r = &m.requests[0];
        let all = |_: &ValueDef| true;
        let cols = columns(&[m], &sim_scope(), &all, false);
        let mut last = Last::new();
        let Outcome::Values(vs) =
            moddata::decode_all(r, &r.sample_data().unwrap().unwrap(), Some(2025))
        else {
            panic!()
        };
        note_outcome(&mut last, m, r, &Outcome::Values(vs));
        let ect = cols.iter().position(|c| c.0 .1 == "SIM_ECT").unwrap();
        assert_eq!(row(&cols, &last, false)[ect], "90.00");
        // not due: the reading stands
        note_outcome(&mut last, m, r, &Outcome::NotDue);
        assert_eq!(row(&cols, &last, false)[ect], "90.00");
        // anything else: an empty cell, never the old reading
        for o in [
            Outcome::Silent,
            Outcome::Refused(0x22),
            Outcome::Short(2),
            Outcome::Failed("garbled".into()),
            Outcome::Skipped("stopped answering".into()),
        ] {
            note_outcome(
                &mut last,
                m,
                r,
                &moddata::decode_all(r, &r.sample_data().unwrap().unwrap(), Some(2025)),
            );
            note_outcome(&mut last, m, r, &o);
            assert_eq!(row(&cols, &last, false)[ect], "", "{o:?}");
        }
        assert_eq!(row(&cols, &last, false).len(), cols.len());
    }

    /// A link that answers each request to one module with the next window of a script (an empty window: silence), and
    /// counts the requests.
    struct Script(Vec<Vec<u8>>, usize);
    impl Link for Script {
        fn request(
            &mut self,
            _: &[u8],
        ) -> Result<Vec<icarus_obd::elm::Answer>, icarus_obd::elm::ObdError> {
            unreachable!("module data never broadcasts")
        }
        fn request_to(
            &mut self,
            _: u32,
            rx: u32,
            _: &[u8],
        ) -> Result<Vec<icarus_obd::elm::Answer>, icarus_obd::elm::ObdError> {
            self.1 += 1;
            Ok(self
                .0
                .get(self.1 - 1)
                .filter(|d| !d.is_empty())
                .map(|d| {
                    vec![icarus_obd::elm::Answer {
                        from: format!("{rx:03X}"),
                        data: d.clone(),
                    }]
                })
                .unwrap_or_default())
        }
        fn protocol(&self) -> icarus_obd::elm::Protocol {
            icarus_obd::elm::Protocol::Can11At500
        }
        fn adapter(&self) -> String {
            "script".into()
        }
        fn voltage(&mut self) -> Option<f64> {
            None
        }
    }

    fn go() -> Option<String> {
        None
    }

    /// An OBDb-style import (with `--make toyota`): one module at 7A0 whose 22 4A01 has a layout for each range of model
    /// years, each with its own value id.
    fn layouts() -> Loaded {
        let cmd = |y: &str| {
            format!(
                r#"{{"hdr": "7A0", "cmd": {{"22": "4A01"}}, "filter": {y}, "signals": [{{"id": "A", "name": "A", "fmt": {{"len": 8}}}}]}}"#
            )
        };
        let json = format!(
            r#"{{"commands": [{}, {}]}}"#,
            cmd(r#"{"from": 2010, "to": 2012}"#),
            cmd(r#"{"from": 2013, "to": 2015}"#)
        );
        let imp = obdb::parse(
            &json,
            &obdb::Options {
                path: "Toy-Truck/signalsets/v3/default.json".into(),
                make: Some("toyota".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let profiles = vehicles::builtin();
        let mut modules = imp.modules;
        let set = imp.set.unwrap();
        let gates = moddata::Gates::new(&profiles, &modules, &set.make);
        let refused = moddata::gate(&mut modules, &gates);
        assert!(refused.is_empty(), "{refused:?}");
        Loaded {
            set,
            modules,
            refused,
            source: "test".into(),
            gates,
            variants: Vec::new(),
        }
    }

    #[test]
    fn one_request_with_several_year_layouts_clears_the_layout_that_was_read() {
        let set = layouts();
        let ids: Vec<&str> = set.modules[0]
            .requests
            .iter()
            .flat_map(|r| &r.values)
            .map(|v| v.id.as_str())
            .collect();
        assert_eq!(ids, vec!["A", "A_22_4A01"], "two layouts of one 22 4A01");
        let all = |_: &ValueDef| true;
        let mut w = watch(&set, &all, Some(Duration::ZERO), Some(3));
        w.scope.year = Some(2014);
        // a 2014 vehicle: the second layout answers, then the module goes quiet, then answers again
        let mut link = Script(
            vec![vec![0x62, 0x4A, 0x01, 7], vec![], vec![0x62, 0x4A, 0x01, 9]],
            0,
        );
        let mut csv: Vec<u8> = Vec::new();
        let mut state = State::default();
        w.run(
            &mut link,
            &mut Pacer::new(Instant::now, no_sleep, go),
            &mut state,
            &mut |_| Ok(()),
            Some(&mut csv),
            &|_| {},
        )
        .unwrap();
        assert_eq!(link.1, 3, "only the 2013-2015 layout is sent, once a pass");
        let text = String::from_utf8(csv).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            lines[0], "time_s,\"7A0 A\"",
            "one column: the layout for 2014"
        );
        let cell = |l: &str| l.split_once(',').unwrap().1.to_string();
        assert_eq!(cell(lines[1]), "7.00");
        assert_eq!(
            cell(lines[2]),
            "",
            "silent: an empty cell, never the last reading as if live"
        );
        assert_eq!(cell(lines[3]), "9.00");
        // the vehicle's state knows the request by its key, whichever layout answered
        assert!(state
            .requests
            .iter()
            .any(|r| r.ident == 0x4A01 && r.answered.is_some()));
    }

    #[test]
    fn a_set_for_another_make_does_not_ask_a_module_that_could_be_the_airbag_module() {
        // a Toyota set (Toyota's profile names its airbag module) with a module known only by its address
        let mut set = layouts();
        set.set.name = "toy-truck".into();
        assert!(set.modules[0].module.kind.is_empty());
        let sets = vec![set];
        let chosen = choose(
            &sets,
            Some("toy-truck"),
            &State::default(),
            Some("gm"),
            Some(2014),
            None,
            Some("1GEXAMPLE00000000"),
        )
        .unwrap();
        for make in [Some("gm"), None] {
            let on = on_vehicle(chosen, &vehicles::builtin(), make);
            assert!(
                on.modules[0].requests.is_empty(),
                "{make:?}: no data request kept"
            );
            assert!(
                on.refused
                    .iter()
                    .any(|(_, why)| why.contains("could be the airbag module")),
                "{make:?}: {:?}",
                on.refused
            );
            // and the run sends nothing to it, even handed the module
            let all = |_: &ValueDef| true;
            let mut w = watch(&on, &all, None, None);
            w.chosen = on.modules.iter().collect();
            w.scope.year = Some(2014);
            let mut link = Script(vec![vec![0x62, 0x4A, 0x01, 7]], 0);
            w.run(
                &mut link,
                &mut Pacer::new(Instant::now, no_sleep, go),
                &mut State::default(),
                &mut |_| Ok(()),
                None,
                &|_| {},
            )
            .unwrap();
            assert_eq!(link.1, 0, "{make:?}: nothing was sent");
        }
        // on a Toyota, as loaded
        let on = on_vehicle(chosen, &vehicles::builtin(), Some("toyota"));
        assert_eq!(on.modules[0].requests.len(), 2);
    }

    thread_local! {
        static STOP_AFTER: Cell<u32> = const { Cell::new(u32::MAX) };
        static ASKED: Cell<u32> = const { Cell::new(0) };
    }
    fn stop_after() -> Option<String> {
        let n = ASKED.with(|a| {
            a.set(a.get() + 1);
            a.get()
        });
        (n > STOP_AFTER.with(|s| s.get())).then(|| "stopped (Ctrl+C)".to_string())
    }
    fn no_sleep(_: Duration) {}

    fn watch<'a>(
        set: &'a Loaded,
        only: &'a dyn Fn(&ValueDef) -> bool,
        every: Option<Duration>,
        count: Option<u64>,
    ) -> Watch<'a> {
        Watch {
            set,
            chosen: set
                .modules
                .iter()
                .filter(|m| !m.requests.is_empty())
                .collect(),
            scope: sim_scope(),
            only,
            us: false,
            every,
            count,
            show_refused: false,
            today: "2026-11-14".into(),
            new_set: true,
            session_reads: false,
            parts: None,
        }
    }

    /// ICA-189 review: `icarus obd data`'s run with session reads on for the simulated vehicle reads 22 1F05 (refused
    /// outside the session) inside 10 03 and ends that module in 10 01; with them off nothing new is sent; and a stop
    /// (what Ctrl+C sets, through the pacer's stop, which `Pacer::real` asks `actuator::interrupted` for) once the session
    /// is open still ends it in 10 01. The real SIGINT flag is not raised here: it is one for the whole test process, and
    /// would stop every other test's pacer.
    #[test]
    fn a_watch_with_session_reads_reads_inside_the_session_and_ends_in_10_01() {
        let set = sim();
        let session = |v: &ValueDef| v.id == "SIM_SESSION";
        let to_700 = |elm: &mut Elm| -> Vec<Vec<u8>> {
            elm.take_sent()
                .into_iter()
                .filter(|(_, h, _)| *h == 0x700)
                .map(|(_, _, d)| d)
                .collect()
        };
        let run = |w: &Watch, elm: &mut Elm, stop: fn() -> Option<String>| {
            w.run(
                elm,
                &mut Pacer::new(Instant::now, no_sleep, stop),
                &mut State::default(),
                &mut |_| Ok(()),
                None,
                &|_| {},
            )
        };
        // on
        sessionread::switch_for_test(&[VIN]);
        STOP_AFTER.with(|s| s.set(u32::MAX));
        let mut w = watch(&set, &session, None, None);
        w.session_reads = true;
        let mut elm = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
        elm.take_sent();
        let ran = run(&w, &mut elm, stop_after).unwrap();
        assert_eq!(ran.stopped, None);
        let sent = to_700(&mut elm);
        assert_eq!(sent.first(), Some(&vec![0x10, 0x03]), "{sent:02X?}");
        assert!(sent.contains(&vec![0x22, 0x1F, 0x05]), "{sent:02X?}");
        assert_eq!(sent.last(), Some(&vec![0x10, 0x01]), "{sent:02X?}");
        assert!(!sent.iter().any(|d| d.starts_with(&[0x10, 0x02])));
        // off (the run's flag), and switched on for no vehicle: nothing new
        for (flag, vins) in [(false, &[VIN][..]), (true, &[][..])] {
            sessionread::switch_for_test(vins);
            let mut w = watch(&set, &session, None, None);
            w.session_reads = flag;
            let mut elm = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
            elm.take_sent();
            run(&w, &mut elm, stop_after).unwrap();
            let sent = to_700(&mut elm);
            assert!(
                !sent
                    .iter()
                    .any(|d| d[0] == 0x10 || d == &[0x22, 0x1F, 0x05]),
                "{flag}: {sent:02X?}"
            );
        }
        // a stop once the session is open: the run says it stopped, and the module is back in 10 01 (the run's check
        // before module 700 is the first ask, the session's before its read the second)
        sessionread::switch_for_test(&[VIN]);
        STOP_AFTER.with(|s| s.set(1));
        ASKED.with(|a| a.set(0));
        let mut w = watch(&set, &session, None, None);
        w.session_reads = true;
        let mut elm = Elm::connect(Box::new(SimCar::engine_off())).unwrap();
        elm.take_sent();
        // (stopped before any data read went, the run says so as an error, as a stop before anything is asked does)
        match run(&w, &mut elm, stop_after) {
            Ok(ran) => assert!(ran.stopped.is_some(), "{ran:?}"),
            Err(why) => assert!(why.contains("Ctrl+C"), "{why}"),
        }
        let sent = to_700(&mut elm);
        assert_eq!(sent, [vec![0x10, 0x03], vec![0x10, 0x01]], "{sent:02X?}");
        STOP_AFTER.with(|s| s.set(u32::MAX));
        sessionread::switch_for_test(&[]);
    }

    /// Fields of a CSV line, quotes respected.
    fn fields(l: &str) -> usize {
        let mut quoted = false;
        1 + l
            .chars()
            .filter(|c| {
                if *c == '"' {
                    quoted = !quoted;
                }
                *c == ',' && !quoted
            })
            .count()
    }

    #[test]
    fn every_csv_row_lines_up_with_the_header() {
        STOP_AFTER.with(|s| s.set(u32::MAX));
        let set = sim();
        let all = |_: &ValueDef| true;
        let w = watch(&set, &all, Some(Duration::ZERO), Some(3));
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        let mut csv: Vec<u8> = Vec::new();
        let mut saved = 0;
        let ran = w
            .run(
                &mut elm,
                &mut Pacer::new(Instant::now, no_sleep, stop_after),
                &mut State::default(),
                &mut |_| {
                    saved += 1;
                    Ok(())
                },
                Some(&mut csv),
                &|_| {},
            )
            .unwrap();
        assert_eq!(
            ran,
            Ran {
                passes: 3,
                stopped: None
            }
        );
        let text = String::from_utf8(csv).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 4, "{text}");
        let n = fields(lines[0]);
        assert!(n > 5);
        for l in &lines[1..] {
            assert_eq!(fields(l), n, "{l}");
        }
        assert!(saved >= 1);
    }

    /// A part file kept in memory, shared with the test.
    struct Kept(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl Write for Kept {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl PartFile for Kept {
        fn sync(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// The simulated vehicle, engine off (the key on), behind a port that answers NO DATA to every request to the
    /// vehicle while the counted clock is in `asleep`, and keeps every request sent.
    struct Sleepy {
        car: SimCar,
        said: std::collections::VecDeque<u8>,
        clock: std::sync::Arc<std::sync::Mutex<f64>>,
        asleep: std::ops::Range<f64>,
        /// What it says while asleep: NO DATA, or a key off's CAN ERROR.
        says: &'static [u8],
        sent: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    }
    impl icarus_obd::port::Port for Sleepy {
        fn send(&mut self, data: &[u8]) -> std::io::Result<()> {
            let line: String = data
                .iter()
                .map(|b| *b as char)
                .filter(|c| !c.is_whitespace())
                .collect::<String>()
                .to_uppercase();
            self.sent.lock().unwrap().push(line.clone());
            if !line.starts_with("AT") && self.asleep.contains(&*self.clock.lock().unwrap()) {
                self.said.extend(self.says.iter());
                return Ok(());
            }
            self.car.send(data)
        }
        fn recv(&mut self, buf: &mut [u8], timeout: Duration) -> std::io::Result<usize> {
            if self.said.is_empty() {
                return self.car.recv(buf, timeout);
            }
            let n = buf.len().min(self.said.len());
            for (b, s) in buf.iter_mut().zip(self.said.drain(..n)) {
                *b = s;
            }
            Ok(n)
        }
    }

    /// ICA-180 (review): `obd data --every --csv` closes its file only once no module has answered for 30 s, never
    /// for the engine being off: a key-on, engine-off watch (0 rpm) keeps its file, so a door or lock toggled then is
    /// kept. Asleep from 20 s to 70 s: the file is closed 30 s in, nothing written while closed, and a second begins
    /// when the modules answer again, each with the header. No engine speed request (01 0C) is added to the passes. A
    /// pass a second on a counted clock (moved by the waits between passes).
    #[test]
    fn a_silence_closes_the_csv_and_an_answer_begins_the_next() {
        use std::sync::{Arc, Mutex};
        STOP_AFTER.with(|s| s.set(u32::MAX));
        let set = sim();
        let all = |_: &ValueDef| true;
        let clock = Arc::new(Mutex::new(0.0f64));
        let sent: Arc<Mutex<Vec<String>>> = Default::default();
        let mut elm = Elm::connect(Box::new(Sleepy {
            car: SimCar::engine_off(),
            said: Default::default(),
            clock: clock.clone(),
            asleep: 20.0..70.0,
            says: b"NO DATA\r\r>",
            sent: sent.clone(),
        }))
        .unwrap();
        sent.lock().unwrap().clear();
        type File = Arc<Mutex<Vec<u8>>>;
        let files: Arc<Mutex<Vec<File>>> = Default::default();
        let f = files.clone();
        let open = move |n: u32| -> Result<(Box<dyn PartFile>, String), String> {
            let buf = Arc::new(Mutex::new(Vec::new()));
            f.lock().unwrap().push(buf.clone());
            Ok((Box::new(Kept(buf)), format!("doors-part{n}.csv")))
        };
        let c = clock.clone();
        let now = move || *c.lock().unwrap();
        // a long --every, so a wait always comes (a slow pass never skips one): the clock is the test's
        let mut w = watch(&set, &all, Some(Duration::from_secs(60)), Some(100));
        w.parts = Some(Parts {
            open: &open,
            clock: &now,
        });
        let c = clock.clone();
        w.run(
            &mut elm,
            &mut Pacer::new(Instant::now, no_sleep, stop_after),
            &mut State::default(),
            &mut |_| Ok(()),
            None,
            &move |_| *c.lock().unwrap() += 1.0,
        )
        .unwrap();
        let files = files.lock().unwrap();
        assert_eq!(files.len(), 2, "two files");
        let text: Vec<String> = files
            .iter()
            .map(|b| String::from_utf8(b.lock().unwrap().clone()).unwrap())
            .collect();
        let rows = |t: &str| t.lines().count() - 1;
        for t in &text {
            assert!(t.starts_with("time_s,"), "each part has the header: {t}");
        }
        // the first: 0 s to the close 30 s into the silence (20 s to 50 s); the modules asked again every 15 s from
        // the close, at 65 s (still asleep) and 80 s: the second from the pass after, 81 s, to the 100th pass
        assert_eq!(rows(&text[0]), 50, "{}", text[0]);
        assert_eq!(rows(&text[1]), 19, "{}", text[1]);
        assert!(
            !sent.lock().unwrap().iter().any(|l| l == "010C"),
            "no engine speed request"
        );
    }

    /// ICA-180 (second review): a key off that answers CAN ERROR all night is no answer, not a failure: the modules are
    /// not dropped for good, and the watch goes on in a second file when they answer again.
    #[test]
    fn a_key_off_that_answers_can_error_resumes() {
        use std::sync::{Arc, Mutex};
        STOP_AFTER.with(|s| s.set(u32::MAX));
        let set = sim();
        let all = |_: &ValueDef| true;
        let clock = Arc::new(Mutex::new(0.0f64));
        let mut elm = Elm::connect(Box::new(Sleepy {
            car: SimCar::engine_off(),
            said: Default::default(),
            clock: clock.clone(),
            asleep: 10.0..400.0,
            says: b"CAN ERROR\r\r>",
            sent: Default::default(),
        }))
        .unwrap();
        let opened = std::cell::Cell::new(0);
        let open = |_: u32| -> Result<(Box<dyn PartFile>, String), String> {
            opened.set(opened.get() + 1);
            Ok((Box::new(Kept(Default::default())), "doors.csv".into()))
        };
        let c = clock.clone();
        let now = move || *c.lock().unwrap();
        let mut w = watch(&set, &all, Some(Duration::from_secs(60)), Some(420));
        w.parts = Some(Parts {
            open: &open,
            clock: &now,
        });
        let c = clock.clone();
        w.run(
            &mut elm,
            &mut Pacer::new(Instant::now, no_sleep, stop_after),
            &mut State::default(),
            &mut |_| Ok(()),
            None,
            &move |_| *c.lock().unwrap() += 1.0,
        )
        .unwrap();
        assert_eq!(
            opened.get(),
            2,
            "a second file once the modules answer again"
        );
    }

    /// ICA-180 (review): a part's name already taken (an earlier run's `FILE-part2.csv`) gets a number, never an error
    /// mid-drive; and a part that cannot be opened ends the watch with the reason, the state saved first.
    #[test]
    fn a_part_takes_the_next_free_name_and_a_failure_still_saves() {
        let dir = icarus_obd::TestDir::new("data-parts");
        let file = dir.join("doors.csv").display().to_string();
        std::fs::write(dir.join("doors-part2.csv"), "an earlier run's\n").unwrap();
        let (_, name) = csv_part(&file, 2).unwrap();
        assert!(name.ends_with("doors-part2-2.csv"), "{name}");
        assert_eq!(
            std::fs::read_to_string(dir.join("doors-part2.csv")).unwrap(),
            "an earlier run's\n"
        );
        std::fs::remove_dir_all(&dir).unwrap();
        // the second part cannot be opened: the run ends with why, and the state was saved after it
        use std::sync::{Arc, Mutex};
        STOP_AFTER.with(|s| s.set(u32::MAX));
        let set = sim();
        let all = |_: &ValueDef| true;
        let clock = Arc::new(Mutex::new(0.0f64));
        let mut elm = Elm::connect(Box::new(Sleepy {
            car: SimCar::engine_off(),
            said: Default::default(),
            clock: clock.clone(),
            asleep: 5.0..40.0,
            says: b"NO DATA\r\r>",
            sent: Default::default(),
        }))
        .unwrap();
        let refused = std::cell::Cell::new(false);
        let open = |n: u32| -> Result<(Box<dyn PartFile>, String), String> {
            if n > 1 {
                refused.set(true);
                return Err("doors-part2.csv: the disk is full".into());
            }
            Ok((Box::new(Kept(Default::default())), "doors.csv".into()))
        };
        let c = clock.clone();
        let now = move || *c.lock().unwrap();
        let mut w = watch(&set, &all, Some(Duration::from_secs(60)), Some(60));
        w.parts = Some(Parts {
            open: &open,
            clock: &now,
        });
        let saved_after = std::cell::Cell::new(false);
        let c = clock.clone();
        let why = w
            .run(
                &mut elm,
                &mut Pacer::new(Instant::now, no_sleep, stop_after),
                &mut State::default(),
                &mut |_| {
                    saved_after.set(refused.get());
                    Ok(())
                },
                None,
                &move |_| *c.lock().unwrap() += 1.0,
            )
            .unwrap_err();
        assert!(why.contains("the disk is full"), "{why}");
        assert!(saved_after.get(), "the state saved after the failure");
    }

    #[test]
    fn ctrl_c_ends_the_watch_and_keeps_what_was_learned() {
        let set = sim();
        let all = |_: &ValueDef| true;
        let w = watch(&set, &all, Some(Duration::ZERO), None);
        // Ctrl+C in the middle of the first pass, after 1F03 was refused as not there
        STOP_AFTER.with(|s| s.set(4));
        ASKED.with(|a| a.set(0));
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        let mut state = State::default();
        let mut saved: Vec<State> = Vec::new();
        let ran = w
            .run(
                &mut elm,
                &mut Pacer::new(Instant::now, no_sleep, stop_after),
                &mut state,
                &mut |s| {
                    saved.push(s.clone());
                    Ok(())
                },
                None,
                &|_| {},
            )
            .unwrap();
        assert_eq!(ran.stopped.as_deref(), Some("stopped (Ctrl+C)"));
        assert_eq!(ran.passes, 0);
        let kept = saved.last().expect("the state was saved");
        assert!(
            kept.refused_keys().contains(&((0x700, None), 0x22, 0x1F03)),
            "{kept:?}"
        );
        assert!(kept.requests.iter().any(|r| r.answered.is_some()));
        // and later passes: stopped between passes, still Ok
        STOP_AFTER.with(|s| s.set(40));
        ASKED.with(|a| a.set(0));
        let ran = w
            .run(
                &mut Elm::connect(Box::new(SimCar::new())).unwrap(),
                &mut Pacer::new(Instant::now, no_sleep, stop_after),
                &mut State::default(),
                &mut |_| Ok(()),
                None,
                &|_| {},
            )
            .unwrap();
        assert!(ran.passes >= 1 && ran.stopped.is_some(), "{ran:?}");
        // stopped before anything was asked (a recording owns the adapter): an error, nothing sent
        STOP_AFTER.with(|s| s.set(0));
        ASKED.with(|a| a.set(0));
        let e = w
            .run(
                &mut Elm::connect(Box::new(SimCar::new())).unwrap(),
                &mut Pacer::new(Instant::now, no_sleep, stop_after),
                &mut State::default(),
                &mut |_| Ok(()),
                None,
                &|_| {},
            )
            .unwrap_err();
        assert!(e.contains("Ctrl+C"));
    }

    /// A bus log written for this test (made-up identifiers and a made-up VIN with Toyota's maker code).
    const CAPTURE: &str = "   0.100       7E0  03 22 12 34 00 00 00 00
   0.110       7E8  05 62 12 34 01 02 00 00
   0.200       7E0  03 22 F1 90 00 00 00 00
   0.210       7E8  10 14 62 F1 90 4A 54 58
   0.211       7E0  30 00 00 00 00 00 00 00
   0.220       7E8  21 58 58 58 41 30 30 48
   0.230       7E8  22 30 30 30 30 30 30 31
   0.250       7E0  03 22 23 45 00 00 00 00
   0.260       7E8  06 62 23 45 0A 0B 0C 00
   0.300       780  03 22 01 01 00 00 00 00
   0.310       788  04 62 01 01 05 00 00 00
   0.400       7E0  04 2E 12 34 01 00 00 00
   0.410       7E8  03 6E 12 34 00 00 00 00
   0.500       7DF  02 01 0C 00 00 00 00 00
   0.510       7E8  04 41 0C 0B B8 00 00 00
   0.600       7B0  02 21 05 00 00 00 00 00
   0.610       7B8  03 7F 21 12 00 00 00 00
";

    /// ICA-106: a capture with a module's serial number in it (22 F18C, and KWP2000's 1A 89) gives a transcript and a set
    /// without its bytes, --keep-vin or not: masked in the transcript, and its read left out of the set (identity), so
    /// nothing reads it on the vehicle later.
    #[test]
    fn a_capture_with_a_serial_number_gives_neither_transcript_nor_set_its_bytes() {
        // made-up serial numbers "SN01" and "SN02"
        let log = "   0.100       7E0  03 22 F1 8C 00 00 00 00
   0.110       7E8  07 62 F1 8C 53 4E 30 31
   0.200       7E0  02 1A 89 00 00 00 00 00
   0.210       7E8  06 5A 89 53 4E 30 32 00
   0.300       7E0  03 22 12 34 00 00 00 00
   0.310       7E8  05 62 12 34 01 02 00 00
";
        let all = vehicles::builtin();
        for keep_vin in [false, true] {
            let l = learn(
                log.as_bytes(),
                "bench.log",
                None,
                Some("toyota"),
                keep_vin,
                &all,
            )
            .unwrap();
            assert_eq!(l.serials, 2);
            let csv = capture::transcript_csv(&l.read.exchanges, &|_| String::new());
            assert!(
                !csv.contains("53 4E 30") && csv.matches("[serial number masked]").count() == 2,
                "{csv}"
            );
            assert!(csv.contains("62 12 34 01 02"), "the rest stays: {csv}");
            let files = md::set_files(l.imp.set.as_ref().unwrap(), &l.imp.modules);
            for (name, text) in &files {
                assert!(!text.contains("53 4E 30"), "{name}: {text}");
                assert!(!text.contains("0xF18C"), "{name}: {text}");
            }
            assert!(
                l.imp.left_out.iter().any(|(w, y)| w == "7E0 22 F1 8C"
                    && y == "the module's serial number (identity): seen, not imported"),
                "{:?}",
                l.imp.left_out
            );
        }
    }

    /// ICA-61: a capture set's attribution follows its naming: unnamed at first, "N of M named" after one, "named by hand,
    /// not verified" once every placeholder is named; a hand-written attribution is never changed.
    #[test]
    fn the_attribution_says_when_every_value_is_named() {
        let root = icarus_obd::TestDir::new("attr");
        let all = vehicles::builtin();
        let l = learn(CAPTURE.as_bytes(), "truck.log", None, None, false, &all).unwrap();
        moddata::write_set(&root, &l.imp, false).unwrap();
        let attribution = || {
            moddata::read_dir(&root.join("truck"))
                .unwrap()
                .0
                .source
                .attribution
        };
        assert_eq!(attribution(), capture::ATTRIBUTION);
        let placeholders: Vec<(String, String)> = moddata::read_dir(&root.join("truck"))
            .unwrap()
            .1
            .iter()
            .flat_map(|m| {
                let label = m.module.label();
                m.requests
                    .iter()
                    .flat_map(|r| &r.values)
                    .filter(|v| v.note.contains("not named, not checked"))
                    .map(move |v| (label.clone(), v.id.clone()))
                    .collect::<Vec<_>>()
            })
            .collect();
        assert!(placeholders.len() >= 2, "{placeholders:?}");
        for (k, (module, id)) in placeholders.iter().enumerate() {
            let a: Vec<String> = ["name", "truck", module, id, "--name", &format!("Value {k}")]
                .iter()
                .map(|s| s.to_string())
                .collect();
            name_value(&root, &parse_args(&a, &DATA_OPTIONS).unwrap(), "2026-11-24").unwrap();
            if k == 0 {
                assert_eq!(
                    attribution(),
                    format!(
                        "learned from a capture of another tool: 1 of {} values named by hand, the rest unnamed; not verified",
                        placeholders.len()
                    )
                );
            }
        }
        assert_eq!(
            attribution(),
            "learned from a capture of another tool: values named by hand, not verified"
        );
        // the set still reads, and a hand-written attribution stays as written
        moddata::load_set("truck", Some(&root), &all).unwrap();
        let set = root.join("truck/set.toml");
        let text = std::fs::read_to_string(&set).unwrap().replace(
            "learned from a capture of another tool: values named by hand, not verified",
            "my own notes",
        );
        std::fs::write(&set, text).unwrap();
        named_attribution(&root.join("truck")).unwrap();
        assert_eq!(attribution(), "my own notes");
    }

    #[test]
    fn a_placeholder_of_a_capture_set_is_named_and_decodes_its_samples() {
        let root = icarus_obd::TestDir::new("name");
        let all = vehicles::builtin();
        let l = learn(CAPTURE.as_bytes(), "truck.log", None, None, false, &all).unwrap();
        moddata::write_set(&root, &l.imp, false).unwrap();
        let name = |words: &[&str]| {
            let a: Vec<String> = words.iter().map(|s| s.to_string()).collect();
            name_value(&root, &parse_args(&a, &DATA_OPTIONS).unwrap(), "2026-11-21")
        };
        // 22 1234 answered 01 02: the second byte is a temperature 40 below its raw value (a new value beside the
        // placeholder), the first a mode (the placeholder itself, narrowed to its byte)
        let n = name(&[
            "name",
            "truck",
            "7E0",
            "RAW_22_1234",
            "--keep",
            "--id",
            "ECT",
            "--name",
            "Coolant temperature",
            "--byte",
            "1",
            "--bits",
            "8",
            "--add",
            "-40",
            "--unit",
            "°C",
        ])
        .unwrap();
        assert_eq!((n.id.as_str(), n.module.module.tx), ("ECT", 0x7E0));
        name(&[
            "name",
            "truck",
            "7e0",
            "raw_22_1234",
            "--id",
            "MODE",
            "--name",
            "Mode",
            "--bits",
            "8",
            "--kind",
            "hex",
        ])
        .unwrap();
        // as icarus data truck --sample shows it, from the files as Icarus reads them
        let s = moddata::load_set("truck", Some(&root), &all).unwrap();
        let m = s.modules.iter().find(|m| m.module.tx == 0x7E0).unwrap();
        let r = m.requests.iter().find(|r| r.ident == 0x1234).unwrap();
        let ids: Vec<&str> = r.values.iter().map(|v| v.id.as_str()).collect();
        assert_eq!(ids, vec!["MODE", "ECT"]);
        let ect = &r.values[1];
        assert_eq!(
            (ect.name.as_str(), ect.byte, ect.bits),
            ("Coolant temperature", 1, 8)
        );
        assert!(
            !ect.checked && ect.note.contains("named by hand"),
            "{}",
            ect.note
        );
        assert!(
            r.values[0].note.contains("was RAW_22_1234"),
            "{}",
            r.values[0].note
        );
        let lines = sample_lines(r, &ids, false).unwrap();
        assert!(
            lines
                .iter()
                .any(|l| l.contains("ECT") && l.contains("-38 °C")),
            "{lines:?}"
        );
        assert!(lines.iter().any(|l| l.contains("MODE")), "{lines:?}");
        // what is refused, with nothing written
        let e = |words: &[&str]| name(words).err().unwrap_or_default();
        assert!(e(&["name", "truck", "7E0", "NOPE", "--name", "x"]).contains("no value NOPE"));
        assert!(
            e(&["name", "truck", "7E0", "ECT", "--name", "x", "--byte", "9"])
                .contains("nothing written")
        );
        assert!(e(&[
            "name",
            "truck",
            "7E0",
            "RAW_22_2345",
            "--name",
            "x",
            "--unit",
            "km"
        ])
        .contains("--bits"));
        assert!(e(&["name", "truck", "7E0", "ECT", "--keep", "--name", "x"]).contains("--id"));
        assert!(e(&["name", "sim", "700", "SIM_ECT", "--name", "x"]).contains("built-in"));
        std::fs::create_dir_all(root.join("hand")).unwrap();
        std::fs::write(
            root.join("hand/set.toml"),
            "format = 1\nname = \"hand\"\n\n[source]\nfrom = \"hand\"\n",
        )
        .unwrap();
        std::fs::write(
            root.join("hand/7E0.toml"),
            "format = 1\n[module]\nname = \"Engine\"\ntx = 0x7E0\nkind = \"engine\"\n[[request]]\nservice = 0x22\n\
             ident = 0x1017\n[[request.value]]\nid = \"X\"\nname = \"Volume\"\nbyte = 0\nbits = 8\n",
        )
        .unwrap();
        let hand = ["name", "hand", "7E0", "X", "--name", "y", "--bits", "4"];
        assert!(e(&hand).contains("hand was written by hand, not made from a capture or a sweep"));
        // ICA-270: a set from elsewhere: the name goes beside its files, and stays when it is imported again
        name(&["name", "hand", "7E0", "x", "--name", "Fuel volume"]).unwrap();
        let shown = || {
            let s = moddata::load_set("hand", Some(&root), &all).unwrap();
            assert!(s.refused.is_empty(), "{:?}", s.refused);
            let v = &s.modules[0].requests[0].values[0];
            (v.name.clone(), v.note.clone())
        };
        let named = "named by hand on 2026-11-21 (was \"Volume\")".to_string();
        assert_eq!(shown(), ("Fuel volume".to_string(), named.clone()));
        let (info, mut modules, _) = moddata::read_dir(&root.join("hand")).unwrap();
        modules[0].requests[0].values[0].name = "Volume".into();
        modules[0].requests[0].values[0].note.clear();
        let mut again = l.imp.clone();
        (again.set, again.modules) = (Some(info), modules);
        moddata::write_set(&root, &again, true).unwrap();
        assert_eq!(shown(), ("Fuel volume".to_string(), named));
        let again = moddata::load_set("truck", Some(&root), &all).unwrap();
        assert_eq!(again.modules, s.modules, "a refused naming changes nothing");
    }

    /// A set Icarus made itself, by its identifier sweep (marked "hand" until 2026-12-23) or from an adapter's transcript,
    /// has its placeholders laid out as a capture's are, and says how many are named.
    #[test]
    fn a_value_the_sweep_found_is_laid_out() {
        use icarus_obd::discover::sweep;
        let root = icarus_obd::TestDir::new("name-sweep");
        let found = md::parse_module(
            "format = 1\n[module]\nname = \"Tires\"\ntx = 0x750\next = 0x2A\n[[request]]\nservice = 0x21\nident = 0x30\n\
             [[request.value]]\nid = \"RAW_21_30\"\nname = \"21 30 (4 bytes)\"\nbyte = 0\nbits = 32\nkind = \"hex\"\n\
             note = \"found by Icarus's identifier sweep: not named, not checked; answered 4 byte(s)\"\n",
            "750.2A.toml",
        )
        .unwrap();
        for from in ["identifier sweep", "hand", "adapter transcript"] {
            let mut imp = sweep::set_of(
                "found-toyota",
                None,
                "2026-12-23",
                None,
                vec![found.clone()],
            );
            let set = imp.set.as_mut().unwrap();
            assert_eq!(set.source.from, "identifier sweep");
            set.source.from = from.into();
            if from == "adapter transcript" {
                // its attribution may be my own words: where it came from still counts
                set.source.attribution = "my own notes".into();
            }
            moddata::write_set(&root, &imp, true).unwrap();
            let a = [
                "name",
                "found-toyota",
                "750.2A",
                "RAW_21_30",
                "--keep",
                "--id",
                "LF",
                "--name",
                "Left front",
                "--byte",
                "0",
                "--bits",
                "8",
                "--div",
                "4",
                "--unit",
                "psi",
            ]
            .map(String::from);
            let n = name_value(&root, &parse_args(&a, &DATA_OPTIONS).unwrap(), "2026-12-23")
                .unwrap_or_else(|e| panic!("{from}: {e}"));
            assert_eq!(n.id, "LF");
            let (info, modules, problems) = moddata::read_dir(&root.join("found-toyota")).unwrap();
            assert!(problems.is_empty(), "{problems:?}");
            let v = &modules[0].requests[0].values;
            assert_eq!((v.len(), v[1].div, v[1].checked), (2, 4.0, false));
            let said = &info.source.attribution;
            if from == "adapter transcript" {
                assert_eq!(said, "my own notes");
            } else {
                assert!(
                    said.contains("sweep") && said.contains("1 of 2 values named"),
                    "{said}"
                );
            }
        }
    }

    #[test]
    fn a_value_id_comes_from_the_name_typed() {
        assert_eq!(id_from("Engine speed", &[]), "ENGINE_SPEED");
        assert_eq!(id_from("  Tire 1 (LF), psi", &[]), "TIRE_1_LF_PSI");
        let taken = ["oil", "OIL_2"].map(String::from);
        assert_eq!(id_from("Oil", &taken), "OIL_3");
        assert_eq!(id_from("油", &[]), "VALUE");
    }

    /// ICA-129: a proposal goes into a set only under a name I type, laid out as it says, once; whatever is refused leaves
    /// the set and the proposals as they were.
    #[test]
    fn a_proposal_is_confirmed_by_typing_its_name() {
        let root = icarus_obd::TestDir::new("confirm-sets");
        let dir = icarus_obd::TestDir::new("confirm-proposals");
        let all = vehicles::builtin();
        let l = learn(CAPTURE.as_bytes(), "truck.log", None, None, false, &all).unwrap();
        moddata::write_set(&root, &l.imp, false).unwrap();
        let p = |place: &str, what: &str, scaling: Option<&str>, unit: &str| labels::Proposal {
            place: place.into(),
            set: "truck".into(),
            what: what.into(),
            source: "features and scalings from a drive".into(),
            scaling: scaling.map(String::from),
            unit: unit.into(),
            evidence: vec!["seen".into()],
            run: String::new(),
            status: labels::UNVERIFIED.into(),
            ambiguous: false,
        };
        labels::store_in(
            dir.path(),
            "latest",
            &[
                p(
                    "7E0 22 1234 byte 1",
                    "coolant temperature",
                    Some("x-40"),
                    "°C",
                ),
                p("7E0 22 1234 bytes 0-1", "engine speed", Some("x/4"), "rpm"),
                p("7E0 22 2345 byte 2", "message counter", None, ""),
                p("CAN 1A0 byte 3", "road speed", Some("x"), "km/h"),
                p("7E0 22 1234 byte 0", "engine load", Some("x*9"), "%"),
                p("7E0 22 1234 byte 7", "a total", None, ""),
                p(
                    "7E0 22 1234 bytes 0-18446744073709551615",
                    "a total",
                    None,
                    "",
                ),
            ],
        )
        .unwrap();
        // what a vehicle's checks hold, by the ID alone
        let checked = |at: moddata::Place| match at {
            (0x7E0, None) => vec!["COUNTER".to_string()],
            _ => vec![],
        };
        let confirm = |words: &[&str]| {
            let a: Vec<String> = ["confirm"]
                .iter()
                .chain(words)
                .map(|s| s.to_string())
                .collect();
            confirm_proposal(
                &root,
                dir.path(),
                &checked,
                &parse_args(&a, &DATA_OPTIONS).unwrap(),
                "2026-12-23",
            )
        };
        let state = || {
            let (info, modules, _) = moddata::read_dir(&root.join("truck")).unwrap();
            (
                info.source.attribution,
                modules,
                labels::load_in(dir.path(), "latest").unwrap(),
            )
        };
        let before = state();
        for (words, why) in [
            (&["truck", "1"][..], "type its name"),
            (&["truck", "1", "--name", "  "], "type its name"),
            (
                &["truck", "0", "--name", "x"],
                "no proposal 0: latest holds 1 to 7",
            ),
            (&["truck", "8", "--name", "x"], "no proposal 8"),
            (&["truck", "7", "--name", "x"], "as Icarus writes one"),
            (
                &["truck", "3", "--name", "x", "--id", "counter"],
                "is called counter already",
            ),
            (&["truck", "one", "--name", "x"], "not a proposal's number"),
            (
                &["truck", "1", "--name", "x", "--store", "other"],
                "--store takes latest",
            ),
            (
                &["truck", "1", "--name", "x", "--store", "../latest"],
                "plain name",
            ),
            (
                &["truck", "1", "--name", "x", "--add", "3"],
                "--add is not for confirming",
            ),
            (&["nowhere", "1", "--name", "x"], "no set"),
            (&["../truck", "1", "--name", "x"], "set name"),
            (&["truck", "4", "--name", "Speed"], "nothing asks for"),
            (
                &["truck", "5", "--name", "Load"],
                "does not have the scaling",
            ),
            (
                &["truck", "6", "--name", "Total"],
                "knows 2 byte(s) of that answer",
            ),
            (
                &["truck", "1", "--name", "x", "--id", "raw_22_1234"],
                "is called raw_22_1234 already",
            ),
        ] {
            let e = confirm(words)
                .err()
                .unwrap_or_else(|| panic!("{words:?} went through"));
            assert!(e.contains(why), "{words:?}: {e}");
            assert_eq!(state(), before, "{words:?}");
        }
        let (marked, n) = confirm(&["truck", "1", "--name", "Coolant temperature"]).unwrap();
        assert_eq!(
            marked.status,
            "confirmed 2026-12-23 as COOLANT_TEMPERATURE in truck"
        );
        let v = n.module.requests[n.request].values.last().unwrap();
        assert_eq!(
            (
                v.name.as_str(),
                v.byte,
                v.bits,
                v.add,
                v.div,
                v.unit.as_str(),
                v.checked
            ),
            ("Coolant temperature", 1, 8, -40.0, 1.0, "°C", false)
        );
        // the placeholder stays for the other bytes, and byte 1 is taken: once is enough, and a pair over it is refused
        assert_eq!(n.module.requests[n.request].values.len(), 2);
        let written = state();
        for (words, why) in [
            (["truck", "1", "--name", "Again"], "(COOLANT_TEMPERATURE)"),
            (
                ["truck", "2", "--name", "Engine speed"],
                "Coolant temperature",
            ),
        ] {
            let e = confirm(&words).err().unwrap();
            assert!(e.contains("named already") && e.contains(why), "{e}");
            assert_eq!(state(), written, "{words:?}");
        }
        // one with no scaling is the raw number; its ID is not the one a vehicle's checks hold, or it would show as checked
        let (_, n) = confirm(&["truck", "3", "--name", "Counter"]).unwrap();
        let v = n.module.requests[n.request].values.last().unwrap();
        assert_eq!(
            (v.id.as_str(), v.byte, v.mul, v.div, v.add),
            ("COUNTER_2", 2, 1.0, 1.0, 0.0)
        );
        // the set reads back whole and says how many are named
        let s = moddata::load_set("truck", Some(&root), &all).unwrap();
        assert!(
            s.set.source.attribution.contains("2 of"),
            "{}",
            s.set.source.attribution
        );
        // the capture written anew has none of it: what was confirmed can be confirmed again
        moddata::write_set(&root, &l.imp, true).unwrap();
        confirm(&["truck", "1", "--name", "Coolant temperature"]).unwrap();
        // another set of mine, which may be another vehicle's: not where it was read, so refused; once that set is gone, it
        // goes where I say, and the value tells where it is from. Its ID is not the other set's
        let mut other = l.imp.clone();
        other.set.as_mut().unwrap().name = "camry".into();
        moddata::write_set(&root, &other, false).unwrap();
        let e = confirm(&["camry", "1", "--name", "Coolant temperature"])
            .err()
            .unwrap();
        assert!(e.contains("read with the set truck, not camry"), "{e}");
        std::fs::rename(root.join("truck"), root.join("truck-2017")).unwrap();
        let (_, n) = confirm(&["camry", "1", "--name", "Coolant temperature"]).unwrap();
        let v = n.module.requests[n.request].values.last().unwrap();
        assert_eq!(v.id, "COOLANT_TEMPERATURE_2");
        assert!(
            v.note.contains("from reads with the set truck"),
            "{}",
            v.note
        );
        std::fs::remove_dir_all(root.join("truck-2017")).unwrap();
        moddata::write_set(&root, &l.imp, false).unwrap();
        // a slip in the module's file: said, not that the set does not ask for it
        let file = root.join("truck/7E0.toml");
        let good = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, good.replace("[module]", "[module")).unwrap();
        let e = confirm(&["truck", "1", "--name", "x"]).err().unwrap();
        assert!(
            e.contains("cannot be read") && e.contains("7E0.toml"),
            "{e}"
        );
        std::fs::write(&file, good).unwrap();
        // comments written in the module's file by hand: the file as it was stays beside it, once
        let mine = std::fs::read_to_string(&file)
            .unwrap()
            .replace("[module]\n", "# byte 1 matched the gauge\n[module]\n");
        std::fs::write(&file, &mine).unwrap();
        let (_, n) = confirm(&["truck", "1", "--name", "Coolant temperature"]).unwrap();
        assert_eq!(n.before, [root.join("truck/7E0.toml.before-1")]);
        assert_eq!(std::fs::read_to_string(&n.before[0]).unwrap(), mine);
        let (_, n) = confirm(&["truck", "3", "--name", "Count"]).unwrap();
        assert!(n.before.is_empty(), "{:?}", n.before);
        // a whole answer under one name, kept beside the set as an older Icarus did: it stands for every byte of it
        moddata::write_set(&root, &l.imp, true).unwrap();
        moddata::name_own(
            &root.join("truck"),
            "7E0",
            "RAW_22_1234",
            "Oil",
            "2026-12-20",
        )
        .unwrap();
        let e = confirm(&["truck", "1", "--name", "x"]).err().unwrap();
        assert!(
            e.contains("Oil (RAW_22_1234); it stands for 2 bytes"),
            "{e}"
        );
        // named again without --keep and narrowed to its own byte, it leaves the others to be confirmed
        let a = [
            "name",
            "truck",
            "7E0",
            "RAW_22_1234",
            "--name",
            "Mode",
            "--bits",
            "8",
        ]
        .map(String::from);
        name_value(&root, &parse_args(&a, &DATA_OPTIONS).unwrap(), "2026-12-23").unwrap();
        // (its file written by hand without a min_len, which is then its values' own: one byte)
        let text = std::fs::read_to_string(&file).unwrap();
        let lines: Vec<&str> = text.lines().filter(|l| !l.starts_with("min_len")).collect();
        std::fs::write(&file, lines.join("\n")).unwrap();
        let (_, n) = confirm(&["truck", "1", "--name", "Coolant temperature"]).unwrap();
        assert_eq!(n.module.requests[n.request].min_len, Some(2));
        let names: Vec<&str> = n.module.requests[n.request]
            .values
            .iter()
            .map(|v| v.name.as_str())
            .collect();
        assert_eq!(names, ["Mode", "Coolant temperature"]);
        // the files of a set from a database are its source's: nothing is added to them
        let mut theirs = l.imp.clone();
        let set = theirs.set.as_mut().unwrap();
        (set.name, set.source.from) = ("theirs".into(), "OBDb".into());
        set.source.attribution = "OBDb".into();
        moddata::write_set(&root, &theirs, false).unwrap();
        let e = confirm(&["theirs", "1", "--name", "x"]).err().unwrap();
        assert!(e.contains("theirs came from OBDb"), "{e}");
    }

    /// What I named in a capture's set stays when the capture is imported again, whether it holds that request or not, and a
    /// value that does not fit it is said.
    #[test]
    fn named_values_stay_when_a_capture_is_imported_again() {
        let all = vehicles::builtin();
        let l = learn(CAPTURE.as_bytes(), "truck.log", None, None, false, &all).unwrap();
        let mut old = l.imp.modules.clone();
        assert_eq!(moddata::keep_named(&old, &mut l.imp.modules.clone()), Ok(0));
        let at = old.iter().position(|m| m.module.label() == "7E0").unwrap();
        let r = &mut old[at].requests[0];
        let mut v = ValueDef::new("ECT", "Coolant temperature", 1, 8);
        v.note = "named by hand on 2026-12-23; not checked".into();
        r.values.push(v);
        let mine = r.clone();
        let mut again = l.imp.modules.clone();
        assert_eq!(moddata::keep_named(&old, &mut again), Ok(1));
        assert_eq!(again[at].requests[0].values, mine.values);
        assert_eq!(again[at].requests.len(), old[at].requests.len());
        // a capture without that request, or without the module: it stays with its samples
        again[at].requests.remove(0);
        assert_eq!(moddata::keep_named(&old, &mut again), Ok(1));
        assert!(again[at].requests.contains(&mine));
        let mut none = Vec::new();
        assert_eq!(moddata::keep_named(&old, &mut none), Ok(1));
        assert_eq!((none.len(), &none[0].requests[..]), (1, &[mine][..]));
        // an ID the new capture uses for another request
        let taken = l.imp.modules[at].requests[1].values[0].id.clone();
        old[at].requests[0].values[1].id = taken;
        let e = moddata::keep_named(&old, &mut l.imp.modules.clone()).unwrap_err();
        assert!(e.contains("another --name"), "{e}");
    }

    /// A name given while a set Icarus made still counted as an imported one lies beside its files: naming the value again
    /// is what is shown.
    #[test]
    fn a_name_kept_beside_a_set_made_here_gives_way_to_a_new_one() {
        let root = icarus_obd::TestDir::new("name-beside");
        let all = vehicles::builtin();
        let mut l = learn(CAPTURE.as_bytes(), "truck.log", None, None, false, &all).unwrap();
        l.imp.set.as_mut().unwrap().source.from = "adapter transcript".into();
        moddata::write_set(&root, &l.imp, false).unwrap();
        let dir = root.join("truck");
        moddata::name_own(&dir, "7E0", "RAW_22_1234", "Oil temperature", "2026-12-20").unwrap();
        moddata::name_own(&dir, "7E0", "RAW_22_2345", "Fuel", "2026-12-20").unwrap();
        let shown = || -> Vec<String> {
            let (_, modules, _) = moddata::read_dir(&dir).unwrap();
            let values = modules
                .iter()
                .flat_map(|m| &m.requests)
                .flat_map(|r| &r.values);
            values.map(|v| v.name.clone()).collect()
        };
        assert!(shown().contains(&"Oil temperature".to_string()));
        let a = [
            "name",
            "truck",
            "7E0",
            "RAW_22_1234",
            "--name",
            "Fuel temperature",
        ]
        .map(String::from);
        name_value(&root, &parse_args(&a, &DATA_OPTIONS).unwrap(), "2026-12-23").unwrap();
        let now = shown();
        assert!(now.contains(&"Fuel temperature".to_string()), "{now:?}");
        assert!(
            now.contains(&"Fuel".to_string()),
            "the other one stays: {now:?}"
        );
    }

    /// ICA-270: what is looked for is a value's words, or a request by its number, whole: "10" is no request's.
    #[test]
    fn a_value_is_found_by_its_requests_number() {
        let m = md::parse_module(
            "format = 1\n[module]\nname = \"Engine\"\ntx = 0x700\nkind = \"engine\"\n[[request]]\nservice = 0x22\n\
             ident = 0x101A\n[[request.value]]\nid = \"VOL\"\nname = \"Injection volume\"\nbyte = 0\nbits = 8\n",
            "700.toml",
        )
        .unwrap();
        let r = &m.requests[0];
        let found = |f: &str| is_found(r, &r.values[0], f);
        assert!(["101a", "22 101a", "22101a", "volume", "vol"]
            .iter()
            .all(|f| found(f)));
        assert!(!["10", "101", "22", "pressure"].iter().any(|f| found(f)));
    }

    /// ICA-128: a number obd suggest names "low byte first" is named so (`--low-byte-first`), and decodes its sample that
    /// way; one byte has no order and is refused.
    #[test]
    fn a_value_is_named_low_byte_first() {
        let root = icarus_obd::TestDir::new("name-lsb");
        let all = vehicles::builtin();
        let l = learn(CAPTURE.as_bytes(), "truck.log", None, None, false, &all).unwrap();
        moddata::write_set(&root, &l.imp, false).unwrap();
        let name = |words: &[&str]| {
            let a: Vec<String> = words.iter().map(|s| s.to_string()).collect();
            name_value(&root, &parse_args(&a, &DATA_OPTIONS).unwrap(), "2026-11-21")
        };
        let refused = name(&[
            "name",
            "truck",
            "7E0",
            "RAW_22_2345",
            "--name",
            "x",
            "--bits",
            "8",
            "--low-byte-first",
        ])
        .err()
        .unwrap_or_default();
        assert!(refused.contains("16 bits or more"), "{refused}");
        // 22 2345 answered 0A 0B 0C: bytes 0-1 low byte first are 0B0A, 2826
        let n = name(&[
            "name",
            "truck",
            "7E0",
            "RAW_22_2345",
            "--id",
            "SPEED",
            "--name",
            "Engine speed",
            "--bits",
            "16",
            "--low-byte-first",
            "--unit",
            "rpm",
        ])
        .unwrap();
        let r = &n.module.requests[n.request];
        let v = r.values.iter().find(|v| v.id == "SPEED").unwrap();
        assert_eq!((v.order, v.bits), (md::Order::LsbBytes, 16));
        let lines = sample_lines(r, &["SPEED"], false).unwrap();
        assert!(lines.iter().any(|l| l.contains("2826 rpm")), "{lines:?}");
        // not whole bytes from a byte's start: refused; both ways at once: refused
        let e = |words: &[&str]| name(words).err().unwrap_or_default();
        for bad in [
            &["--bits", "12", "--low-byte-first"][..],
            &["--bits", "16", "--bit", "3", "--low-byte-first"],
        ] {
            let words: Vec<&str> = ["name", "truck", "7E0", "SPEED", "--name", "x"]
                .into_iter()
                .chain(bad.iter().copied())
                .collect();
            assert!(e(&words).contains("whole bytes"), "{bad:?}");
        }
        assert!(e(&[
            "name",
            "truck",
            "7E0",
            "SPEED",
            "--name",
            "x",
            "--low-byte-first",
            "--high-byte-first"
        ])
        .contains("give one"));
        assert!(e(&[
            "name",
            "truck",
            "7E0",
            "SPEED",
            "--name",
            "x",
            "--signed",
            "--unsigned"
        ])
        .contains("give one"));
        // named again the other way: high byte first (0A0B, 2571), unsigned
        let n = name(&[
            "name",
            "truck",
            "7E0",
            "SPEED",
            "--name",
            "Engine speed",
            "--high-byte-first",
            "--unsigned",
        ])
        .unwrap();
        let r = &n.module.requests[n.request];
        let v = r.values.iter().find(|v| v.id == "SPEED").unwrap();
        assert_eq!((v.order, v.signed), (md::Order::Msb, false));
        let lines = sample_lines(r, &["SPEED"], false).unwrap();
        assert!(lines.iter().any(|l| l.contains("2571 rpm")), "{lines:?}");
    }

    /// ICA-128: `icarus data SET --sample` puts each byte of a request's sample answers in a class: a constant, a counter
    /// that wraps, a byte of which two bits toggle and a moving byte; with fewer than three samples it says nothing.
    #[test]
    fn sample_answers_get_byte_classes() {
        let all = vehicles::builtin();
        let l = learn(CAPTURE.as_bytes(), "truck.log", None, None, false, &all).unwrap();
        let mut r = l.imp.modules[0].requests[0].clone();
        r.service = 0x22;
        r.ident = 0x1234;
        r.sample = Some("62 12 34 5A FE 10 20".into());
        r.samples = vec![
            "62 12 34 5A FF 11 35".into(),
            "62 12 34 5A 00 50 5A".into(),
            "62 12 34 5A 01 51 41".into(),
        ];
        assert_eq!(
            class_line(&r).unwrap().as_deref(),
            Some(
                "      bytes over 4 samples: 0 constant (5A), 1 counter (+1 each time), 2 a few bits (mask 41), 3 analog"
            )
        );
        r.samples.truncate(1);
        assert_eq!(class_line(&r).unwrap(), None);
    }

    #[test]
    fn a_capture_becomes_a_gated_set_and_a_transcript_without_the_vin() {
        let all = vehicles::builtin();
        let l = learn(CAPTURE.as_bytes(), "truck.log", None, None, false, &all).unwrap();
        let set = l.imp.set.as_ref().unwrap();
        assert_eq!((set.name.as_str(), set.make.as_str()), ("truck", "toyota"));
        assert_eq!(l.make_from, "the VIN in the capture");
        assert_eq!(set.years.len(), 1, "the VIN's model year");
        assert_eq!(set.source.from, "bus capture");
        let ecm = l.imp.modules.iter().find(|m| m.module.tx == 0x7E0).unwrap();
        assert_eq!(ecm.module.name, "engine (ECM)", "named from the profile");
        let labels: Vec<String> = ecm.requests.iter().map(|r| r.label()).collect();
        assert_eq!(
            labels,
            vec!["22 1234", "22 2345"],
            "the VIN's read left out"
        );
        assert_eq!(l.masked, 1);
        assert!(
            l.imp.modules.iter().all(|m| m.module.tx != 0x780),
            "airbag module: identity only, so no file with nothing in it"
        );
        let why = |w: &str| {
            l.imp
                .left_out
                .iter()
                .find(|(x, _)| x.contains(w))
                .map(|x| x.1.clone())
                .unwrap_or_else(|| panic!("{w}: {:?}", l.imp.left_out))
        };
        assert!(why("780 22 0101").contains("airbag"));
        assert_eq!(
            why("7E0 22 F1 90"),
            "the VIN (identity): seen, not imported"
        );
        assert!(why("2E 12 34").contains("seen, not imported"));
        assert!(why("01 0C").contains("seen, not imported"));
        assert!(why("7B0 21 05").contains("refused"));
        let csv = capture::transcript_csv(&l.read.exchanges, &|c| uds::nrc(c).to_string());
        assert!(
            !csv.contains("4A 54 58") && csv.contains("[VIN masked]"),
            "{csv}"
        );
        assert!(
            csv.contains("7B0/7B8,read data (KWP2000 local ID),21 05,7F 21 12 (refused: "),
            "{csv}"
        );
        // the files read back and load through the gates
        let files = md::set_files(set, &l.imp.modules);
        let (s2, mods, problems) = moddata::read_files(&files, "test").unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!((s2, mods.len()), (set.clone(), l.imp.modules.len()));
        // --keep-vin keeps it; --make names the make
        let kept = learn(
            CAPTURE.as_bytes(),
            "truck.log",
            Some("mine"),
            Some("toyota"),
            true,
            &all,
        )
        .unwrap();
        assert_eq!(kept.masked, 0);
        assert_eq!(kept.make_from, "--make");
        assert!(
            capture::transcript_csv(&kept.read.exchanges, &|_| String::new()).contains("4A 54 58")
        );
        // with no make known, a module of unknown kind is refused (it could be the airbag module)
        let unknown = learn(
            b"0.1 7A0 03 22 12 34\n0.2 7A8 04 62 12 34 01\n",
            "x.log",
            None,
            None,
            false,
            &all,
        )
        .unwrap();
        assert!(
            unknown.imp.modules.is_empty(),
            "every request refused: no module file"
        );
        assert!(unknown
            .imp
            .left_out
            .iter()
            .any(|(_, y)| y.contains("could be the airbag module")));
    }
}
