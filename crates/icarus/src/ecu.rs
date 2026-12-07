//! `icarus ecu` (ICA-195, ICA-196): the checklist around an engine computer swap and the recovery advisor. Both read only
//! (`icarus_obd::ecuswap::ReadLink` is the one link they speak through, with ICA-193's allow-list), and neither performs
//! any of Toyota's steps or any rung of the ladder: they say what is done and what is left, in words.

use super::parse_args;
use icarus_obd::{backup, bench, ecuswap, recovery};

const USAGE: &str = "usage: icarus ecu swap before LABEL --adapter A [--part N] [--photo FILE] [--backup VAULT-LABEL]
                                 [--scan] [--status TX:RX:DID,...] [--replacement-part N --replacement-bench BENCH-LABEL]
       icarus ecu swap after LABEL --adapter A
       icarus ecu recover --adapter A [--swap LABEL] [--where bench] [--boot asserted|released] [--backup VAULT-LABEL]
                                 [--bench-tried yes]";

pub(crate) fn cmd_ecu(a: &[String]) -> Result<(), String> {
    // whatever the line or the Read-Only list says, nothing here changes any module (ICA-192's floor)
    icarus_obd::lock::hold_session_read_only();
    match a.first().map(String::as_str) {
        Some("swap") => match a.get(1).map(String::as_str) {
            Some(stage @ ("before" | "after")) => swap(stage, &a[2..]),
            _ => Err(USAGE.into()),
        },
        Some("recover") => recover(&a[1..]),
        _ => Err(USAGE.into()),
    }
}

/// The modules whose codes `--scan` reads: the vehicle's profile's, those on the main bus with an 11-bit address (the
/// engine computer's own addresses are read anyway). The VIN picks the profile.
fn scan_modules(vin: Option<&str>) -> Vec<ecuswap::Scan> {
    let profiles = super::profiles();
    let Some(p) = vin.and_then(|v| icarus_obd::vehicles::for_vin(&profiles, v)) else {
        return Vec::new();
    };
    icarus_obd::vehicles::named(p)
        .into_iter()
        .filter(|m| {
            m.tx <= 0x7FF
                && m.bus.is_none()
                && !ecuswap::ECM_IDS.contains(&m.tx)
                && m.same_as.is_none()
        })
        .map(|m| ecuswap::Scan {
            tx: m.tx,
            rx: m.rx(),
            ext: m.ext,
            name: m.name,
        })
        .collect()
}

fn swap(stage: &str, a: &[String]) -> Result<(), String> {
    let args = parse_args(
        a,
        &[
            "adapter",
            "part",
            "photo",
            "backup",
            "status",
            "replacement-part",
            "replacement-bench",
        ],
    )?;
    let [label] = args.pos.as_slice() else {
        return Err(USAGE.into());
    };
    // the label is judged before anything is opened
    bench::label_ok(label).map_err(|e| e.replace("bench label", "swap label"))?;
    let status = match args.opt("status") {
        None => Vec::new(),
        Some(s) => s
            .split(',')
            .map(ecuswap::StatusRead::parse)
            .collect::<Result<_, _>>()?,
    };
    if stage == "after" && (args.opt("replacement-part").is_some() || args.opt("backup").is_some())
    {
        return Err(
            "--replacement-part and --backup go with icarus ecu swap before (the replacement is checked before it is installed)"
                .into(),
        );
    }
    // the stage before the swap is the one read left behind: `after` is judged against it before the adapter is opened
    let kept = if stage == "after" {
        Some(ecuswap::newest_in(&ecuswap::library(), label, "before")?)
    } else {
        None
    };
    let mut link = super::connect_as(
        &args,
        &icarus_obd::roles::Roles::load(),
        icarus_obd::elm::Search::ObdIi,
    )?;
    let vin_now = icarus_obd::j1979::vin(&mut *link).ok().flatten();
    let mut inputs = ecuswap::Inputs {
        stage: stage.to_string(),
        label: label.clone(),
        part_label: args.opt("part").map(str::to_string),
        photo: args.opt("photo").map(str::to_string),
        backup_label: args.opt("backup").map(str::to_string),
        vault: backup::library(),
        scan: scan_modules(
            vin_now
                .as_deref()
                .or(kept.as_ref().and_then(|k| k.vin.as_deref())),
        ),
        status,
        fence: icarus_obd::fence::current(),
    };
    if let Some(k) = &kept {
        inputs.part_label = inputs.part_label.or_else(|| k.part_label.clone());
    }
    let mut guarded = ecuswap::ReadLink::new(link, &ecuswap::extra_ids(&inputs));
    let mut now = ecuswap::read(&mut guarded, &inputs)?;
    now.taken = bench::utc_now().1;
    let mut findings = now.findings();
    match &kept {
        None => {
            // the replacement, before it goes in
            if let Some(rp) = args.opt("replacement-part") {
                let baseline = match args.opt("replacement-bench") {
                    None => None,
                    Some(l) => {
                        let lib = bench::library();
                        let f = bench::find_in(&lib, l)?;
                        let (b, sealed) = bench::load(&f)?;
                        if let Err(why) = sealed {
                            return Err(format!("{}: NOT AS WRITTEN: {why}", f.display()));
                        }
                        Some(b)
                    }
                };
                findings.extend(ecuswap::check_replacement(
                    now.part_label.as_deref(),
                    Some(rp),
                    baseline.as_ref(),
                    &ecuswap::Published::load()?,
                    &ecuswap::families(),
                ));
            } else {
                findings.push(ecuswap::Finding {
                    level: ecuswap::Level::Note,
                    text: "the replacement is not checked yet (--replacement-part N --replacement-bench LABEL): its \
                           label number must be in the same hardware family, a bench baseline must exist for it, and \
                           its calibration IDs must be Toyota's published ones"
                        .into(),
                });
            }
        }
        Some(before) => findings.extend(ecuswap::diff(before, &now)),
    }
    let mut text: Vec<String> = now.lines();
    text.extend(findings.iter().map(|f| f.line()));
    for l in &text {
        println!("{l}");
    }
    // kept outside the repository, never in a guest session
    if icarus_obd::guest::on() {
        eprintln!("Shown, not kept ({}).", icarus_obd::guest::SAID);
        return Ok(());
    }
    let lib = ecuswap::library();
    let p = ecuswap::save_snapshot_in(&lib, &now)?;
    eprintln!(
        "Kept: {} (outside any repository; the VIN is whole in it)",
        p.display()
    );
    if kept.is_some() {
        // the diff, masked, kept beside it
        let d = ecuswap::save_in(&lib, label, "diff", "txt", &(text.join("\n") + "\n"))?;
        eprintln!("Diff kept: {}", d.display());
    }
    Ok(())
}

