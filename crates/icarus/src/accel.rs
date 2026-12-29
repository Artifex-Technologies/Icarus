//! `icarus accel` (ICA-301): a phone's accelerometer checked at rest before a drive is recorded with it.

use super::{parse_args, Args};
use icarus_obd::accel::{self, Mount, Rest, Source};

const USAGE: &str =
    "usage: icarus accel [--accel phyphox[:HOST[:PORT]]|sim] [--mount x=right,y=forward,z=up] [--seconds N]
       the phone at rest, the vehicle standing: about 9.81 m/s² in all when its sensor is right";

/// The source `--accel` names and the mounting `--mount` says; None without `--accel`.
pub(crate) fn wanted(args: &Args) -> Result<Option<(String, Option<Mount>)>, String> {
    let mount = args.opt("mount").map(Mount::parse).transpose()?;
    match args.opt("accel") {
        Some(s) => Ok(Some((s.to_string(), mount))),
        None if mount.is_some() => Err("--mount goes with --accel".into()),
        None => Ok(None),
    }
}

pub(crate) fn cmd_accel(a: &[String]) -> Result<(), String> {
    let args = parse_args(a, &["accel", "mount", "seconds"])?;
    if !args.pos.is_empty() {
        return Err(USAGE.into());
    }
    let mount = args.opt("mount").map(Mount::parse).transpose()?;
    let seconds: f64 = args
        .opt("seconds")
        .unwrap_or("5")
        .parse()
        .ok()
        .filter(|s| (1.0..=600.0).contains(s))
        .ok_or("--seconds: 1 to 600")?;
    let (mut src, said) = Source::open(args.opt("accel").unwrap_or("phyphox"))?;
    let r = Rest::of(&accel::listen(&mut src, seconds)?)
        .ok_or(format!("{said}: too few samples came to judge it"))?;
    let [x, y, z] = r.mean;
    println!(
        "{said}: {} samples, about {:.0} a second",
        r.samples, r.rate
    );
    println!("x {x:.2}, y {y:.2}, z {z:.2} m/s²: {:.2} in all", r.all);
    if !r.good() {
        return Err(format!(
            "a sensor at rest reads about {} m/s² in all, steadily; this one spreads by {:.2}: hold the phone still, with \
             the engine off, and try again",
            accel::G,
            r.spread
        ));
    }
    println!("At rest that is right.");
    match mount {
        Some(m) if m.fits(r.mean) => println!("The mounting fits: {}.", m.words()),
        Some(m) => {
            return Err(format!(
                "the mounting does not fit ({}): what points up should read about +{} m/s²",
                m.words(),
                accel::G
            ))
        }
        None => {}
    }
    Ok(())
}
