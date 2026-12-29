//! `icarus backup` (ICA-156): the whole-ECU backup vault (`icarus_obd::backup`). It keeps files an outside tool read
//! out of an ECU and sends nothing to any ECU or adapter, but for `read` (ICA-283, `icarus_obd::memread`): the simulated
//! engine computer's flash, read twice. The EEPROM part is secret: kept, never shown or exported.

use super::parse_args;
use icarus_obd::backup::{self, Part};

const USAGE: &str = "usage: icarus backup import --tool NAME --label LABEL [--tool-version V] [--part-number P]
                              [--main-cal-id ID] [--main-cvn CVN] [--sub-cal-id ID] [--sub-cvn CVN] [--vin VIN]
                              [--photo PATH] [--mcu-marking TEXT] [--bench-label LABEL] PART=FILE...
           (PART is main, sub or eeprom; the same PART given twice is two independent reads; more reads
            may be added to a label later; the files are kept byte for byte, read-only)
       icarus backup list
       icarus backup show LABEL
       icarus backup export LABEL PART --out FILE     (a verified main or sub part; never the EEPROM)
       icarus backup read --label LABEL --vault DIR --adapter sim:bench:obdlink,memory=1536
                          [--module engine|transmission] [--size KIB]
           (Icarus's own whole read, twice, by reading requests only: the simulated engine computer only for now;
            --size is the flash's, 1536 unless said)";

pub(crate) fn cmd_backup(a: &[String]) -> Result<(), String> {
    match a.first().map(String::as_str) {
        Some("import") => import(&a[1..]),
        Some("list") if a.len() == 1 => {
            let lib = backup::library();
            let labels = backup::list_in(&lib);
            if labels.is_empty() {
                println!("No backups in {}.", lib.display());
            }
            for l in labels {
                println!("{}", backup::load_in(&lib, &l)?.lines()[0]);
            }
            Ok(())
        }
        Some("show") if a.len() == 2 => {
            for l in backup::load_in(&backup::library(), &a[1])?.lines() {
                println!("{l}");
            }
            Ok(())
        }
        Some("export") => export(&a[1..]),
        Some("read") => read(&a[1..]),
        _ => Err(USAGE.into()),
    }
}

fn read(a: &[String]) -> Result<(), String> {
    use icarus_obd::memread::{self, Module, Plan};
    use std::io::{IsTerminal as _, Write as _};
    let args = parse_args(a, &["label", "vault", "adapter", "module", "size"])?;
    if !args.pos.is_empty() {
        return Err(USAGE.into());
    }
    let label = args.opt("label").ok_or(USAGE)?;
    let vault = std::path::PathBuf::from(args.opt("vault").ok_or(USAGE)?);
    icarus_obd::bench::label_ok(label).map_err(|e| e.replace("bench", "backup"))?;
    let kib: u32 = args
        .opt("size")
        .unwrap_or("1536")
        .parse()
        .map_err(|_| "--size is the flash's size in KiB (1536)")?;
    let plan = Plan::new(
        Module::parse(args.opt("module").unwrap_or("engine"))?,
        kib.checked_mul(1024).ok_or("--size is too large")?,
    )?;
    let mut link = super::connect_as(
        &args,
        &icarus_obd::roles::Roles::load(),
        icarus_obd::elm::Search::ObdIi,
    )?;
    icarus_obd::actuator::catch_interrupt();
    icarus_obd::actuator::catch_terminate();
    let shows = std::io::stderr().is_terminal();
    let got = memread::read(
        &mut *link,
        &plan,
        std::thread::sleep,
        &mut icarus_obd::actuator::interrupted,
        &mut |p| {
            if shows {
                eprint!(
                    "\rread {} of 2: {:>3} %",
                    p.pass,
                    u64::from(p.done) * 100 / u64::from(p.size)
                );
                let _ = std::io::stderr().flush();
            }
        },
    );
    if shows {
        eprintln!();
    }
    let got = got.map_err(|e| format!("{}: {e}", plan.module.label()))?;
    let st = memread::keep(&vault, label, &plan, &got)?;
    println!(
        "Read {} twice, {kib} KiB each: both are the same.",
        plan.module.label()
    );
    if got.asked_again > 0 {
        println!("{} block(s) had to be asked again.", got.asked_again);
    }
    for l in backup::load_in(&vault, label)?.lines_with(&st) {
        println!("{l}");
    }
    Ok(())
}

fn import(a: &[String]) -> Result<(), String> {
    let args = parse_args(
        a,
        &[
            "tool",
            "label",
            "tool-version",
            "part-number",
            "main-cal-id",
            "main-cvn",
            "sub-cal-id",
            "sub-cvn",
            "vin",
            "photo",
            "mcu-marking",
            "bench-label",
        ],
    )?;
    let own = |k: &str| args.opt(k).map(str::to_string);
    let mut parts = Vec::new();
    for p in &args.pos {
        let (part, file) = p
            .split_once('=')
            .ok_or(format!("{p:?}: write each dump as PART=FILE\n{USAGE}"))?;
        parts.push((Part::parse(part)?, std::path::PathBuf::from(file)));
    }
    let req = backup::Import {
        label: own("label").ok_or(USAGE)?,
        tool: own("tool").ok_or(USAGE)?,
        tool_version: own("tool-version"),
        parts,
        identity: backup::Identity {
            part_number: own("part-number"),
            main_calibration_id: own("main-cal-id"),
            main_cvn: own("main-cvn"),
            sub_calibration_id: own("sub-cal-id"),
            sub_cvn: own("sub-cvn"),
            vin: own("vin"),
            photo: own("photo"),
            mcu_marking: own("mcu-marking"),
            bench_label: own("bench-label"),
        },
    };
    let st = backup::import_in(&backup::library(), &req)?;
    for l in backup::load_in(&backup::library(), &req.label)?.lines_with(&st) {
        println!("{l}");
    }
    for w in &st.warnings {
        eprintln!("Warning: {w}");
    }
    if !st.verified {
        eprintln!(
            "Kept, but UNVERIFIED: a backup counts only when two independent reads of each part match."
        );
    }
    Ok(())
}

fn export(a: &[String]) -> Result<(), String> {
    let args = parse_args(a, &["out"])?;
    let [label, part] = args.pos.as_slice() else {
        return Err(USAGE.into());
    };
    let out = args.opt("out").ok_or(USAGE)?;
    let sha = backup::export_in(
        &backup::library(),
        label,
        Part::parse(part)?,
        std::path::Path::new(out),
    )?;
    println!("Wrote {out} (SHA-256 {sha}), readable by me alone.");
    Ok(())
}
