//! `icarus realdash` (ICA-245): the vehicle's live values served as RealDash CAN frames over TCP, for RealDash on a phone,
//! a tablet or a Pi dash (icarus-obd's `realdash`). Read-only towards the vehicle: only the ordinary service 01 reads.

use crate::{connect, parse_args};
use icarus_obd::realdash::{self, Packer, Server};
use std::time::{Duration, Instant};

/// The shortest time between polls: a hot loop on the link helps no dashboard.
pub const MIN_EVERY_MS: u64 = 20;
/// Polls that fail one after another before serving stops; until then the last values keep going out.
const MAX_FAILURES: u32 = 5;

pub const USAGE: &str =
    "usage: icarus realdash serve --adapter A [--bind ADDR[:PORT]] [--every MS] [--count N]
       icarus realdash xml [--out FILE]";

pub fn cmd_realdash(a: &[String]) -> Result<(), String> {
    let args = parse_args(
        a,
        &[
            "adapter", "bind", "every", "count", "out", "can", "protocol",
        ],
    )?;
    match args.pos.as_slice() {
        [w] if w == "xml" => match args.opt("out") {
            Some(f) => std::fs::write(f, realdash::xml()).map_err(|e| format!("{f}: {e}")),
            None => {
                print!("{}", realdash::xml());
                Ok(())
            }
        },
        [w] if w == "serve" => serve(&args),
        _ => Err(USAGE.into()),
    }
}

/// `--every` as a time: 100 ms without it, never under `MIN_EVERY_MS`.
fn every(args: &crate::Args) -> Result<Duration, String> {
    Ok(Duration::from_millis(
        args.opt("every")
            .map(|v| v.parse::<u64>().map_err(|_| "--every needs milliseconds"))
            .transpose()?
            .unwrap_or(100)
            .max(MIN_EVERY_MS),
    ))
}

/// A failed poll is said and counted; the `MAX_FAILURES`th one in a row is an error, a success starts the count over.
fn tolerate(failures: &mut u32, r: Result<(), String>) -> Result<(), String> {
    match r {
        Ok(()) => *failures = 0,
        Err(e) => {
            *failures += 1;
            eprintln!("a read failed ({failures} of {MAX_FAILURES}): {e}");
            if *failures >= MAX_FAILURES {
                return Err(format!("{MAX_FAILURES} reads in a row failed: {e}"));
            }
        }
    }
    Ok(())
}

fn serve(args: &crate::Args) -> Result<(), String> {
    let addr = realdash::parse_bind(args.opt("bind").unwrap_or(""))?;
    let every = every(args)?;
    let count = args
        .opt("count")
        .map(|v| v.parse::<u64>().map_err(|_| "--count needs a number"))
        .transpose()?;
    let mut link = connect(args)?;
    let server = Server::start(addr)?;
    eprintln!(
        "Serving RealDash CAN frames (ids {}..{}) on {}. In RealDash add a CAN input of type RealDash CAN over TCP, and load the \
         channel file from `icarus realdash xml --out FILE`. Reads only: nothing a dashboard sends reaches the vehicle.",
        realdash::BASE_ID,
        realdash::BASE_ID + (realdash::SIGNALS.len() / 4) as u32 - 1,
        server.local_addr()
    );
    if !server.local_addr().ip().is_loopback() {
        eprintln!("note: this address is reachable from other machines on that network: anyone there can read the values.");
    }
    let mut packer = Packer::default();
    let mut n = 0u64;
    let mut failures = 0u32;
    loop {
        if icarus_obd::actuator::interrupted() {
            eprintln!("stopped (Ctrl+C)");
            return Ok(());
        }
        let t0 = Instant::now();
        tolerate(&mut failures, realdash::poll(&mut *link, &mut packer))?;
        for f in packer.frames() {
            server.send(&f);
        }
        n += 1;
        if count.is_some_and(|c| n >= c) {
            return Ok(());
        }
        if let Some(rest) = every.checked_sub(t0.elapsed()) {
            std::thread::sleep(rest);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_poll_interval_has_a_floor() {
        let a = |v: &str| parse_args(&["--every".into(), v.into()], &["every"]).unwrap();
        assert_eq!(every(&a("0")).unwrap(), Duration::from_millis(MIN_EVERY_MS));
        assert_eq!(every(&a("5")).unwrap(), Duration::from_millis(MIN_EVERY_MS));
        assert_eq!(every(&a("250")).unwrap(), Duration::from_millis(250));
        assert!(every(&a("x")).is_err());
        assert_eq!(
            every(&parse_args(&[], &["every"]).unwrap()).unwrap(),
            Duration::from_millis(100)
        );
    }

    #[test]
    fn a_few_failed_reads_in_a_row_are_ridden_out() {
        let mut f = 0;
        for _ in 0..MAX_FAILURES - 1 {
            tolerate(&mut f, Err("timeout".into())).unwrap();
        }
        // one good read starts the count over
        tolerate(&mut f, Ok(())).unwrap();
        for _ in 0..MAX_FAILURES - 1 {
            tolerate(&mut f, Err("timeout".into())).unwrap();
        }
        assert!(tolerate(&mut f, Err("timeout".into())).is_err());
    }
}
