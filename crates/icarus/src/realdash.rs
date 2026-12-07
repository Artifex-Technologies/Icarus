//! `icarus realdash` (ICA-245): the vehicle's live values served as RealDash CAN frames over TCP, for RealDash on a phone,
//! a tablet or a Pi dash (icarus-obd's `realdash`). Read-only towards the vehicle: only the ordinary service 01 reads.

use crate::{connect, parse_args};
use icarus_obd::realdash::{self, Packer, Server};
use std::time::{Duration, Instant};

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

fn serve(args: &crate::Args) -> Result<(), String> {
    let addr = realdash::parse_bind(args.opt("bind").unwrap_or(""))?;
    let every = Duration::from_millis(
        args.opt("every")
            .map(|v| v.parse::<u64>().map_err(|_| "--every needs milliseconds"))
            .transpose()?
            .unwrap_or(100),
    );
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
    loop {
        if icarus_obd::actuator::interrupted() {
            eprintln!("stopped (Ctrl+C)");
            return Ok(());
        }
        let t0 = Instant::now();
        realdash::poll(&mut *link, &mut packer)?;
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
