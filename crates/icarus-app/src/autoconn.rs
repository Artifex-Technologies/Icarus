//! Connecting by itself (ICA-233): the adapter to use when none was named (the one that last worked, else the one OBD
//! adapter plugged in on USB, else a paired Bluetooth OBD adapter), how long to wait between tries while it sleeps (an
//! OBDLink MX+ powers down with the engine off and answers again once the engine starts or its button is pressed), and
//! what to do when the one tried does not answer: the adapters this computer can see (`Candidate`: plugged in on USB, as
//! `icarus_obd::devices` recognizes them, or paired over Bluetooth), and the next step in words (`After`). Pure
//! functions over what was seen, so the tests give made-up adapters; `scout` does the looking.

use icarus_obd::devices::Found;
use std::path::PathBuf;
use std::time::Duration;

/// Between two tries while no adapter answers.
pub const RETRY: Duration = Duration::from_secs(10);

/// Names of Bluetooth OBD adapters, as they announce themselves (lowercase, matched anywhere in the name).
const OBD_NAMES: [&str; 10] = [
    "obdlink", "obd", "elm327", "vlinker", "veepeak", "vgate", "bafx", "carista", "konnwei", "icar",
];

/// An adapter this computer can see: as `--adapter` takes it, and in words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub spec: String,
    pub label: String,
}

/// Whether two adapters as written are one device: the same port at another speed (`/dev/ttyUSB0` and
/// `/dev/ttyUSB0@115200`), the same Bluetooth address on another channel.
pub fn same_device(a: &str, b: &str) -> bool {
    let device = |s: &str| s.trim().split(['@', '#']).next().unwrap_or("").to_string();
    device(a) == device(b)
}

/// The OBD adapters among the recognized USB devices plugged in (`Found::adapter`: an OBD cable's chip with a serial
/// port), each at its kind's speed and named by what it says it is.
pub fn usb_candidates(found: &[Found]) -> Vec<Candidate> {
    found
        .iter()
        .filter_map(|f| {
            let spec = f.adapter()?;
            let port = f.ports.first()?;
            let what = if f.product_name.is_empty() {
                f.known.name.to_string()
            } else {
                f.product_name.clone()
            };
            Some(Candidate {
                label: format!("{what} on {port}"),
                spec,
            })
        })
        .collect()
}

/// The paired Bluetooth OBD adapters in `bluetoothctl devices Paired` ("Device AA:BB:CC:DD:EE:FF OBDLink MX+ 46448"), as
/// `bt:` adapters named by what they announce, in the order listed.
pub fn paired_candidates(listing: &str) -> Vec<Candidate> {
    listing
        .lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            (w.next()? == "Device").then_some(())?;
            let mac = w.next()?;
            let name = w.collect::<Vec<_>>().join(" ");
            let ok_mac = mac.len() == 17
                && mac
                    .split(':')
                    .all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_hexdigit()));
            let lower = name.to_lowercase();
            (ok_mac && OBD_NAMES.iter().any(|n| lower.contains(n))).then(|| Candidate {
                spec: format!("bt:{mac}"),
                label: format!("{name} (Bluetooth)"),
            })
        })
        .collect()
}

fn remembered_path() -> Option<PathBuf> {
    // through icarus-obd's `env`, so tests never write the real home's (ICA-225)
    let base = icarus_obd::env("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| icarus_obd::env("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("icarus/adapter"))
}

/// The adapter that last connected (one line, as `--adapter` takes it), when there is one: the same file `icarus record
/// --auto` takes its known adapter from.
pub fn remembered() -> Option<String> {
    icarus_obd::drive::remembered_adapter()
}

/// Keeps `spec` as the adapter to use next time (never the simulated vehicle or a replayed file).
pub fn remember(spec: &str) {
    let spec = spec.trim();
    if spec.is_empty() || icarus_obd::port::stands_in(spec) || spec.contains('\n') {
        return;
    }
    // a guest session (ICA-172) may be on a friend's adapter: not the one to start with next time
    if icarus_obd::guest::on() {
        return;
    }
    if let Some(p) = remembered_path() {
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(p, format!("{spec}\n"));
    }
}

