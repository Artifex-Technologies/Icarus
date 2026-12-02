//! `icarus bench` (ICA-193): a spare engine computer on a bench harness, checked before any work on it, read-only by
//! construction (`icarus_obd::bench`).

use super::parse_args;
use icarus_obd::bench;
use icarus_obd::lock;

const USAGE: &str = "usage: icarus bench check --adapter A [--volts LOW-HIGH] [--spread V]";

pub(crate) fn cmd_bench(a: &[String]) -> Result<(), String> {
    match a.first().map(String::as_str) {
        Some("check") => check(&a[1..]),
        _ => Err(USAGE.into()),
    }
}

/// `icarus bench check`: the adapter named on the line and judged before anything is opened, my confirmations typed,
/// then the check on a `BenchLink` with this run's session floor held, its baseline shown.
fn check(a: &[String]) -> Result<(), String> {
    // whatever the line or the Read-Only list says, this run changes nothing on any module (ICA-192's floor), and the
    // bench link refuses every change under it
    lock::hold_session_read_only();
    let args = parse_args(a, &["adapter", "volts", "spread"])?;
    if !args.pos.is_empty() {
        return Err(USAGE.into());
    }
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
    let b = bench::run(
        &mut link,
        &answers,
        &limits,
        &mut bench::Sleep,
        bench::power_folder().as_deref(),
        &mut |s| eprintln!("{s}"),
    )?;
    for l in b.lines() {
        println!("{l}");
    }
    Ok(())
}
