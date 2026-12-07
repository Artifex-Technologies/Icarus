//! `icarus dyno` (ICA-122): a rough dyno from a pull, from the engine speed and road speed the vehicle already gives
//! (icarus-obd's `dyno`). Reads only; what is entered (weight, frontal area, drag, rolling resistance) is kept per vehicle
//! in its folder, and each run as a file under its `Dyno` folder.

use crate::{connect, parse_args};
use icarus_obd::dyno::{self, Run, Setup};
use icarus_obd::{derived, drivelog, fuel, j1979, vin};
use std::path::PathBuf;

const MIN_SECONDS: f64 = 1.0;
const MAX_SECONDS: f64 = 300.0;

pub const USAGE: &str = "usage: icarus dyno setup [--vin VIN] [--weight LB --area SQFT --cd CD] [--crr 0.012] [--rotating PCT] [--limit RPM]
       icarus dyno pull --adapter A [--vin VIN] [--label TEXT] [--gps SOURCE] [--seconds N] [--no-limit]
       icarus dyno log FILE [--vin VIN] [--label TEXT] [--prefer-gps] [--nosave]
       icarus dyno list [--vin VIN]
       icarus dyno compare BEFORE AFTER [--vin VIN]   (a run's number from list, its label, or a file)";

fn vehicle(v: Option<&str>) -> Result<(String, PathBuf), String> {
    let v = v.map(|v| vin::decode(v).map(|i| i.vin)).transpose()?;
    fuel::which_vehicle(v.as_deref())
}

fn num(args: &crate::Args, name: &str) -> Result<Option<f64>, String> {
    args.opt(name)
        .map(|v| {
            v.trim()
                .parse::<f64>()
                .map_err(|_| format!("--{name} needs a number"))
        })
        .transpose()
}

pub fn cmd_dyno(a: &[String]) -> Result<(), String> {
    let args = parse_args(
        a,
        &[
            "vin", "weight", "area", "cd", "crr", "rotating", "limit", "label", "adapter", "gps",
            "seconds", "record", "can", "protocol",
        ],
    )?;
    match args.pos.first().map(String::as_str) {
        Some("setup") => setup(&args),
        Some("pull") => pull(&args),
        Some("log") => log(&args),
        Some("list") => list(&args),
        Some("compare") => compare(&args),
        _ => Err(USAGE.into()),
    }
}

fn setup_words(s: &Setup) -> String {
    format!(
        "Weight with driver and fuel {:.0} lb, frontal area {:.1} sq ft, drag coefficient {:.2}, rolling resistance {:.3}, rotating mass +{:.0} %{}.",
        s.weight_lb,
        s.frontal_area_ft2,
        s.cd,
        s.rolling_resistance,
        s.rotating_pct,
        s.rpm_limit
            .map(|l| format!(", rev limit {l:.0} rpm"))
            .unwrap_or_default()
    )
}

fn setup(args: &crate::Args) -> Result<(), String> {
    let (vin, dir) = vehicle(args.opt("vin"))?;
    let old = Setup::load(&dir)?;
    let (w, ar, cd) = (num(args, "weight")?, num(args, "area")?, num(args, "cd")?);
    let (crr, rot, lim) = (
        num(args, "crr")?,
        num(args, "rotating")?,
        num(args, "limit")?,
    );
    if [w, ar, cd, crr, rot, lim].iter().all(Option::is_none) {
        match old {
            Some(s) => println!("{vin}: {}", setup_words(&s)),
            None => println!(
                "{vin}: nothing entered yet. Enter it with: icarus dyno setup --weight LB --area SQFT --cd CD\n(weight with driver and fuel; a Tacoma's frontal area is about 29 sq ft with a drag coefficient near 0.38; look yours up or measure it)"
            ),
        }
        return Ok(());
    }
    let new = Setup {
        weight_lb: w
            .or(old.as_ref().map(|o| o.weight_lb))
            .ok_or("--weight is needed (pounds, with driver and fuel)")?,
        frontal_area_ft2: ar
            .or(old.as_ref().map(|o| o.frontal_area_ft2))
            .ok_or("--area is needed (square feet)")?,
        cd: cd
            .or(old.as_ref().map(|o| o.cd))
            .ok_or("--cd is needed (drag coefficient)")?,
        rolling_resistance: crr
            .or(old.as_ref().map(|o| o.rolling_resistance))
            .unwrap_or(0.012),
        rotating_pct: rot.or(old.as_ref().map(|o| o.rotating_pct)).unwrap_or(5.0),
        rpm_limit: lim.or(old.as_ref().and_then(|o| o.rpm_limit)),
    };
    let f = new.save(&dir)?;
    println!("{vin}: saved in {}\n{}", f.display(), setup_words(&new));
    Ok(())
}

/// The setup and the drivetrain for a vehicle, what is missing said in words.
fn inputs(
    vin: &str,
    dir: &std::path::Path,
) -> Result<(Setup, Option<derived::Drivetrain>), String> {
    let s = Setup::load(dir)?.ok_or(
        "no weight, frontal area or drag coefficient entered for this vehicle: icarus dyno setup --weight LB --area SQFT --cd CD",
    )?;
    let d = match derived::drivetrain(vin) {
        Ok(d) => {
            if let Some(c) = d.caution() {
                eprintln!("note: {c}.");
            }
            Some(d)
        }
        Err(e) => {
            eprintln!("note: the gear is not worked out ({e}); the speed reading is used as it is");
            None
        }
    };
    Ok((s, d))
}

fn now() -> String {
    fuel::now(true)
}

fn keep(run: &Run, dir: &std::path::Path) -> Result<(), String> {
    print!("{}", run.words());
    let f = run.save(dir)?;
    println!("Kept in {}", f.display());
    Ok(())
}

/// `--seconds`: 40 without it; a number from 1 to 300 (anything else is an error, a value outside is held to it).
fn seconds(args: &crate::Args) -> Result<f64, String> {
    let v = num(args, "seconds")?.unwrap_or(40.0);
    if !v.is_finite() {
        return Err("--seconds needs a number from 1 to 300".into());
    }
    Ok(v.clamp(MIN_SECONDS, MAX_SECONDS))
}

/// Stops a pull with no rev limit saved unless I said `--no-limit`: the recording only stops short of a limit it knows.
fn require_limit(setup: &Setup, no_limit: bool) -> Result<(), String> {
    if setup.rpm_limit.is_some() {
        return Ok(());
    }
    if no_limit {
        eprintln!("WARNING: no rev limit is saved, so nothing stops this recording short of it: lift well before the limiter yourself.");
        return Ok(());
    }
    Err("no rev limit is saved for this vehicle, and the recording stops short of the limiter only when it knows it: icarus dyno setup --limit RPM (or --no-limit to pull without that stop, lifting well before the limiter yourself)".into())
}

fn pull(args: &crate::Args) -> Result<(), String> {
    println!("{}\n", dyno::SAFETY);
    let mut link = connect(args)?;
    let vin = match args.opt("vin") {
        Some(v) => vin::decode(v)?.vin,
        None => j1979::vin(&mut *link)
            .ok()
            .flatten()
            .ok_or("the vehicle did not give its VIN: --vin VIN")?,
    };
    let (vin, dir) = fuel::which_vehicle(Some(&vin))?;
    let (setup, drivetrain) = inputs(&vin, &dir)?;
    require_limit(&setup, args.opt("no-limit").is_some())?;
    let seconds = seconds(args)?;
    let follower = args
        .opt("gps")
        .map(icarus_obd::gps::Follower::start)
        .transpose()?;
    let gps_speed = follower.as_ref().map(|f| move || f.cells()[2]);
    let gps_ref: Option<&dyn Fn() -> Option<f64>> =
        gps_speed.as_ref().map(|g| g as &dyn Fn() -> Option<f64>);
    eprintln!("Recording for up to {seconds:.0} s: start the pull now, from a steady low speed, and lift well before the rev limiter (Ctrl+C stops).");
    let raw = dyno::record_pull(
        &mut *link,
        gps_ref,
        setup.rpm_limit,
        seconds,
        &icarus_obd::actuator::interrupted,
    )?;
    let p = dyno::best_stretch(&raw).ok_or(format!(
        "no pull in what was recorded ({} readings): the engine speed must climb at least {:.0} rpm, {:.0} rpm a second",
        raw.samples.len(),
        dyno::MIN_SPAN_RPM,
        dyno::MIN_RISE_RPM_S
    ))?;
    let label = args.opt("label").unwrap_or("pull");
    let run = dyno::analyze(&p, &setup, drivetrain.as_ref(), label, &now())?;
    keep(&run, &dir)
}

fn log(args: &crate::Args) -> Result<(), String> {
    let file = args.pos.get(1).ok_or(USAGE)?;
    let (vin, dir) = vehicle(args.opt("vin"))?;
    let path = crate::fuel::resolve(file, &drivelog::folders())?;
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let series = drivelog::series(&text)?;
    let pulls = dyno::pulls_in_series(&series, args.opt("prefer-gps").is_some());
    if pulls.is_empty() {
        return Err(format!(
            "no pull in {}: it needs engine speed and vehicle speed, with the engine speed climbing at least {:.0} rpm, {:.0} rpm a second",
            path.display(),
            dyno::MIN_SPAN_RPM,
            dyno::MIN_RISE_RPM_S
        ));
    }
    let (setup, drivetrain) = inputs(&vin, &dir)?;
    let base = args.opt("label").map(str::to_string).unwrap_or_else(|| {
        path.file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "log".into())
    });
    println!("{} pull(s) in {}\n", pulls.len(), path.display());
    for (i, p) in pulls.iter().enumerate() {
        let label = if pulls.len() == 1 {
            base.clone()
        } else {
            format!("{base}-{}", i + 1)
        };
        match dyno::analyze(p, &setup, drivetrain.as_ref(), &label, &now()) {
            Ok(run) if args.opt("nosave").is_some() => print!("{}", run.words()),
            Ok(run) => keep(&run, &dir)?,
            Err(e) => println!("{label}: {e}"),
        }
    }
    Ok(())
}