/// The adapter the window starts with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chosen {
    pub spec: String,
    /// A real adapter, connected to by itself (and again whenever it answers once more).
    pub auto: bool,
    /// Named for this run (`--adapter`, ICARUS_ADAPTER): when it does not answer, it is tried again, and no other adapter
    /// is taken in its place by itself.
    pub named: bool,
}

/// The adapter to start with: the one named (`--adapter`, then ICARUS_ADAPTER), else the one that last worked, else the
/// one OBD adapter plugged in on USB, else a paired Bluetooth OBD adapter, else the simulated vehicle (not connected by
/// itself). `look` gives what is plugged in and paired, asked only when nothing is named or remembered.
pub fn choose(
    named: Option<String>,
    remembered: Option<String>,
    look: impl FnOnce() -> (Vec<Candidate>, Vec<Candidate>),
) -> Chosen {
    if let Some(n) = named.filter(|n| !n.trim().is_empty()) {
        let auto = !icarus_obd::port::stands_in(&n);
        return Chosen {
            spec: n,
            auto,
            named: true,
        };
    }
    let by_itself = |spec: String, auto: bool| Chosen {
        spec,
        auto,
        named: false,
    };
    if let Some(r) = remembered {
        return by_itself(r, true);
    }
    let (usb, paired) = look();
    match (usb.as_slice(), paired.first()) {
        ([one], _) => by_itself(one.spec.clone(), true),
        ([], Some(p)) => by_itself(p.spec.clone(), true),
        _ => by_itself("sim".into(), false),
    }
}

/// What to do once the adapter tried did not answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum After {
    /// Connect to this one now: the one other adapter there is (why, in words).
    Switch(Candidate, String),
    /// Several are there: the person chooses one in the adapter list (said in words); the one tried is tried again.
    Choose(Vec<Candidate>, String),
    /// See which of these paired Bluetooth adapters answer (`scout`), then `after_probe`.
    Probe(Vec<Candidate>),
    /// Nothing else is there: what was tried, in words; the one tried is tried again.
    Nothing(String),
}

fn names(c: &[Candidate]) -> String {
    c.iter()
        .map(|c| c.label.as_str())
        .collect::<Vec<_>>()
        .join("; ")
}

fn missed(tried: &str, why: &str) -> String {
    format!("{} did not answer ({})", tried.trim(), why.trim())
}

/// The next step after `tried` failed (`why`), from the OBD adapters plugged in on USB (`usb`) and the paired Bluetooth
/// ones (`paired`), the one tried left out of both. A USB adapter is there when it is plugged in, so one alone is taken
/// and several are offered; a Bluetooth adapter is there only if it answers, so the paired ones are probed first, unless
/// `probed` (a probe of them was made lately: they are not asked again on every try).
pub fn after_failure(
    tried: &str,
    why: &str,
    usb: &[Candidate],
    paired: &[Candidate],
    probed: bool,
) -> After {
    let others = |c: &[Candidate]| -> Vec<Candidate> {
        c.iter()
            .filter(|c| !same_device(&c.spec, tried))
            .cloned()
            .collect()
    };
    let (usb, paired) = (others(usb), others(paired));
    let missed = missed(tried, why);
    match usb.as_slice() {
        [one] => {
            return After::Switch(
                one.clone(),
                format!(
                    "{missed}. One adapter is plugged in: connecting to {}.",
                    one.label
                ),
            )
        }
        [] => {}
        several => {
            return After::Choose(
                several.to_vec(),
                format!(
                    "{missed}. {} adapters are plugged in ({}): choose one in the adapter list (beside Settings). \
                     Trying {} again every {} s.",
                    several.len(),
                    names(several),
                    tried.trim(),
                    RETRY.as_secs()
                ),
            )
        }
    }
    if !paired.is_empty() && !probed {
        return After::Probe(paired);
    }
    After::Nothing(nothing_else(&missed, &paired, &[]))
}

