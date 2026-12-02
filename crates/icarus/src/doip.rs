//! DoIP on the command line (ISO 13400-2, ICA-191): `icarus doip find` (the DoIP entities at an address, or on the local
//! network with `--broadcast`), and what `icarus obd info` and `obd codes` say of a vehicle reached with `--adapter
//! doip:HOST`. Read-only: the link refuses anything but a read before it is sent (`icarus_obd::doip`).

use super::{code_lines, info_header, parse_args, say_line};
use icarus_obd::doip::{self, Spec};
use icarus_obd::link::Link;
use icarus_obd::{j1979, uds};
use std::time::Duration;

pub const USAGE: &str = "usage: icarus doip find HOST[:PORT] [--seconds N]\n       icarus doip find --broadcast [--seconds N]";

/// The environment variable that sets the tester's logical address (hex; 0E80, `doip::TESTER`, unless set).
pub const TESTER_ENV: &str = "ICARUS_DOIP_TESTER";

/// The tester's logical address for routing activation: `ICARUS_DOIP_TESTER`, or 0E80 (enhanced diagnostics).
pub(crate) fn tester() -> Result<u16, String> {
    match std::env::var(TESTER_ENV) {
        Ok(v) if !v.trim().is_empty() => {
            doip::parse_tester(&v).map_err(|e| format!("{TESTER_ENV}: {e}"))
        }
        _ => Ok(doip::TESTER),
    }
}

pub fn cmd_doip(a: &[String]) -> Result<(), String> {
    match a.first().map(String::as_str) {
        Some("find") => find(&a[1..]),
        _ => Err(USAGE.into()),
    }
}

/// `icarus doip find`: a vehicle identification request to the address given, or, with `--broadcast` and only then,
/// to every host on the local network; each entity that answers, as it announced itself.
fn find(a: &[String]) -> Result<(), String> {
    let args = parse_args(a, &["seconds"])?;
    let broadcast = args.opt("broadcast").is_some();
    let secs = match args.opt("seconds") {
        None => 2.0,
        Some(s) => s
            .parse::<f64>()
            .ok()
            .filter(|s| (0.1..=30.0).contains(s))
            .ok_or("--seconds: 0.1 to 30")?,
    };
    let (to, what) = match (broadcast, args.pos.as_slice()) {
        (true, []) => (
            doip::broadcast(),
            "every host on the local network (a broadcast)".to_string(),
        ),
        (false, [host]) => {
            let spec = Spec::parse(host.strip_prefix("doip:").unwrap_or(host))?;
            // a name is looked up within `doip::LOOKUP`, never waited on for ever
            let addr = doip::resolve(&spec.addr(), doip::LOOKUP)?[0];
            (addr, addr.ip().to_string())
        }
        _ => return Err(USAGE.into()),
    };
    eprintln!(
        "asking {what} for DoIP entities (UDP port {})...",
        to.port()
    );
    let found = doip::identify(to, broadcast, Duration::from_secs_f64(secs))
        .map_err(|e| format!("the vehicle identification request was not sent: {e}"))?;
    print!("{}", found_text(&found, secs));
    Ok(())
}

/// What `doip find` prints for the entities `found` in `secs` seconds.
fn found_text(found: &[doip::Entity], secs: f64) -> String {
    if found.is_empty() {
        return format!(
            "No DoIP entity answered in {secs} s. Is the Ethernet OBD cable in, the ignition on, and this computer on \
             the vehicle's network (an address in the same range as the gateway's)?\n"
        );
    }
    let mut out = String::new();
    for e in found {
        for l in e.lines() {
            out.push_str(&l);
            out.push('\n');
        }
        if let Some(from) = e.from {
            out.push_str(&format!(
                "  Adapter:  --adapter doip:{} (or doip:{}#ADDRESS for one module)\n",
                from.ip(),
                from.ip()
            ));
        }
    }
    out
}

/// `icarus obd info` on a vehicle reached over DoIP: the link, the VIN (`22 F190`) and the identity of the module the
/// link asks (the gateway, unless `#TARGET` names another).
pub(crate) fn obd_info(link: &mut dyn Link) -> Result<(), String> {
    let Some(t) = link.doip_target() else {
        return Err("not a DoIP link".into());
    };
    info_header(link);
    say_line(format!(
        "VIN:       {}",
        j1979::vin(link)
            .map_err(|e| e.to_string())?
            .unwrap_or_else(|| "(not given)".into())
    ));
    say_line(format!(
        "\nModule {t:04X} (the DoIP target; icarus obd module {t:X} reads its codes too):"
    ));
    let (identity, notes) =
        uds::module_identity_notes(link, t.into(), t.into()).map_err(|e| e.to_string())?;
    for (what, value) in identity {
        say_line(format!("  {what:<17} {value}"));
    }
    for n in notes {
        say_line(format!("  {n}"));
    }
    Ok(())
}