fn list(args: &crate::Args) -> Result<(), String> {
    let (vin, dir) = vehicle(args.opt("vin"))?;
    let runs = dyno::runs_in(&dir);
    if runs.is_empty() {
        println!("{vin}: no dyno runs kept yet (icarus dyno pull, or icarus dyno log FILE)");
    }
    for (i, (_, r)) in runs.iter().enumerate() {
        println!(
            "{:>2}  {}  {}  peak {:.0} hp at {:.0} rpm, {:.0} lb-ft at {:.0} rpm (about {:.0} %)",
            i + 1,
            r.date,
            r.label,
            r.peak_hp,
            r.peak_hp_rpm,
            r.peak_lbft,
            r.peak_lbft_rpm,
            r.band_pct
        );
    }
    Ok(())
}

fn pick(which: &str, dir: &std::path::Path) -> Result<Run, String> {
    // a file only when it is written as a path (a separator or .toml): a label like `stock` is never a file here
    let as_path = which.contains(['/', '\\']) || which.ends_with(".toml");
    if as_path && std::path::Path::new(which).is_file() {
        return Run::load(std::path::Path::new(which));
    }
    let runs = dyno::runs_in(dir);
    if let Ok(n) = which.parse::<usize>() {
        return runs
            .into_iter()
            .nth(n.wrapping_sub(1))
            .map(|(_, r)| r)
            .ok_or(format!("no run number {n} (icarus dyno list)"));
    }
    runs.into_iter()
        .rev()
        .map(|(_, r)| r)
        .find(|r| r.label == which)
        .ok_or(format!("no run labeled {which} (icarus dyno list)"))
}

