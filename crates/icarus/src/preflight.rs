//! `icarus preflight --external` (ICA-117): the read-only checks before and after an outside tool's flash (VF Tuner's
//! WiFlash, a dealer's reflash). It writes nothing to the vehicle, is never a permission, and runs through the same
//! guarded read link as the swap check (`ecuswap::ReadLink`: every request meets `lock::changes_vehicle` first).
//! `icarus_obd::extflash` holds the checks.

use super::parse_args_with;
use icarus_obd::{ecuswap, extflash};

const USAGE: &str = "usage: icarus preflight --external LABEL --adapter A [--seconds 8] [--speed-error PERCENT] [--limiter MPH]
       icarus preflight --external --after LABEL --adapter A [--speed-error PERCENT] [--limiter MPH] [--tires-changed]";

/// Sane bounds for the figures I type in: the speedometer's error within 50 percent either way, the limiter 0 to 250 mph.
const SPEED_ERROR_MAX: f64 = 50.0;
const LIMITER_MAX: f64 = 250.0;

fn number(args: &super::Args, name: &str, lo: f64, hi: f64) -> Result<Option<f64>, String> {
    args.opt(name)
        .map(|v| {
            v.parse::<f64>()
                .ok()
                .filter(|x| x.is_finite())
                .ok_or(format!("--{name} {v:?} is not a number"))
                .and_then(|x| {
                    if (lo..=hi).contains(&x) {
                        Ok(x)
                    } else {
                        Err(format!("--{name} {v:?} is outside {lo} to {hi}"))
                    }
                })
        })
        .transpose()
}

/// The flags only this command takes.
const FLAGS: &[&str] = &["--external", "--after", "--tires-changed"];

const STAGE: &str = "extflash-before";

pub(crate) fn cmd_preflight(a: &[String]) -> Result<(), String> {
    // whatever the line or the Read-Only list says, nothing here changes any module (ICA-192's floor)
    icarus_obd::lock::hold_session_read_only();
    let args = parse_args_with(a, &["adapter", "seconds", "speed-error", "limiter"], FLAGS)?;
    if args.opt("external").is_none() {
        return Err(format!(
            "icarus preflight needs --external (the checks around an outside tool's flash)\n{USAGE}"
        ));
    }
    let [label] = args.pos.as_slice() else {
        return Err(USAGE.into());
    };
    icarus_obd::bench::label_ok(label).map_err(|e| e.replace("bench label", "flash label"))?;
    let (speed_error, limiter) = (
        number(&args, "speed-error", -SPEED_ERROR_MAX, SPEED_ERROR_MAX)?,
        number(&args, "limiter", 0.0, LIMITER_MAX)?,
    );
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
            let t0 = std::time::Instant::now();
            let window = extflash::sample_supply(
                &mut || extflash::adapter_volts(&mut link),
                seconds as usize + 1,
                1000,
                &mut |ms| std::thread::sleep(std::time::Duration::from_millis(ms)),
                &mut || t0.elapsed().as_millis() as u64,
            );
            let mut b = extflash::before(&mut link, &window, speed_error, limiter);
            b.snapshot.taken = icarus_obd::bench::utc_now().1;
            b.snapshot.vin_masked = icarus_obd::j1979::vin(&mut link)
                .ok()
                .flatten()
                .map(|v| icarus_obd::vin::masked(&v));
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
            now.vin_masked = vin.as_deref().map(icarus_obd::vin::masked);
            let same = extflash::same_vehicle(&before, &now);
            if same == Some(false) {
                return Err(format!(
                    "this is not the vehicle the before under {label:?} was read from ({} then, {} now): nothing compared, nothing changed. Use the label of this vehicle.",
                    before.vin_masked.as_deref().unwrap_or("?"),
                    now.vin_masked.as_deref().unwrap_or("?")
                ));
            }
            if same.is_none() {
                println!("Warning: the before or the after has no VIN, so it cannot be checked that both are one vehicle.");
            }
            println!("After the flash, against the read of {}:", before.taken);
            for l in extflash::compare(&before, &now) {
                println!("{l}");
            }
            if args.opt("tires-changed").is_some() {
                if same == Some(true) {
                    tires(vin.as_deref())?;
                } else {
                    println!("The saved tire factor was left alone: it is reset only when the before and the after are known to be one vehicle.");
                }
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

/// The newest before kept under `label`: by the stamp in its name, then its number within that second.
fn newest(lib: &std::path::Path, label: &str) -> Result<extflash::Snapshot, String> {
    use std::io::Read as _;
    let dir = lib.join(label);
    let mut files: Vec<((String, u32), std::path::PathBuf)> = std::fs::read_dir(&dir)
        .map_err(|_| format!("no flash records kept as {label:?}: run the before first"))?
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let key = ecuswap::record_key(p.file_name()?.to_str()?, STAGE)?;
            Some((key, p))
        })
        .collect();
    files.sort();
    let (_, p) = files
        .pop()
        .ok_or(format!("no before kept as {label:?}: run the before first"))?;
    let mut text = String::new();
    std::fs::File::open(&p)
        .and_then(|f| f.take(1 << 20).read_to_string(&mut text))
        .map_err(|e| format!("{}: {e}", p.display()))?;
    toml::from_str(&text).map_err(|e| format!("{}: {e}", p.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_args;

    fn kept(dir: &std::path::Path, name: &str, taken: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(name), format!("taken = \"{taken}\"\n")).unwrap();
    }

    #[test]
    fn newest_takes_the_later_before_of_one_second_not_the_one_that_sorts_last_by_name() {
        let tmp = icarus_obd::TestDir::new("preflight-newest");
        let lib = tmp.path().to_path_buf();
        let dir = lib.join("truck");
        kept(&dir, "extflash-before-20260101T000000Z.toml", "first");
        kept(&dir, "extflash-before-20260101T000000Z-2.toml", "second");
        kept(&dir, "extflash-before-20251231T235959Z.toml", "older");
        assert_eq!(newest(&lib, "truck").unwrap().taken, "second");
    }

    #[test]
    fn another_commands_after_option_takes_its_value() {
        let a: Vec<String> = ["--after", "x"].iter().map(|s| s.to_string()).collect();
        assert!(parse_args(&a, &["after"]).unwrap().opt("after") == Some("x"));
    }

    #[test]
    fn typed_figures_are_bounded() {
        let args = |v: &[&str]| {
            let a: Vec<String> = v.iter().map(|s| s.to_string()).collect();
            parse_args_with(&a, &["speed-error", "limiter"], FLAGS).unwrap()
        };
        let a = args(&["--limiter", "-5"]);
        assert!(number(&a, "limiter", 0.0, LIMITER_MAX).is_err());
        let a = args(&["--speed-error", "1e9"]);
        assert!(number(&a, "speed-error", -SPEED_ERROR_MAX, SPEED_ERROR_MAX).is_err());
        let a = args(&["--limiter", "88"]);
        assert_eq!(number(&a, "limiter", 0.0, LIMITER_MAX), Ok(Some(88.0)));
    }
}
