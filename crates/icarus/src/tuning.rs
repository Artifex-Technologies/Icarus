//! The tuning side of `icarus logs` and `icarus garage`: a drive's full-throttle stretches with commanded and measured
//! lambda (`logs wot`, ICA-114), its derived values (`logs derived`, ICA-119: manifold vacuum, AFR as lambda x 14.7,
//! total trims, the gear in use), drives pooled by the calibration that ran them (`logs compare --by-calibration`, ICA-113),
//! and what the garage keeps for them: a vehicle's gear ratios (`garage gears`, its `gearing.toml`) and the calibrations
//! its modules have reported (`garage calibrations`, its `calibrations.toml`). Only files are read and written; nothing
//! is sent to a vehicle.

use crate::parse_args;
use icarus_obd::drivelog::{self, compare, wot};
use icarus_obd::{calibration, derived};

pub const WOT_USAGE: &str =
    "usage: icarus logs wot FILE [--pedal 90] [--throttle 70] [--margin 0.03]   (a recording's path, or its file name in the logs folders)";
pub const DERIVED_USAGE: &str = "usage: icarus logs derived FILE [--vin VIN]";
const GEARS_USAGE: &str = "usage: icarus garage gears [VIN] FIRST SECOND... [--axle 3.91] [--tire 265/70R17] [--revs-per-mile 640]   (each forward gear's ratio, first gear first, from the service manual)
       icarus garage gears [VIN]        what is entered
       icarus garage gears [VIN] off    forget it";

/// The vehicle a garage command is about: the VIN given first, else the one vehicle with a folder; its folder when it has
/// one, and the words after the VIN.
fn vehicle<'a>(
    a: &'a [String],
    command: &str,
) -> Result<(String, Option<std::path::PathBuf>, &'a [String]), String> {
    let (given, rest) = match a.first().map(|w| icarus_obd::vin::decode(w)) {
        Some(Ok(i)) => (Some(i.vin), &a[1..]),
        _ => (None, a),
    };
    // the fuel commands take the VIN as --vin; here it is the first word
    let (vin, dir) = icarus_obd::fuel::which_vehicle(given.as_deref())
        .map_err(|e| e.replace("--vin VIN", &format!("icarus garage {command} VIN")))?;
    Ok((vin, dir.is_dir().then_some(dir), rest))
}

fn file(args: &crate::Args, usage: &str) -> Result<std::path::PathBuf, String> {
    let [_, f] = args.pos.as_slice() else {
        return Err(usage.into());
    };
    crate::fuel::resolve(f, &drivelog::folders())
}

/// `icarus logs wot FILE`: each full-throttle stretch with commanded and measured lambda, a lean one flagged.
pub fn cmd_wot(args: &crate::Args) -> Result<(), String> {
    let path = file(args, WOT_USAGE)?;
    let number = |name: &str, lo: f64, hi: f64, what: &str| {
        args.opt(name)
            .map(|v| {
                v.trim()
                    .trim_end_matches('%')
                    .parse::<f64>()
                    .ok()
                    .filter(|x| (lo..=hi).contains(x))
                    .ok_or(format!("--{name} needs {what}"))
            })
            .transpose()
    };
    let d = wot::Options::default();
    let options = wot::Options {
        throttle: number(
            "throttle",
            1.0,
            100.0,
            "a throttle position in percent, 1 to 100",
        )?
        .unwrap_or(d.throttle),
        pedal: number(
            "pedal",
            1.0,
            100.0,
            "an accelerator pedal position in percent, 1 to 100",
        )?
        .unwrap_or(d.pedal),
        margin: number(
            "margin",
            0.001,
            1.0,
            "a lambda difference over 0, like 0.03",
        )?
        .unwrap_or(d.margin),
    };
    print!("{}", wot::summarize_file(&path, options)?);
    Ok(())
}

/// `icarus logs derived FILE`: manifold vacuum, AFR (lambda x 14.7), total trims and the gear in use, worked out from the
/// recording; the gear from the ratios entered for its vehicle (`--vin`, else the recording's own vehicle).
pub fn cmd_derived(args: &crate::Args) -> Result<(), String> {
    let path = file(args, DERIVED_USAGE)?;
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let s = drivelog::series(&text)?;
    let drivetrain = match args.opt("vin") {
        Some(v) => Some(derived::drivetrain(&icarus_obd::vin::decode(v)?.vin)),
        None => derived::drivetrain_of_recording(Some(&path), &text),
    };
    let name = path
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    print!("{}", derived::words(&name, &s, drivetrain.as_ref()));
    Ok(())
}

/// `icarus logs compare --by-calibration`: the drives pooled by the calibration each ran, the one that ran first the one
/// the others are measured against.
pub fn compare_by_calibration(
    files: &[String],
    vin: Option<&str>,
    min_rows: usize,
    warm: &str,
) -> Result<(), String> {
    let (recs, unread, note) = crate::fuel::recordings(files, vin)?;
    let skipped = crate::fuel::left_out(&unread, note.as_deref());
    let (pools, unknown) = calibration::by_calibration(recs);
    let nameless = |n: usize| {
        if n == 0 {
            String::new()
        } else {
            format!(
                " ({n} recording{} naming no calibration: recorded before Icarus wrote the line, or on a vehicle that \
                 gives none)",
                if n == 1 { "" } else { "s" }
            )
        }
    };
    if pools.len() < 2 {
        return Err(format!(
            "comparing by calibration needs drives on two calibrations or more; found {}{}",
            match pools.first() {
                Some(p) => format!("one, {}", p.0),
                None => "none".to_string(),
            },
            nameless(unknown.len())
        ) + skipped.trim_end());
    }
    let c = compare::compare_pooled(&pools, min_rows)?;
    print!("{}", compare::words(&c, warm));
    if !unknown.is_empty() {
        println!("\nLeft out, naming no calibration: {}", unknown.join(", "));
    }
    print!("{skipped}");
    Ok(())
}