fn compare(args: &crate::Args) -> Result<(), String> {
    let (_, dir) = vehicle(args.opt("vin"))?;
    let (Some(a), Some(b)) = (args.pos.get(1), args.pos.get(2)) else {
        return Err(USAGE.into());
    };
    print!("{}", dyno::compare(&pick(a, &dir)?, &pick(b, &dir)?));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use icarus_obd::dyno::SETUP_FILE;

    #[test]
    fn the_setup_command_keeps_what_is_entered_per_vehicle() {
        let dir = icarus_obd::TestDir::new("dyno-cli");
        let args = parse_args(
            &[
                "setup".into(),
                "--weight".into(),
                "4600".into(),
                "--area".into(),
                "29".into(),
                "--cd".into(),
                "0.38".into(),
            ],
            &["vin", "weight", "area", "cd", "crr", "rotating", "limit"],
        )
        .unwrap();
        let (w, ar, cd) = (
            num(&args, "weight").unwrap(),
            num(&args, "area").unwrap(),
            num(&args, "cd").unwrap(),
        );
        assert_eq!((w, ar, cd), (Some(4600.0), Some(29.0), Some(0.38)));
        let s = Setup {
            weight_lb: 4600.0,
            frontal_area_ft2: 29.0,
            cd: 0.38,
            rolling_resistance: 0.012,
            rotating_pct: 5.0,
            rpm_limit: None,
        };
        s.save(dir.path()).unwrap();
        assert!(dir.path().join(SETUP_FILE).is_file());
        assert!(setup_words(&s).contains("4600 lb"));
        assert!(num(
            &parse_args(&["--cd".into(), "x".into()], &["cd"]).unwrap(),
            "cd"
        )
        .is_err());
    }

    #[test]
    fn seconds_and_the_limit_are_held_to_sane_values() {
        let a = |v: &str| parse_args(&["--seconds".into(), v.into()], &["seconds"]).unwrap();
        assert_eq!(seconds(&a("0")).unwrap(), 1.0);
        assert_eq!(seconds(&a("-5")).unwrap(), 1.0);
        assert_eq!(seconds(&a("9999")).unwrap(), 300.0);
        assert_eq!(seconds(&a("40")).unwrap(), 40.0);
        assert!(seconds(&a("NaN")).is_err());
        assert!(seconds(&a("inf")).is_err());
        assert_eq!(
            seconds(&parse_args(&[], &["seconds"]).unwrap()).unwrap(),
            40.0
        );
        let mut s = Setup {
            weight_lb: 4600.0,
            frontal_area_ft2: 29.0,
            cd: 0.38,
            rolling_resistance: 0.012,
            rotating_pct: 5.0,
            rpm_limit: None,
        };
        assert!(require_limit(&s, false).unwrap_err().contains("--no-limit"));
        assert!(require_limit(&s, true).is_ok());
        s.rpm_limit = Some(5600.0);
        assert!(require_limit(&s, false).is_ok());
    }

    #[test]
    fn a_label_is_not_taken_for_a_file_in_the_current_folder() {
        let dir = icarus_obd::TestDir::new("dyno-pick-file");
        let mk = |label: &str| Run {
            label: label.into(),
            date: "2026-01-01 10:00:00".into(),
            speed_from: "x".into(),
            gear: None,
            correction: 1.0,
            corrected: true,
            weight_lb: 4600.0,
            points: vec![
                icarus_obd::dyno::Point {
                    rpm: 2000.0,
                    hp: 100.0,
                    lbft: 262.0,
                },
                icarus_obd::dyno::Point {
                    rpm: 3000.0,
                    hp: 150.0,
                    lbft: 262.0,
                },
                icarus_obd::dyno::Point {
                    rpm: 4000.0,
                    hp: 190.0,
                    lbft: 250.0,
                },
            ],
            peak_hp: 190.0,
            peak_hp_rpm: 4000.0,
            peak_lbft: 262.0,
            peak_lbft_rpm: 2000.0,
            band_pct: 5.0,
            notes: vec![],
        };
        let f = mk("stock").save(dir.path()).unwrap();
        assert_eq!(
            pick(f.to_str().unwrap(), dir.path()).unwrap().label,
            "stock"
        );
        assert_eq!(pick("stock", dir.path()).unwrap().label, "stock");
        // a bare name is looked up as a label, never as a file: a missing label stays an error
        assert!(pick("stock.toml", dir.path()).is_err());
        let mut bad = mk("bad");
        bad.points.clear();
        let g = bad.save(dir.path()).unwrap();
        assert!(pick(g.to_str().unwrap(), dir.path()).is_err());
    }

    #[test]
    fn runs_are_picked_by_number_or_label() {
        let dir = icarus_obd::TestDir::new("dyno-pick");
        let mk = |label: &str, date: &str| Run {
            label: label.into(),
            date: date.into(),
            speed_from: "x".into(),
            gear: None,
            correction: 1.0,
            corrected: true,
            weight_lb: 4600.0,
            points: [2000.0, 3000.0, 4000.0]
                .map(|rpm| icarus_obd::dyno::Point {
                    rpm,
                    hp: 100.0,
                    lbft: 262.0,
                })
                .to_vec(),
            peak_hp: 200.0,
            peak_hp_rpm: 5000.0,
            peak_lbft: 200.0,
            peak_lbft_rpm: 4000.0,
            band_pct: 5.0,
            notes: vec![],
        };
        mk("stock", "2026-01-01 10:00:00").save(dir.path()).unwrap();
        mk("intake", "2026-01-02 10:00:00")
            .save(dir.path())
            .unwrap();
        assert_eq!(pick("1", dir.path()).unwrap().label, "stock");
        assert_eq!(pick("intake", dir.path()).unwrap().label, "intake");
        assert!(pick("3", dir.path()).is_err());
        assert!(pick("nope", dir.path()).is_err());
    }
}