/// `icarus obd codes` on a vehicle reached over DoIP: the VIN and the trouble codes of the module the link asks
/// (`19 02`), read as `obd module` reads them.
pub(crate) fn obd_codes(link: &mut dyn Link) -> Result<(), String> {
    let Some(t) = link.doip_target() else {
        return Err("not a DoIP link".into());
    };
    let vin = j1979::vin(link).map_err(|e| e.to_string())?;
    say_line(format!(
        "VIN:       {}",
        vin.as_deref().unwrap_or("(not given)")
    ));
    let codes = uds::module_dtcs(link, t.into(), t.into()).map_err(|e| e.to_string())?;
    say_line(format!("\nModule {t:04X} (the DoIP target):"));
    for l in code_lines(&codes) {
        say_line(l);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use icarus_obd::doip::sim::{self, Entity, Setup};
    use icarus_obd::doip::{identify, DoipLink, Spec, TESTER};
    use std::time::Duration;

    /// `doip find` against the simulated entity on 127.0.0.1: its VIN, address and IDs, and the adapter to use.
    #[test]
    fn find_lists_the_entity() {
        let e = Entity::start(Setup::default()).unwrap();
        let found = identify(e.udp(), false, Duration::from_secs(2)).unwrap();
        let t = super::found_text(&found, 2.0);
        for want in [
            "DoIP entity 0010 at 127.0.0.1",
            &format!("  VIN:      {}", sim::VIN),
            "  EID:      02:00:5E:00:53:01",
            "  Adapter:  --adapter doip:127.0.0.1",
        ] {
            assert!(t.contains(want), "missing {want:?} in\n{t}");
        }
        assert!(super::found_text(&[], 2.0).starts_with("No DoIP entity answered in 2 s"));
        // the command itself, to the entity's address
        let a: Vec<String> = [
            "find",
            &format!("127.0.0.1:{}", e.udp().port()),
            "--seconds",
            "2",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        super::cmd_doip(&a).unwrap();
        assert_eq!(e.log().identifications, 2);
        // neither an address and --broadcast, nor neither
        assert!(super::cmd_doip(&["find".to_string()]).is_err());
        assert!(
            super::cmd_doip(&["find".into(), "127.0.0.1".into(), "--broadcast".into()]).is_err()
        );
    }

    /// `obd info` and `obd codes` through the DoIP link: the VIN (22 F190) and the module's stored code (19 02).
    #[test]
    fn obd_info_and_codes_over_doip() {
        let e = Entity::start(Setup::default()).unwrap();
        let spec = Spec::parse(&format!("127.0.0.1:{}", e.tcp().port())).unwrap();
        let mut link = DoipLink::connect(&spec, TESTER).unwrap();
        super::obd_info(&mut link).unwrap();
        super::obd_codes(&mut link).unwrap();
        let asked: Vec<Vec<u8>> = e.log().requests.into_iter().map(|r| r.1).collect();
        assert!(asked.contains(&vec![0x22, 0xF1, 0x90]), "{asked:02X?}");
        assert!(asked.iter().any(|r| r[..2] == [0x19, 0x02]), "{asked:02X?}");
        // every request was a read
        assert!(asked.iter().all(|r| !icarus_obd::lock::changes_vehicle(r)));
        let codes = icarus_obd::uds::module_dtcs(&mut link, 0x10, 0x10)
            .unwrap()
            .unwrap();
        let lines = super::code_lines(&Ok(codes)).join("\n");
        assert!(lines.contains("P0171"), "{lines}");
        // obd module names a module by its logical address over DoIP, not a CAN ID
        let args = super::super::parse_args(&["10".to_string()], &[]).unwrap();
        super::super::obd_module(&mut link, &args).unwrap();
        let big = super::super::parse_args(&["18DA10F1".to_string()], &[]).unwrap();
        assert!(super::super::obd_module(&mut link, &big).is_err());
        // a functional or a tester's address is refused before anything is sent, as 7DF is on CAN
        for refused in ["E400", "E80"] {
            let a = super::super::parse_args(&[refused.to_string()], &[]).unwrap();
            let r = super::super::obd_module(&mut link, &a);
            assert!(r.as_ref().is_err_and(|m| m.contains("refused")), "{r:?}");
        }
        let asked = e.log().requests;
        assert!(asked
            .iter()
            .all(|(t, r)| *t == 0x0010 && !icarus_obd::lock::changes_vehicle(r)));
    }

    /// The adapter as written opens a DoIP link where every other adapter is opened.
    #[test]
    fn the_adapter_opens_a_doip_link() {
        let e = Entity::start(Setup::default()).unwrap();
        let spec = format!("doip:127.0.0.1:{}", e.tcp().port());
        let target = super::super::Target::parse(&spec).unwrap();
        let (mut link, _) =
            super::super::open_link(&spec, &target, icarus_obd::elm::Search::ObdIi).unwrap();
        assert_eq!(link.doip_target(), Some(0x0010));
        assert_eq!(
            icarus_obd::j1979::vin(&mut *link).unwrap().as_deref(),
            Some(sim::VIN)
        );
        assert!(link.request(&[0x2E, 0xF1, 0x90, 0x00]).is_err());
        assert_eq!(e.log().requests.len(), 1);
        assert_eq!(e.log().activations, vec![TESTER]);
    }
}
