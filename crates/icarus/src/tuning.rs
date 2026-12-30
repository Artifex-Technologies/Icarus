//! The tuning side of `icarus logs` and `icarus garage`: a drive's full-throttle stretches with commanded and measured
//! lambda (`logs wot`, ICA-114), its derived values (`logs derived`, ICA-119: manifold vacuum, AFR as lambda x 14.7,
//! total trims, the gear in use), a drive on a table's own axes (`logs histogram`, ICA-120), drives pooled by the
//! calibration that ran them (`logs compare --by-calibration`, ICA-113),
//! and what the garage keeps for them: a vehicle's gear ratios (`garage gears`, its `gearing.toml`) and the calibrations
//! its modules have reported (`garage calibrations`, its `calibrations.toml`). Only files are read and written; nothing
//! is sent to a vehicle.

use crate::parse_args;
use icarus_obd::drivelog::{self, compare, onmap, preview, wot};
use icarus_obd::{calibration, channels, derived};

pub const WOT_USAGE: &str =
    "usage: icarus logs wot FILE [--vin VIN] [--pedal 90] [--throttle 70] [--margin 0.03]   (a recording's path, or its file name in the logs folders)";
const MLG_USAGE: &str = "usage: icarus logs mlg FILE [--out OUT.mlg] [--with-gps]";
pub const DERIVED_USAGE: &str = "usage: icarus logs derived FILE [--vin VIN]";
pub const HISTOGRAM_USAGE: &str = "usage: icarus logs histogram FILE IMAGE.bin DEF.xdf|.a2l TABLE [--x COLUMN] [--y COLUMN] [--value COLUMN] [--min-hits 10] [--clamp]
   FILE: a recording's path, or its file name in the logs folders. TABLE: a map or a curve of the definition, by its title.
   --x, --y: the recording's column that goes along the table's columns and along its rows (\"engine speed\"; enough of the name to fit one column).
   --value: the column to average in each cell (\"total fuel trim, bank 1\"); left out, the readings are only counted.
   --min-hits: the fewest readings a cell's average is given for. --clamp: count the readings past the ends of the axes in the edge cells.";
const PEDAL_USAGE: &str = "usage: icarus garage pedal [VIN] PERCENT    what the accelerator pedal reads (live data's \"Accelerator pedal position D\") once it counts as floored
       icarus garage pedal [VIN]            what is kept
       icarus garage pedal [VIN] off        forget it: 90 % counts again";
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
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    // what counts as floored on the recording's own vehicle (ICA-270)
    let d = match args.opt("vin") {
        Some(v) => {
            let vin = icarus_obd::vin::decode(v)?.vin;
            wot::Options::of_vehicle(Some(&icarus_obd::fuel::which_vehicle(Some(&vin))?.1))?
        }
        None => wot::Options::of_recording(Some(&path), &text)?,
    };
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
    let own = channels::mine()?;
    if !own.is_empty() {
        let all = derived::extended(s, drivetrain.as_ref().and_then(|d| d.as_ref().ok()));
        print!("\n{}", channels::words(&all, &own));
    }
    Ok(())
}

/// A recording with my own channels as columns (ICA-293); one that cannot be worked out is said.
fn with_channels(s: drivelog::Series) -> Result<drivelog::Series, String> {
    let (s, said) = channels::extended(s, &channels::mine()?);
    for l in said {
        eprintln!("note: {l}");
    }
    Ok(s)
}

const CHANNELS_USAGE: &str =
    "usage: icarus channels [add NAME UNIT FORMULA | remove NAME]   (add Boost psi \"({0B} - {33}) * 0.1450377\")";

/// `icarus channels`: values of my own, worked out by formula (ICA-293), listed, added and removed.
pub fn cmd_channels(a: &[String]) -> Result<(), String> {
    let path = channels::file().ok_or("no home folder")?;
    let words: Vec<&str> = a.iter().map(String::as_str).collect();
    let list = match words.as_slice() {
        [] => channels::load(&path)?,
        ["add", name, unit, formula] => channels::update(&path, |l| {
            l.push(channels::Channel {
                name: name.trim().into(),
                unit: unit.trim().into(),
                formula: formula.trim().into(),
            });
            Ok(())
        })?,
        ["remove", name] => channels::update(&path, |l| channels::remove(l, name))?,
        _ => return Err(CHANNELS_USAGE.into()),
    };
    if list.is_empty() {
        println!("No channels of my own.\n{CHANNELS_USAGE}");
    }
    for c in &list {
        let takes: Vec<String> = c.inputs.iter().map(channels::Input::words).collect();
        println!(
            "{} = {}   (takes {})",
            c.channel.column(),
            c.channel.formula,
            takes.join(", ")
        );
    }
    Ok(())
}

/// `icarus logs mlg FILE [--out OUT.mlg] [--with-gps]` (ICA-293): the recording as a log MegaLogViewer opens, in a new file.
pub fn cmd_mlg(args: &crate::Args) -> Result<(), String> {
    use std::io::Write;
    let path = file(args, MLG_USAGE)?;
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let s = drivelog::series(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let s = with_channels(s)?;
    let made = drivelog::mlg::write(&s, args.opt("with-gps").is_some())?;
    let out = args
        .opt("out")
        .map_or_else(|| path.with_extension("mlg"), std::path::PathBuf::from);
    std::fs::File::create_new(&out)
        .and_then(|mut f| f.write_all(&made.bytes))
        .map_err(|e| format!("{}: {e}", out.display()))?;
    println!(
        "Wrote {}: {} readings of {} value(s), in the units recorded.",
        out.display(),
        s.t.len(),
        made.fields.len() - 1
    );
    if !made.place.is_empty() {
        println!(
            "Left out, since they say where the vehicle was: {} (--with-gps keeps them).",
            made.place.join(", ")
        );
    }
    if !made.empty.is_empty() {
        println!(
            "Left out, with no number in them: {}.",
            made.empty.join(", ")
        );
    }
    Ok(())
}

/// `icarus logs histogram FILE IMAGE DEF TABLE`: the recording's readings counted on the table's own axes, as the
/// image has them, and a value averaged in each cell. The derived values (total trims and the rest) can be named too.
pub fn cmd_histogram(args: &crate::Args) -> Result<(), String> {
    let [_, file, image, defp, title] = args.pos.as_slice() else {
        return Err(HISTOGRAM_USAGE.into());
    };
    let path = crate::fuel::resolve(file, &drivelog::folders())?;
    let min_hits = args
        .opt("min-hits")
        .map(|v| {
            v.parse::<usize>()
                .ok()
                .filter(|n| *n > 0)
                .ok_or("--min-hits needs a whole number of readings, 1 or more")
        })
        .transpose()?
        .unwrap_or(compare::MIN_ROWS);
    let def = crate::load_def(defp)?;
    let rom = icarus_core::rom::Rom::new(crate::load_image(image, Some(&def))?);
    let e = def.element(title).map_err(|e| e.to_string())?;
    let icarus_core::def::Kind::Table(t) = &e.kind else {
        return Err(format!(
            "\"{}\" is a single value or a switch: a histogram needs a map or a curve",
            e.title
        ));
    };
    let named = |err: icarus_core::def::DefError| format!("\"{}\": {err}", e.title);
    let map = def.map(&rom, t).map_err(named)?;
    let shown = def.table(&rom, t).map_err(named)?;
    let table = onmap::Table {
        title: &e.title,
        map: &map,
        x: &shown.x,
        y: &shown.y,
        x_units: def.axis_units(&t.x),
        y_units: def.axis_units(&t.y),
    };
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let s = derived::extended(
        drivelog::series(&text).map_err(|e| format!("{}: {e}", path.display()))?,
        None,
    );
    let s = with_channels(s)?;
    let name = path
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ask = onmap::Ask {
        x: args.opt("x"),
        y: args.opt("y"),
        value: args.opt("value"),
        min_hits,
        outside: if args.opt("clamp").is_some() {
            onmap::Outside::Edge
        } else {
            onmap::Outside::Apart
        },
    };
    print!("{}", onmap::histogram(&name, &s, &table, &ask)?);
    Ok(())
}

pub const REPLAY_USAGE: &str = "usage: icarus replay --def DEF.xdf|.a2l --stock STOCK.bin --edited EDITED.bin --log FILE --map TABLE --x COLUMN [--y COLUMN] [--limiter TITLE]
   A recorded drive's operating points run through the table as the stock image has it and as the edited one has it. A table-level preview, not an engine simulation. Reads files only; nothing is sent to a vehicle.
   --map: a map or curve of the definition, by its title. --x, --y: the recording's column that goes along the table's columns and along its rows (its unit in brackets must be the axis's unit).
   --limiter: a single value of the definition (the rev limit, in rpm) whose raising past the highest engine speed logged is flagged.";

/// One value of a definition in an image: a constant by its title.
fn constant(
    def: &icarus_core::def::Definition,
    rom: &icarus_core::rom::Rom,
    title: &str,
) -> Result<f64, String> {
    let e = def.element(title).map_err(|e| e.to_string())?;
    let icarus_core::def::Kind::Constant(d) = &e.kind else {
        return Err(format!("\"{}\" is not a single value", e.title));
    };
    let v = def
        .values(rom, d)
        .map_err(|x| format!("\"{}\": {x}", e.title))?;
    Ok(v[0][0])
}

/// `icarus replay --def --stock --edited --log --map` (ICA-150): a drive through the stock and the edited table, with
/// what looks risky flagged.
pub fn cmd_replay(args: &crate::Args) -> Result<(), String> {
    print!("{}", replay_text(args)?);
    Ok(())
}

/// What `cmd_replay` prints.
fn replay_text(args: &crate::Args) -> Result<String, String> {
    let need = |n: &str| {
        args.opt(n)
            .ok_or_else(|| format!("--{n} is needed\n{REPLAY_USAGE}"))
    };
    let (defp, stock, edited, log, title) = (
        need("def")?,
        need("stock")?,
        need("edited")?,
        need("log")?,
        need("map")?,
    );
    let def = crate::load_def(defp)?;
    let rom_of = |p: &str| -> Result<icarus_core::rom::Rom, String> {
        Ok(icarus_core::rom::Rom::new(crate::load_image(
            p,
            Some(&def),
        )?))
    };
    let (rs, re) = (rom_of(stock)?, rom_of(edited)?);
    let e = def.element(title).map_err(|e| e.to_string())?;
    let icarus_core::def::Kind::Table(t) = &e.kind else {
        return Err(format!(
            "\"{}\" is a single value or a switch: a preview needs a map or a curve",
            e.title
        ));
    };
    let named = |err: icarus_core::def::DefError| format!("\"{}\": {err}", e.title);
    let (ms, me) = (
        def.map(&rs, t).map_err(named)?,
        def.map(&re, t).map_err(named)?,
    );
    let shown = def.table(&rs, t).map_err(named)?;
    let limiter = args
        .opt("limiter")
        .map(|l| {
            Ok::<_, String>(preview::Limiter {
                stock: constant(&def, &rs, l)?,
                edited: constant(&def, &re, l)?,
            })
        })
        .transpose()?;
    let limiter_unit = args
        .opt("limiter")
        .and_then(|l| def.element(l).ok())
        .and_then(|e| match &e.kind {
            icarus_core::def::Kind::Constant(d) => Some(d.units.clone()),
            _ => None,
        })
        .unwrap_or_default();
    let path = crate::fuel::resolve(log, &drivelog::folders())?;
    let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let s = derived::extended(
        drivelog::series(&text).map_err(|e| format!("{}: {e}", path.display()))?,
        None,
    );
    let s = with_channels(s)?;
    let ask = preview::Ask {
        x: args.opt("x"),
        y: args.opt("y"),
        limiter,
        limiter_unit: &limiter_unit,
    };
    let (xu, yu) = (def.axis_units(&t.x), def.axis_units(&t.y));
    let p = preview::preview(&s, &ms, &me, xu, yu, &ask)?;
    let col = |c: Option<&str>| {
        c.and_then(|n| onmap::column(&s, n).ok())
            .map(|i| s.names[i].clone())
            .unwrap_or_default()
    };
    let name = path
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(preview::words(
        &name,
        &e.title,
        &p,
        &shown.x,
        &shown.y,
        [&col(ask.x), &col(ask.y)],
        [xu, yu],
    ))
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

/// `icarus garage pedal [VIN] ...` (ICA-270): what the pedal reads when it counts as floored on this vehicle, for the
/// full-throttle stretches (`logs wot`, the Drive logs page) and the pulls (`dyno log`).
pub fn cmd_pedal(a: &[String]) -> Result<(), String> {
    let (vin, dir, rest) = vehicle(a, "pedal")?;
    let kept = |g: Option<f64>| match g {
        Some(p) => format!("{vin}: the pedal counts as floored from {p} % on."),
        None => format!(
            "{vin}: no figure of its own: the pedal counts as floored from {:.0} % on.",
            wot::FULL_PEDAL
        ),
    };
    let new = match rest {
        [] => {
            let g = dir.as_deref().map(derived::load).transpose()?;
            println!("{}", kept(g.and_then(|g| g.full_pedal)));
            return Ok(());
        }
        [w] if w == "off" => None,
        [w] => Some(
            w.trim_end_matches('%')
                .parse::<f64>()
                .map_err(|_| format!("{w:?} is not a percentage\n{PEDAL_USAGE}"))?,
        ),
        _ => return Err(PEDAL_USAGE.into()),
    };
    icarus_obd::guest::writes("the vehicle's pedal figure")?;
    let dir = match (dir, new) {
        (Some(d), _) => d,
        // nothing kept, nothing to forget
        (None, None) => {
            println!("{}", kept(None));
            return Ok(());
        }
        (None, Some(_)) => icarus_obd::garage::ensure(&vin)
            .map_err(|e| format!("{vin}: its folder could not be made: {e}"))?,
    };
    let (g, path) = derived::update(&dir, |g| {
        g.full_pedal = new;
        Ok(())
    })?;
    println!("{}\n({})", kept(g.full_pedal), path.display());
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
        // the pedal's figure is not gearing: it stays
        let pedal = dir
            .as_deref()
            .and_then(|d| derived::load(d).ok())
            .and_then(|g| g.full_pedal);
        if let (Some(d), Some(_)) = (&dir, pedal) {
            derived::update(d, |g| {
                *g = derived::Gearing {
                    full_pedal: pedal,
                    ..Default::default()
                };
                Ok(())
            })?;
        } else if let Some(d) = &dir {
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

#[cfg(test)]
mod tests {
    /// ICA-151: `icarus garage gears VIN ...` and `garage calibrations VIN` by the simulated bench ECM's donor VIN or a
    /// blank VIN name no vehicle: refused before anything is written, no folder made.
    #[test]
    fn a_garage_command_refuses_a_vin_that_names_no_vehicle() {
        for vin in [icarus_obd::simecu::DONOR_VIN, "00000000000000000"] {
            let words = [vin.to_string(), "3.5".into(), "2.1".into()];
            let why = super::cmd_gears(&words).unwrap_err();
            assert!(why.contains("no vehicle folder"), "{vin}: {why}");
            let why = super::cmd_calibrations(&words[..1]).unwrap_err();
            assert!(why.contains("no vehicle folder"), "{vin}: {why}");
        }
        assert!(!icarus_obd::garage::vehicles()
            .iter()
            .any(|(v, _, _)| v == icarus_obd::simecu::DONOR_VIN));
    }

    /// ICA-150: `icarus replay` on written files (a definition, two images, a recording): the flags come out in words,
    /// and a column in another unit than the axis is refused.
    #[test]
    fn replay_runs_a_drive_through_the_stock_and_the_edited_table() {
        let dir = icarus_obd::TestDir::new("replay-cli");
        let def = r#"<XDFFORMAT version="1.70">
  <XDFHEADER><deftitle>Made up</deftitle><BASEOFFSET offset="0" subtract="0" />
    <DEFAULTS datasizeinbits="8" sigdigits="2" outputtype="1" signed="0" lsbfirst="0" float="0" /></XDFHEADER>
  <XDFTABLE uniqueid="0x20"><title>Spark</title>
    <XDFAXIS id="x"><EMBEDDEDDATA mmedaddress="0x00" mmedelementsizebits="8" /><indexcount>3</indexcount><units>rpm</units>
      <decimalpl>0</decimalpl><MATH equation="X*100"><VAR id="X" /></MATH></XDFAXIS>
    <XDFAXIS id="y"><EMBEDDEDDATA mmedaddress="0x08" mmedelementsizebits="8" /><indexcount>2</indexcount><units>%</units>
      <decimalpl>0</decimalpl><MATH equation="X"><VAR id="X" /></MATH></XDFAXIS>
    <XDFAXIS id="z"><EMBEDDEDDATA mmedaddress="0x10" mmedelementsizebits="8" mmedrowcount="2" mmedcolcount="3" />
      <MATH equation="X"><VAR id="X" /></MATH></XDFAXIS>
  </XDFTABLE>
  <XDFCONSTANT uniqueid="0x30"><title>Rev limit</title>
    <EMBEDDING_PLACEHOLDER/>
  </XDFCONSTANT>
</XDFFORMAT>"#
            .replace(
                "<EMBEDDING_PLACEHOLDER/>",
                r#"<EMBEDDEDDATA mmedaddress="0x20" mmedelementsizebits="8" /><units>rpm</units>
    <MATH equation="X*100"><VAR id="X" /></MATH>"#,
            );
        let mut stock = vec![0u8; 0x30];
        stock[..3].copy_from_slice(&[10, 20, 30]);
        stock[8..10].copy_from_slice(&[20, 60]);
        stock[0x10..0x16].copy_from_slice(&[10, 11, 12, 13, 14, 15]);
        stock[0x20] = 40;
        let mut edited = stock.clone();
        edited[0x12] = 25; // row 20 %, column 3000 rpm: no drive point there
        edited[0x20] = 70;
        let file = |name: &str, bytes: &[u8]| {
            let p = dir.path().join(name);
            std::fs::write(&p, bytes).unwrap();
            p.to_str().unwrap().to_string()
        };
        let log = file(
            "drive.csv",
            b"time_s,\"Engine speed [rpm]\",\"Engine load [%]\"\n0,1000,20\n1,2000,60\n2,2100,58\n",
        );
        let words = |x: &str, y: &str| {
            let a: Vec<String> = [
                "--def",
                &file("t.xdf", def.as_bytes()),
                "--stock",
                &file("stock.bin", &stock),
                "--edited",
                &file("edited.bin", &edited),
                "--log",
                &log,
                "--map",
                "Spark",
                "--limiter",
                "Rev limit",
                "--x",
                x,
                "--y",
                y,
            ]
            .map(String::from)
            .into();
            let args = crate::parse_args(
                &a,
                &["def", "stock", "edited", "log", "map", "x", "y", "limiter"],
            )
            .unwrap();
            super::replay_text(&args)
        };
        let out = words("engine speed", "engine load").unwrap();
        assert!(out.contains("not an engine simulation"), "{out}");
        assert!(out.contains("Never visited"), "{out}");
        assert!(out.contains("Limiter raised from 4000 to 7000"), "{out}");
        let e = words("engine speed", "engine speed").unwrap_err();
        assert!(e.contains("nothing is converted"), "{e}");
    }
}