/// `icarus garage gears [VIN] ...`: the vehicle's gear ratios, as entered from its service manual.
pub fn cmd_gears(a: &[String]) -> Result<(), String> {
    let (vin, dir, rest) = vehicle(a, "gears")?;
    let args = parse_args(rest, &["axle", "tire", "revs-per-mile"])?;
    let number = |name: &str| {
        args.opt(name)
            .map(|v| {
                v.trim()
                    .parse::<f64>()
                    .map_err(|_| format!("--{name} needs a number\n{GEARS_USAGE}"))
            })
            .transpose()
    };
    let (axle, revs) = (number("axle")?, number("revs-per-mile")?);
    let tire = args.opt("tire").map(str::to_string);
    let changing = axle.is_some() || revs.is_some() || tire.is_some();
    if args.pos == ["off"] {
        // a guest session changes nothing kept for any vehicle (ICA-172)
        icarus_obd::guest::writes("the vehicle's gearing")?;
        if let Some(d) = &dir {
            match std::fs::remove_file(d.join(derived::FILE)) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("{}: {e}", d.join(derived::FILE).display())),
            }
        }
        println!("{vin}: gearing forgotten.");
        return Ok(());
    }
    if args.pos.is_empty() && !changing {
        let g = match &dir {
            Some(d) => derived::load(d)?,
            None => derived::Gearing::default(),
        };
        if g.is_empty() {
            println!("{vin}: no gearing entered yet.\n{GEARS_USAGE}");
            return Ok(());
        }
        println!("{vin}: {}.", g.words());
        match derived::drivetrain(&vin) {
            Ok(d) => {
                println!(
                    "The gear by ratio is worked out with axle {}, {:.0} tire revolutions a mile and the speed reading \
                     x{:.3}: a gear is named where the ratio seen stays within {:.0} % of its own for {} rows in a row \
                     (a locked converter). A higher gear slipping steadily by the step between two ratios reads as the \
                     lower one: where a recording holds the transmission's own gear value, that is the gear in use.",
                    d.axle,
                    d.revs_per_mile,
                    d.speed_factor,
                    d.tolerance() * 100.0,
                    derived::GEAR_HOLD_ROWS
                );
                if let Some(c) = d.caution() {
                    println!("Note: {c}.");
                }
                // what each gear turns the engine at a highway speed, to check against the tachometer
                for k in 1..=d.ratios.len() {
                    if let Some(rpm) = d.rpm_in(k, 60.0) {
                        println!("  gear {k} ({}): {rpm:.0} rpm at 60 mph", d.ratios[k - 1]);
                    }
                }
            }
            Err(e) => println!("The gear by ratio is not worked out yet: {e}."),
        }
        return Ok(());
    }
    let ratios = args
        .pos
        .iter()
        .map(|w| derived::parse_ratios(w))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("{e}\n{GEARS_USAGE}"))?
        .concat();
    // a guest session saves nothing (ICA-172): said before a folder is made for the vehicle
    icarus_obd::guest::writes("the vehicle's gearing")?;
    let dir = match dir {
        Some(d) => d,
        None => icarus_obd::garage::ensure(&vin)
            .map_err(|e| format!("{vin}: its folder could not be made: {e}"))?,
    };
    let (g, path) = derived::update(&dir, |g| {
        if !ratios.is_empty() {
            g.transmission = ratios;
        }
        if axle.is_some() {
            g.axle = axle;
        }
        if tire.is_some() {
            g.tire = tire;
        }
        if revs.is_some() {
            g.revs_per_mile = revs;
        }
        Ok(())
    })?;
    println!("{vin}: saved: {}.\n({})", g.words(), path.display());
    match derived::drivetrain(&vin) {
        Ok(d) => {
            if let Some(c) = d.caution() {
                println!("Note: {c}.");
            }
        }
        Err(e) => println!("Note: the gear by ratio is not worked out yet: {e}."),
    }
    Ok(())
}

/// `icarus garage calibrations [VIN]`: every calibration the vehicle's modules have reported, with when.
pub fn cmd_calibrations(a: &[String]) -> Result<(), String> {
    let (vin, dir, rest) = vehicle(a, "calibrations")?;
    if !rest.is_empty() {
        return Err("usage: icarus garage calibrations [VIN]".into());
    }
    let h = match &dir {
        Some(d) => calibration::load(d)?,
        None => calibration::History::default(),
    };
    if h.seen.is_empty() {
        println!(
            "{vin}: no calibration kept yet (it is read and kept each time Icarus connects: the window, icarus record)."
        );
        return Ok(());
    }
    let latest = h.latest().map(|s| calibration::label(&s.modules));
    for s in &h.seen {
        let now = if Some(calibration::label(&s.modules)) == latest {
            "  (the one last seen)"
        } else {
            ""
        };
        println!("{}{now}", s.words());
    }
    if let Some(d) = dir {
        println!("({})", d.join(calibration::FILE).display());
    }
    Ok(())
}