fn recover(a: &[String]) -> Result<(), String> {
    let args = parse_args(
        a,
        &["adapter", "swap", "where", "boot", "backup", "bench-tried"],
    )?;
    if !args.pos.is_empty() {
        return Err(USAGE.into());
    }
    let on_bench = match args.opt("where") {
        None | Some("truck") => false,
        Some("bench") => true,
        Some(w) => return Err(format!("--where {w:?}: truck or bench")),
    };
    let boot_asserted = match args.opt("boot") {
        None => None,
        Some("asserted") => Some(true),
        Some("released") => Some(false),
        Some(w) => return Err(format!("--boot {w:?}: asserted or released")),
    };
    let backup_verified = match args.opt("backup") {
        None => false,
        Some(l) => backup::load_in(&backup::library(), l)
            .map(|b| b.status().verified)
            .map_err(|e| format!("--backup {l}: {e}"))?,
    };
    // an `after` record kept under the label says the swap was done
    let after_swap = args
        .opt("swap")
        .is_some_and(|l| ecuswap::newest_in(&ecuswap::library(), l, "after").is_ok());
    let expected = match args.opt("swap") {
        None => recovery::Expected::default(),
        Some(l) => {
            let before = ecuswap::newest_in(&ecuswap::library(), l, "before")?;
            recovery::Expected {
                vin: before.vin.clone(),
                calibration_ids: before.calibrations.iter().map(|c| c.id.clone()).collect(),
            }
        }
    };
    // a silent ECU cannot be searched for: protocol 6 is tried, as the bench check does, on a cable (a recovery is no
    // moment for a wireless link)
    let spec = args.opt("adapter");
    let target = bench::target(spec, &icarus_obd::port::ThisComputer)?;
    icarus_obd::roles::Roles::load().may_talk(spec.unwrap_or_default())?;
    eprintln!("connecting to {}...", spec.unwrap_or_default());
    let (elm, note) = icarus_obd::elm::bench_target(&target)?;
    if let Some(n) = note {
        eprintln!("note: {n}");
    }
    let mut link = ecuswap::ReadLink::new(Box::new(elm), &[]);
    let obs = recovery::observe(&mut link, &expected);
    let ctx = recovery::Context {
        on_bench,
        boot_asserted,
        backup_verified,
        bench_tried: args.opt("bench-tried").is_some(),
        after_swap,
    };
    println!(
        "The ECU: {}; identity {}; codes: {}",
        match obs.answers {
            _ if obs.link_lost => "the link to the adapter dropped",
            recovery::Answers::Silent => "silent",
            recovery::Answers::ProgrammingOnly => "answers tester present only (programming-only)",
            recovery::Answers::Running => "running",
        },
        match obs.identity {
            recovery::Identity::Matches => "as expected",
            recovery::Identity::VinDiffers => "a different VIN",
            recovery::Identity::CalibrationDiffers => "a different calibration",
            recovery::Identity::Unknown => "not compared (no --swap record)",
        },
        if obs.codes.is_empty() {
            "none".to_string()
        } else {
            obs.codes.join(", ")
        }
    );
    for l in recovery::advise(&obs, &ctx).lines() {
        println!("{l}");
    }
    Ok(())
}