/// The next step once the paired Bluetooth adapters were probed (`reached`: each with whether it answered): the one that
/// answered is taken, several are offered, none is said with what was tried.
pub fn after_probe(tried: &str, why: &str, reached: &[(Candidate, Result<(), String>)]) -> After {
    let answered: Vec<Candidate> = reached
        .iter()
        .filter(|r| r.1.is_ok() && !same_device(&r.0.spec, tried))
        .map(|r| r.0.clone())
        .collect();
    let missed = missed(tried, why);
    match answered.as_slice() {
        [one] => After::Switch(
            one.clone(),
            format!(
                "{missed}. {} answered: connecting to it instead.",
                one.label
            ),
        ),
        [] => {
            let quiet: Vec<Candidate> = reached.iter().map(|r| r.0.clone()).collect();
            let why: Vec<String> = reached
                .iter()
                .filter_map(|r| r.1.as_ref().err().map(|e| format!("{}: {e}", r.0.label)))
                .collect();
            After::Nothing(nothing_else(&missed, &quiet, &why))
        }
        several => After::Choose(
            several.to_vec(),
            format!(
                "{missed}. {} paired adapters answered ({}): choose one in the adapter list (beside Settings).",
                several.len(),
                names(several)
            ),
        ),
    }
}

/// "Nothing else answered", with what was tried.
fn nothing_else(missed: &str, paired: &[Candidate], why: &[String]) -> String {
    let bt = if paired.is_empty() {
        "no other Bluetooth OBD adapter is paired".to_string()
    } else {
        format!(
            "the other paired Bluetooth adapter{} did not answer ({})",
            if paired.len() == 1 { "" } else { "s" },
            if why.is_empty() {
                names(paired)
            } else {
                why.join("; ")
            }
        )
    };
    format!(
        "Waiting for the adapter: {missed}. Nothing else is there: no OBD adapter is plugged in on USB, and {bt}. \
         Start the engine, or switch the ignition on and press the adapter's button; trying again every {} s.",
        RETRY.as_secs()
    )
}

/// The adapters plugged in now that were not before (a USB adapter is known by its device, whatever its speed).
pub fn plugged(before: &[Candidate], now: &[Candidate]) -> Vec<Candidate> {
    now.iter()
        .filter(|n| !before.iter().any(|b| same_device(&b.spec, &n.spec)))
        .cloned()
        .collect()
}

