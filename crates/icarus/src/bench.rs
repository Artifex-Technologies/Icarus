//! `icarus bench` (ICA-193, ICA-194): a spare engine computer on a bench harness, checked before any work on it,
//! read-only by construction (`icarus_obd::bench`), and its baselines kept under its label in
//! `~/Documents/Icarus/Bench`, never under its donor's VIN.

use super::parse_args;
use icarus_obd::bench;

const USAGE: &str = "usage: icarus bench check LABEL --adapter A [--volts LOW-HIGH] [--spread V]
       icarus bench list
       icarus bench compare A B     (each a label: its newest; or a file: a path with a '/' or ending in .toml)";

pub(crate) fn cmd_bench(a: &[String]) -> Result<(), String> {
    match a.first().map(String::as_str) {
        Some("check") => check(&a[1..]),
        Some("list") if a.len() == 1 => list(),
        Some("compare") => match &a[1..] {
            [x, y] => compare(x, y),
            _ => Err(USAGE.into()),
        },
        _ => Err(USAGE.into()),
    }
}

/// `icarus bench check LABEL`: the label and the adapter named on the line and judged before anything is opened, my
/// confirmations typed, then the check on a `BenchLink` with this run a bench session (the session floor held), its
/// baseline shown and kept under the label.
fn check(a: &[String]) -> Result<(), String> {
    let args = parse_args(a, &["adapter", "volts", "spread"])?;
    let [label] = args.pos.as_slice() else {
        return Err(USAGE.into());
    };
    // whatever the line or the Read-Only list says, this run changes nothing on any module (ICA-192's floor, which
    // `hold` holds), keeps nothing under a VIN, and the bench link refuses every change under it
    bench::hold(label)?;
    let limits = bench::Limits::parse(args.opt("volts"), args.opt("spread"))?;
    // the adapter named here and nowhere else: ICARUS_ADAPTER and the remembered adapter are not asked
    let spec = args.opt("adapter");
    let target = bench::target(spec, &icarus_obd::port::ThisComputer)?;
    let spec = spec.unwrap_or_default();
    // a drive being recorded means an adapter is on a vehicle's port: not the bench's moment
    if !icarus_obd::port::is_simulated(spec)
        && icarus_obd::reclock::path().is_some_and(|p| icarus_obd::reclock::held_in(&p))
    {
        return Err(format!(
            "{} (a drive is being recorded): an adapter is on a vehicle, so no bench check now",
            icarus_obd::reclock::BUSY
        ));
    }
    icarus_obd::roles::Roles::load().may_talk(spec)?;
    // the questions are a person's to answer at a terminal: never piped in (the command's own tests, a test build,
    // type them through a pipe)
    if !icarus_obd::test_home_active() {
        use std::io::IsTerminal;
        bench::attended(std::io::stdin().is_terminal())?;
    }
    eprintln!(
        "Bench check (read-only: nothing is cleared or written). Answer each question by typing the answer; nothing is \
         assumed."
    );
    let answers = bench::Answers::ask(&mut std::io::stdin().lock(), &mut std::io::stderr())?;
    eprintln!(
        "connecting to {spec} (protocol 6 tried with ATTP6, not set with ATSP6; an adapter with its memory function on \
         still stores a tried protocol found valid as its default)..."
    );
    let (mut link, note) = bench::connect(&target)?;
    if let Some(n) = note {
        eprintln!("note: {n}");
    }
    let mut b = bench::run(
        &mut link,
        &answers,
        &limits,
        &mut bench::Sleep,
        bench::power_folder().as_deref(),
        &mut |s| eprintln!("{s}"),
    )?;
    b.label = label.clone();
    // a guest session (ICA-172) keeps nothing: the baseline is shown only
    if icarus_obd::guest::on() {
        for l in b.lines() {
            println!("{l}");
        }
        eprintln!("Baseline shown, not kept ({}).", icarus_obd::guest::SAID);
        return Ok(());
    }
    let p = bench::save_in(&bench::library(), &mut b)?;
    for l in b.lines() {
        println!("{l}");
    }
    println!("Baseline kept: {} (sealed with its SHA-256)", p.display());
    Ok(())
}

/// `icarus bench list`: every baseline kept, by label, each with when it was taken, its calibration IDs and whether
/// its seal holds.
fn list() -> Result<(), String> {
    let lib = bench::library();
    let files = bench::list_in(&lib);
    if files.is_empty() {
        println!(
            "No bench baselines in {} (icarus bench check LABEL --adapter A keeps one).",
            lib.display()
        );
        return Ok(());
    }
    for f in files {
        match bench::load(&f) {
            Ok((b, sealed)) => println!(
                "{}  {}  {}  {}",
                f.display(),
                b.taken,
                b.modules
                    .iter()
                    .flat_map(|m| m
                        .calibration_ids
                        .iter()
                        .map(move |c| format!("{} {c}", m.from)))
                    .collect::<Vec<_>>()
                    .join(", "),
                match sealed {
                    Ok(()) => "sealed".to_string(),
                    Err(why) => format!("NOT AS WRITTEN: {why}"),
                }
            ),
            Err(why) => println!("{}  could not be read: {why}", f.display()),
        }
    }
    Ok(())
}

/// `icarus bench compare A B`: what changed from A to B (`bench::compare`), each a baseline file or a label (its
/// newest), with a broken seal said first.
fn compare(x: &str, y: &str) -> Result<(), String> {
    let lib = bench::library();
    let (fa, fb) = (bench::find_in(&lib, x)?, bench::find_in(&lib, y)?);
    let (a, sa) = bench::load(&fa)?;
    let (b, sb) = bench::load(&fb)?;
    for (f, sealed) in [(&fa, sa), (&fb, sb)] {
        if let Err(why) = sealed {
            println!("{}: NOT AS WRITTEN: {why}", f.display());
        }
    }
    println!(
        "From {} ({}) to {} ({}):",
        fa.display(),
        a.taken,
        fb.display(),
        b.taken
    );
    for l in bench::compare(&a, &b).lines {
        println!("  {l}");
    }
    Ok(())
}
