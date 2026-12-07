//! `icarus preflight --external` (ICA-117): the read-only checks before and after an outside tool's flash (VF Tuner's
//! WiFlash, a dealer's reflash). It writes nothing to the vehicle, is never a permission, and runs through the same
//! guarded read link as the swap check (`ecuswap::ReadLink`: every request meets `lock::changes_vehicle` first).
//! `icarus_obd::extflash` holds the checks.

use super::parse_args;
use icarus_obd::{ecuswap, extflash};

const USAGE: &str = "usage: icarus preflight --external LABEL --adapter A [--seconds 8] [--speed-error PERCENT] [--limiter MPH]
       icarus preflight --external --after LABEL --adapter A [--speed-error PERCENT] [--limiter MPH] [--tires-changed]";

const STAGE: &str = "extflash-before";

pub(crate) fn cmd_preflight(a: &[String]) -> Result<(), String> {
    // whatever the line or the Read-Only list says, nothing here changes any module (ICA-192's floor)
    icarus_obd::lock::hold_session_read_only();
    let args = parse_args(a, &["adapter", "seconds", "speed-error", "limiter"])?;
    if args.opt("external").is_none() {
        return Err(format!(
            "icarus preflight needs --external (the checks around an outside tool's flash)\n{USAGE}"
        ));
    }
    let [label] = args.pos.as_slice() else {
        return Err(USAGE.into());
    };
    icarus_obd::bench::label_ok(label).map_err(|e| e.replace("bench label", "flash label"))?;
    let number = |name: &str| -> Result<Option<f64>, String> {
        args.opt(name)
            .map(|v| {
                v.parse::<f64>()
                    .ok()
                    .filter(|x| x.is_finite())
                    .ok_or(format!("--{name} {v:?} is not a number"))
            })
            .transpose()
    };
    let (speed_error, limiter) = (number("speed-error")?, number("limiter")?);
    let after = args.opt("after").is_some();
    let kept = if after {
        Some(newest(&ecuswap::library(), label)?)
    } else {
        None
    };
    let link = super::connect_as(
        &args,
        &icarus_obd::roles::Roles::load(),
        icarus_obd::elm::Search::ObdIi,
    )?;
    let mut link = ecuswap::ReadLink::new(link, &[]);
    match kept {
        None => {
            let seconds: u64 = match args.opt("seconds") {
                None => 8,
                Some(s) => s
                    .parse()
                    .ok()
                    .filter(|n| (5..=120).contains(n))
                    .ok_or("--seconds is 5 to 120")?,
            };
            let window = extflash::sample_supply(
                &mut || extflash::adapter_volts(&mut link),
                seconds as usize + 1,
                1000,
                &mut |ms| std::thread::sleep(std::time::Duration::from_millis(ms)),
            );
            let mut b = extflash::before(&mut link, &window, speed_error, limiter);
            b.snapshot.taken = icarus_obd::bench::utc_now().1;
            for l in b.report.lines() {
                println!("{l}");
            }
            let text = toml::to_string_pretty(&b.snapshot).map_err(|e| e.to_string())?;
            match ecuswap::save_in(&ecuswap::library(), label, STAGE, "toml", &text) {
                Ok(p) => println!("\nWhat was read is kept in {} for the after.", p.display()),
                Err(e) => println!("\nWhat was read was not kept ({e}): the after cannot compare."),
            }
            Ok(())
        }
        Some(before) => {
            let vin = icarus_obd::j1979::vin(&mut link).ok().flatten();
            let mut now = extflash::after(&mut link, speed_error, limiter);
            now.taken = icarus_obd::bench::utc_now().1;
            println!("After the flash, against the read of {}:", before.taken);
            for l in extflash::compare(&before, &now) {
                println!("{l}");
            }
            if args.opt("tires-changed").is_some() {
                tires(vin.as_deref())?;
            } else {
                println!(
                    "If the flash changed the ECU's tire size or axle ratio, run this again with --tires-changed: a saved tire factor must then become 1.0."
                );
            }
            println!("\n{}", extflash::NOT_A_PERMISSION);
            Ok(())
        }
    }
}

/// After a flash that changed the ECU's tires or axle: the saved factor said, and made 1.0 in this computer's file.
fn tires(vin: Option<&str>) -> Result<(), String> {
    let (Some(vin), Some(file)) = (vin, icarus_obd::garage::tires_path()) else {
        println!("No VIN was read, so no saved tire factor can be found.");
        return Ok(());
    };
    match icarus_obd::garage::tires_in_file(&file, vin) {
        None => println!("No tire factor is saved for this vehicle: nothing to reset."),
        Some(saved) => {
            if let Some(note) = extflash::tire_note(&saved, true) {
                println!("{note}");
                extflash::apply_tire_reset(&file, vin)?;
                println!("Made 1.0 in {} (this computer only).", file.display());
            } else {
                println!("The saved tire factor is already 1.0.");
            }
        }
    }
    Ok(())
}

/// The newest before kept under `label`.
fn newest(lib: &std::path::Path, label: &str) -> Result<extflash::Snapshot, String> {
    use std::io::Read as _;
    let dir = lib.join(label);
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .map_err(|_| format!("no flash records kept as {label:?}: run the before first"))?
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            (n.starts_with(&format!("{STAGE}-")) && n.ends_with(".toml")).then_some(n)
        })
        .collect();
    names.sort();
    let name = names
        .pop()
        .ok_or(format!("no before kept as {label:?}: run the before first"))?;
    let p = dir.join(name);
    let mut text = String::new();
    std::fs::File::open(&p)
        .and_then(|f| f.take(1 << 20).read_to_string(&mut text))
        .map_err(|e| format!("{}: {e}", p.display()))?;
    toml::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))
}