/// Whether the adapter `spec`, one of `before`, is no longer plugged in (`now`). An adapter that was never seen on USB
/// (Bluetooth, Wi-Fi, a cable Icarus does not recognize) is never taken for unplugged.
pub fn unplugged(spec: &str, before: &[Candidate], now: &[Candidate]) -> bool {
    before.iter().any(|b| same_device(&b.spec, spec))
        && !now.iter().any(|n| same_device(&n.spec, spec))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usb(port: &str, name: &str) -> Candidate {
        Candidate {
            spec: format!("/dev/{port}@115200"),
            label: format!("{name} on {port}"),
        }
    }

    fn bt(mac: &str) -> Candidate {
        Candidate {
            spec: format!("bt:{mac}"),
            label: "OBDLink MX+ (Bluetooth)".into(),
        }
    }

    #[test]
    fn paired_obd_adapters_are_found_by_name() {
        let list = "Device AA:BB:CC:DD:EE:01 OBDLink MX+ 46448\nDevice AA:BB:CC:DD:EE:02 Pixel Buds\nDevice AA:BB:CC:DD:EE:03 vLinker FS\n\
                    Device not-a-mac OBDII\nDevice AA:BB:CC:DD:EE:04 V-LINK OBDII\n";
        let found = paired_candidates(list);
        assert_eq!(
            found.iter().map(|c| c.spec.as_str()).collect::<Vec<_>>(),
            [
                "bt:AA:BB:CC:DD:EE:01",
                "bt:AA:BB:CC:DD:EE:03",
                "bt:AA:BB:CC:DD:EE:04"
            ]
        );
        assert_eq!(found[0].label, "OBDLink MX+ 46448 (Bluetooth)");
        assert!(paired_candidates("").is_empty());
    }

    /// ICA-233: the recognized OBD cables plugged in (a made-up sysfs tree in the temporary folder), each at its kind's
    /// speed and named by what it says it is; a tuner is no adapter.
    #[test]
    fn usb_adapters_are_the_obd_cables_plugged_in() {
        let root = std::env::temp_dir().join(format!("icarus-app-usb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (dev, vendor, product, name, port) in [
            ("1-1", "0403", "6015", "OBDLink EX", Some("ttyUSB0")),
            ("1-2", "5059", "4040", "SCT MB103", None),
        ] {
            let d = root.join(dev);
            std::fs::create_dir_all(&d).unwrap();
            for (f, v) in [
                ("idVendor", vendor),
                ("idProduct", product),
                ("product", name),
                ("busnum", "1"),
                ("devnum", "2"),
            ] {
                std::fs::write(d.join(f), format!("{v}\n")).unwrap();
            }
            if let Some(p) = port {
                std::fs::create_dir_all(root.join(format!("{dev}:1.0/{p}"))).unwrap();
            }
        }
        let c = usb_candidates(&icarus_obd::devices::scan(&root));
        assert_eq!(c, [usb("ttyUSB0", "OBDLink EX")]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_adapter_named_then_remembered_then_plugged_in_then_paired() {
        let none = || (Vec::new(), Vec::new());
        let paired = || (Vec::new(), vec![bt("AA:BB:CC:DD:EE:01")]);
        let one_usb = || {
            (
                vec![usb("ttyUSB0", "OBDLink EX")],
                vec![bt("AA:BB:CC:DD:EE:01")],
            )
        };
        let two_usb = || (vec![usb("ttyUSB0", "A"), usb("ttyUSB1", "B")], Vec::new());
        let chosen = |spec: &str, auto, named| Chosen {
            spec: spec.into(),
            auto,
            named,
        };
        assert_eq!(
            choose(Some("/dev/ttyUSB0".into()), Some("bt:X".into()), one_usb),
            chosen("/dev/ttyUSB0", true, true)
        );
        assert_eq!(
            choose(Some("sim".into()), None, one_usb),
            chosen("sim", false, true),
            "the simulator is never auto-connected"
        );
        assert_eq!(
            choose(None, Some("bt:X".into()), one_usb),
            chosen("bt:X", true, false)
        );
        assert_eq!(
            choose(None, None, one_usb),
            chosen("/dev/ttyUSB0@115200", true, false),
            "the one plugged in before a paired one"
        );
        assert_eq!(
            choose(None, None, paired),
            chosen("bt:AA:BB:CC:DD:EE:01", true, false)
        );
        assert_eq!(
            choose(None, None, two_usb),
            chosen("sim", false, false),
            "two plugged in: the person chooses"
        );
        assert_eq!(choose(None, None, none), chosen("sim", false, false));
    }

    /// ICA-233, the owner's case: the remembered Bluetooth adapter is off and one USB adapter is plugged in: that one is
    /// taken, and the words say which and why.
    #[test]
    fn a_remembered_adapter_that_is_off_gives_way_to_the_one_plugged_in() {
        let tried = "bt:AA:BB:CC:DD:EE:01";
        let ex = usb("ttyUSB0", "OBDLink EX");
        match after_failure(
            tried,
            "host is down",
            std::slice::from_ref(&ex),
            &[bt("AA:BB:CC:DD:EE:01")],
            false,
        ) {
            After::Switch(c, words) => {
                assert_eq!(c, ex);
                assert_eq!(
                    words,
                    "bt:AA:BB:CC:DD:EE:01 did not answer (host is down). One adapter is plugged in: connecting to \
                     OBDLink EX on ttyUSB0."
                );
            }
            other => panic!("{other:?}"),
        }
        // the adapter tried is not its own way out, at another speed either
        let same = Candidate {
            spec: "/dev/ttyUSB0@38400".into(),
            ..ex.clone()
        };
        assert_eq!(
            after_failure("/dev/ttyUSB0", "no answer", &[same], &[], false),
            After::Nothing(nothing_else(
                "/dev/ttyUSB0 did not answer (no answer)",
                &[],
                &[]
            ))
        );
    }

    /// Several plugged in: offered, not picked; none at all: what was tried, in words.
    #[test]
    fn several_are_offered_and_none_is_said() {
        let two = [usb("ttyUSB0", "A"), usb("ttyUSB1", "B")];
        match after_failure("bt:AA:BB:CC:DD:EE:01", "down", &two, &[], false) {
            After::Choose(c, words) => {
                assert_eq!(c.len(), 2);
                assert!(words.contains("2 adapters are plugged in (A on ttyUSB0; B on ttyUSB1)"));
                assert!(words.contains("choose one in the adapter list"));
            }
            other => panic!("{other:?}"),
        }
        match after_failure("bt:AA:BB:CC:DD:EE:01", "down", &[], &[], false) {
            After::Nothing(words) => {
                assert!(words.starts_with(
                    "Waiting for the adapter: bt:AA:BB:CC:DD:EE:01 did not answer (down)."
                ));
                assert!(words.contains("no OBD adapter is plugged in on USB"));
                assert!(words.contains("no other Bluetooth OBD adapter is paired"));
            }
            other => panic!("{other:?}"),
        }
    }

    /// A paired Bluetooth adapter counts only if it answers: probed first (not again while a probe is recent), then the
    /// one that answered is taken, several offered, none said with why.
    #[test]
    fn a_paired_adapter_counts_only_when_it_answers() {
        let tried = "bt:AA:BB:CC:DD:EE:01";
        let (a, b) = (bt("AA:BB:CC:DD:EE:02"), bt("AA:BB:CC:DD:EE:03"));
        assert_eq!(
            after_failure(
                tried,
                "down",
                &[],
                &[bt("AA:BB:CC:DD:EE:01"), a.clone()],
                false
            ),
            After::Probe(vec![a.clone()])
        );
        assert!(matches!(
            after_failure(tried, "down", &[], std::slice::from_ref(&a), true),
            After::Nothing(w) if w.contains("did not answer (OBDLink MX+ (Bluetooth))")
        ));
        assert!(matches!(
            after_probe(tried, "down", &[(a.clone(), Ok(())), (b.clone(), Err("off".into()))]),
            After::Switch(c, w) if c == a && w.ends_with("OBDLink MX+ (Bluetooth) answered: connecting to it instead.")
        ));
        assert!(matches!(
            after_probe(tried, "down", &[(a.clone(), Ok(())), (b.clone(), Ok(()))]),
            After::Choose(c, _) if c.len() == 2
        ));
        assert!(matches!(
            after_probe(tried, "down", &[(a, Err("host is down".into()))]),
            After::Nothing(w) if w.contains("OBDLink MX+ (Bluetooth): host is down")
        ));
    }

    /// Plugging in and unplugging, told by the device whatever its speed.
    #[test]
    fn plugging_in_and_unplugging_are_noticed() {
        let ex = usb("ttyUSB0", "OBDLink EX");
        let other = usb("ttyUSB1", "B");
        assert_eq!(plugged(&[], std::slice::from_ref(&ex)), vec![ex.clone()]);
        assert!(plugged(std::slice::from_ref(&ex), std::slice::from_ref(&ex)).is_empty());
        assert_eq!(
            plugged(std::slice::from_ref(&ex), &[ex.clone(), other.clone()]),
            vec![other.clone()]
        );
        assert!(unplugged(
            "/dev/ttyUSB0@38400",
            std::slice::from_ref(&ex),
            std::slice::from_ref(&other)
        ));
        assert!(!unplugged(
            "/dev/ttyUSB0",
            std::slice::from_ref(&ex),
            std::slice::from_ref(&ex)
        ));
        assert!(
            !unplugged("bt:AA:BB:CC:DD:EE:01", &[ex], &[]),
            "a Bluetooth adapter is never unplugged"
        );
        assert!(same_device(
            "bt:AA:BB:CC:DD:EE:01#2",
            "bt:AA:BB:CC:DD:EE:01"
        ));
    }
}
