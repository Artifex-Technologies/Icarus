//! Connecting by itself (ICA-233): the adapter to start with when none was named (the one remembered, else the one OBD
//! adapter plugged in on USB, else a paired Bluetooth OBD adapter), how long to wait between tries while it sleeps (an
//! OBDLink MX+ powers down with the engine off and answers again once the engine starts or its button is pressed), and
//! what to do when the one tried does not answer: the adapters this computer can see (`Candidate`: plugged in on USB, as
//! `icarus_obd::devices` recognizes them, or paired over Bluetooth), and the next step in words (`After`). Pure
//! functions over what was seen, so the tests give made-up adapters; `scout` does the looking.
//!
//! Only an adapter that names itself one is ever connected to by itself (`Candidate::sure`): a USB device whose product
//! string names an OBD adapter ("OBDLink EX"), a paired Bluetooth device whose name does. A bare USB-serial chip
//! (a CP210x or FT232R with no such name: the same chips are in J2534 flashers, microcontroller boards, GPS receivers
//! and radio sticks) is listed, and opened only when I pick it.

use icarus_obd::devices::Found;
use std::path::PathBuf;
use std::time::Duration;

/// Between two tries of the adapter a round starts with while it does not answer.
pub const RETRY: Duration = Duration::from_secs(10);

/// How long after the words say which adapter is taken in place of the one that did not answer it is connected to: a
/// moment to read why, never at once on the heels of a failure.
pub const SWITCH_WAIT: Duration = Duration::from_secs(2);

/// Whether a name names an OBD adapter, as whole words (`devices::obd_name`, the same rule `icarus record` keeps).
pub use icarus_obd::devices::obd_name;

/// An adapter this computer can see: as `--adapter` takes it, in words, and whether it may be connected to by itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub spec: String,
    pub label: String,
    /// It names itself an OBD adapter (`obd_name`): connected to by itself when it is the one there. Otherwise it is
    /// only listed, and opened when I pick it.
    pub sure: bool,
    /// The port a USB adapter is at, as the scout found it under its USB device (`/dev/ttyUSB0`), whatever name `spec`
    /// gives it (`/dev/serial/by-id/...`): a device written down by its port is known by this, with no link followed each
    /// frame. None for a paired Bluetooth adapter.
    pub port: Option<String>,
}

/// Whether two adapters as written are one device by their text, or one port through links (`port::same_device`,
/// `port::same_port`: the rules a listen-only device is known by too).
pub use icarus_obd::port::{same_device, same_port};

/// The USB-serial devices plugged in that an OBD adapter can be on (`Found::adapter`: an OBD cable's chip with a serial
/// port), each at its kind's speed and named by what it says it is; `sure` when its USB product string names an OBD
/// adapter (`Found::names_obd_adapter`). Each is written by its stable name where it has one (`by_id`: the
/// `/dev/serial/by-id/...` link to its port, which carries its maker, product and serial number), so the adapter
/// remembered is that device and not whatever takes its port after a replug.
pub fn usb_candidates(found: &[Found], by_id: &dyn Fn(&str) -> Option<String>) -> Vec<Candidate> {
    found
        .iter()
        .filter_map(|f| {
            let at_port = f.adapter()?;
            let port = f.ports.first()?;
            let spec = match (by_id(port), at_port.rsplit_once('@')) {
                (Some(link), Some((_, speed))) => format!("{link}@{speed}"),
                _ => at_port,
            };
            let what = if f.product_name.is_empty() {
                f.known.name.to_string()
            } else {
                f.product_name.clone()
            };
            Some(Candidate {
                label: format!("{what} on {port}"),
                sure: f.names_obd_adapter(),
                port: Some(format!("/dev/{port}")),
                spec,
            })
        })
        .collect()
}

/// The paired Bluetooth OBD adapters in `bluetoothctl devices Paired` ("Device AA:BB:CC:DD:EE:FF OBDLink MX+ 00000"), as
/// `bt:` adapters named by what they announce, in the order listed: only those whose name names an OBD adapter
/// (`obd_name`, whole words: "V-LINK" and "vLinker MC" do), and only by a classic Bluetooth name, since Icarus reaches
/// an adapter over RFCOMM (a maker's name for iPhones, "IOS-Vlink", and the names Vgate says not to pair on Android,
/// "vLinker MC+", are Bluetooth Low Energy's: `devices::low_energy_name`).
pub fn paired_candidates(listing: &str) -> Vec<Candidate> {
    icarus_obd::devices::paired_in_listing(listing)
        .into_iter()
        .filter(|(_, name)| obd_name(name) && !icarus_obd::devices::low_energy_name(name))
        .map(|(mac, name)| Candidate {
            spec: format!("bt:{mac}"),
            label: format!("{name} (Bluetooth)"),
            sure: true,
            port: None,
        })
        .collect()
}

/// The Linux CAN interfaces seen (ICA-67: `devices::can_interfaces`), as `can:` adapters named by the interface. Never
/// `sure`: a CAN interface is opened only when I pick or name it (`devices::may_open_by_itself` refuses one), since its
/// name says nothing of what is on it.
pub fn can_candidates(found: &[icarus_obd::devices::CanInterface]) -> Vec<Candidate> {
    found
        .iter()
        .map(|c| Candidate {
            spec: c.spec(),
            label: format!("{}: opened only when picked", c.label()),
            sure: false,
            port: None,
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

/// The adapter remembered (one line, as `--adapter` takes it), when there is one: the same file `icarus record --auto`
/// takes its adapter from.
pub fn remembered() -> Option<String> {
    icarus_obd::drive::remembered_adapter()
}

/// Keeps `spec` as the adapter to start with (never a stand-in, `port::stands_in`). The window calls it only once an
/// adapter I named, typed or picked has connected (or the first one ever connected), and only one that names itself an
/// OBD adapter, by its stable name: never one taken in another's place, nor a bare USB-serial chip, since the
/// `icarus-record` service reads the same file and opens it by itself.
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

/// The adapter to start with: the one named (`--adapter`, then ICARUS_ADAPTER), else the one remembered, else the one
/// adapter plugged in on USB that names itself an OBD adapter, else a paired Bluetooth OBD adapter, else the simulated
/// vehicle (not connected by itself). `look` gives what is plugged in and paired, asked only when nothing is named or
/// remembered.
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
    let usb: Vec<&Candidate> = usb.iter().filter(|c| c.sure).collect();
    match (usb.as_slice(), paired.iter().find(|c| c.sure)) {
        ([one], _) => by_itself(one.spec.clone(), true),
        ([], Some(p)) => by_itself(p.spec.clone(), true),
        _ => by_itself("sim".into(), false),
    }
}

/// What to do once the adapter tried did not answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum After {
    /// Connect to this one (after `SWITCH_WAIT`): the one other adapter there is (why, in words).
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

/// The candidates of `c` that may be taken by themselves in place of `tried`: sure, not `tried`, not in `skip` (the
/// adapters tried already in this round).
fn takeable(c: &[Candidate], tried: &str, skip: &[String]) -> Vec<Candidate> {
    c.iter()
        .filter(|c| {
            c.sure && !same_port(&c.spec, tried) && !skip.iter().any(|s| same_port(s, &c.spec))
        })
        .cloned()
        .collect()
}

/// What a bare USB-serial chip plugged in is, in words (one is never opened by itself).
fn bare_chips(usb: &[Candidate]) -> String {
    let bare: Vec<Candidate> = usb.iter().filter(|c| !c.sure).cloned().collect();
    if bare.is_empty() {
        String::new()
    } else {
        format!(
            " A USB-serial cable that does not name itself an OBD adapter is plugged in ({}): pick it in the adapter list \
             to try it.",
            names(&bare)
        )
    }
}

/// The next step after `tried` (the adapter this round started with) failed (`why`), from the USB devices plugged in
/// (`usb`) and the paired Bluetooth adapters (`paired`): only those that name themselves an OBD adapter, never `tried`,
/// never one in `skip` (tried already in this round). A USB adapter is there when it is plugged in, so one alone is taken
/// and several are offered; a Bluetooth adapter is there only if it answers, so the paired ones are probed first, unless
/// `probed` (a probe of them was made lately: they are not asked again on every try).
pub fn after_failure(
    tried: &str,
    why: &str,
    usb: &[Candidate],
    paired: &[Candidate],
    probed: bool,
    skip: &[String],
) -> After {
    let (sure_usb, others) = (takeable(usb, tried, skip), takeable(paired, tried, skip));
    let missed = missed(tried, why);
    match sure_usb.as_slice() {
        [one] => {
            return After::Switch(
                one.clone(),
                format!(
                    "{missed}. One adapter is plugged in: connecting to {} in {} s.",
                    one.label,
                    SWITCH_WAIT.as_secs()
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
    if !others.is_empty() && !probed {
        return After::Probe(others);
    }
    After::Nothing(nothing_else(tried, &missed, &others, &[], usb))
}

/// The next step once the paired Bluetooth adapters were probed (`reached`: each with whether it answered): the one that
/// answered is taken, several are offered, none is said with what was tried.
pub fn after_probe(
    tried: &str,
    why: &str,
    reached: &[(Candidate, Result<(), String>)],
    skip: &[String],
) -> After {
    let answered: Vec<Candidate> = takeable(
        &reached
            .iter()
            .filter(|r| r.1.is_ok())
            .map(|r| r.0.clone())
            .collect::<Vec<_>>(),
        tried,
        skip,
    );
    let missed = missed(tried, why);
    match answered.as_slice() {
        [one] => After::Switch(
            one.clone(),
            format!(
                "{missed}. {} answered: connecting to it instead in {} s.",
                one.label,
                SWITCH_WAIT.as_secs()
            ),
        ),
        [] => {
            let quiet: Vec<Candidate> = reached.iter().map(|r| r.0.clone()).collect();
            let why: Vec<String> = reached
                .iter()
                .filter_map(|r| r.1.as_ref().err().map(|e| format!("{}: {e}", r.0.label)))
                .collect();
            After::Nothing(nothing_else(tried, &missed, &quiet, &why, &[]))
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

/// "Nothing else answered", with what was tried, and the bare USB-serial cables there are.
fn nothing_else(
    tried: &str,
    missed: &str,
    paired: &[Candidate],
    why: &[String],
    usb: &[Candidate],
) -> String {
    let bt = if paired.is_empty() {
        "no other Bluetooth OBD adapter is paired (or not one not tried yet)".to_string()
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
        "Waiting for the adapter: {missed}. Nothing else to take in its place: no other adapter that names itself an \
         OBD adapter is plugged in on USB, and {bt}. Start the engine, or switch the ignition on and press the \
         adapter's button; trying {} again every {} s.{}",
        tried.trim(),
        RETRY.as_secs(),
        bare_chips(usb)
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
            sure: obd_name(name),
            port: Some(format!("/dev/{port}")),
        }
    }

    fn bt(mac: &str) -> Candidate {
        Candidate {
            spec: format!("bt:{mac}"),
            label: "OBDLink MX+ (Bluetooth)".into(),
            sure: true,
            port: None,
        }
    }

    /// A name names an OBD adapter by whole words only (the review: "icar" in "Ricardo", "obd" inside a word).
    #[test]
    fn obd_adapters_are_known_by_whole_words() {
        for yes in [
            "OBDLink MX+ 00000",
            "OBDLink EX",
            "V-LINK OBDII",
            "vLinker FS",
            "OBD-II",
            "Vgate iCar Pro",
            "ELM327 v1.5",
        ] {
            assert!(obd_name(yes), "{yes}");
        }
        for no in [
            "Ricardo's speaker",
            "Pixel Buds",
            "CP2102 USB to UART Bridge Controller",
            "FT232R USB UART",
            "Silicon Labs",
            "probdx",
            "",
        ] {
            assert!(!obd_name(no), "{no}");
        }
    }

    #[test]
    fn paired_obd_adapters_are_found_by_name() {
        let list = "Device AA:BB:CC:DD:EE:01 OBDLink MX+ 00000\nDevice AA:BB:CC:DD:EE:02 Pixel Buds\nDevice AA:BB:CC:DD:EE:03 vLinker FS\n\
                    Device not-a-mac OBDII\nDevice AA:BB:CC:DD:EE:04 V-LINK OBDII\nDevice AA:BB:CC:DD:EE:05 Ricardo's speaker\n";
        let found = paired_candidates(list);
        assert_eq!(
            found.iter().map(|c| c.spec.as_str()).collect::<Vec<_>>(),
            [
                "bt:AA:BB:CC:DD:EE:01",
                "bt:AA:BB:CC:DD:EE:03",
                "bt:AA:BB:CC:DD:EE:04"
            ]
        );
        assert_eq!(found[0].label, "OBDLink MX+ 00000 (Bluetooth)");
        assert!(paired_candidates("").is_empty());
    }

    /// ICA-130: "V-LINK" alone is a Vgate adapter's name (the word written with a hyphen, as a whole word) and "vLinker
    /// MC-Android" another's (Vgate's vLinker MC+ page gives it as the name to pair on Android); a phone, a headset and a
    /// speaker are not adapters, nothing is found inside a word, and the names that page says not to pair, "vLinker MC+"
    /// and "vLinker MC-IOS" (Bluetooth Low Energy, which RFCOMM does not reach), are not taken, while "OBDLink MX+"
    /// with its own "+" is. Made-up addresses.
    #[test]
    fn vgates_classic_names_are_picked_and_phones_and_headsets_are_not() {
        let list = "Device AA:BB:CC:DD:EE:01 V-LINK\nDevice AA:BB:CC:DD:EE:02 Pixel 8\n\
                    Device AA:BB:CC:DD:EE:03 vLinker MC+\nDevice AA:BB:CC:DD:EE:04 WH-1000XM4\n\
                    Device AA:BB:CC:DD:EE:05 IOS-Vlink\nDevice AA:BB:CC:DD:EE:06 Galaxy Buds2\n\
                    Device AA:BB:CC:DD:EE:07 Pavlink Speaker\nDevice AA:BB:CC:DD:EE:08 vLinker MC-IOS\n\
                    Device AA:BB:CC:DD:EE:09 vLinker MC-Android\nDevice AA:BB:CC:DD:EE:0A OBDLink MX+\n";
        let found = paired_candidates(list);
        assert_eq!(
            found.iter().map(|c| c.label.as_str()).collect::<Vec<_>>(),
            [
                "V-LINK (Bluetooth)",
                "vLinker MC-Android (Bluetooth)",
                "OBDLink MX+ (Bluetooth)"
            ]
        );
        assert!(found.iter().all(|c| c.sure));
        assert!(obd_name("Android-Vlink") && obd_name("v-link"));
        assert!(!obd_name("Pavlink Speaker") && !obd_name("link") && !obd_name("V LINK"));
    }

    /// ICA-233: the USB-serial devices plugged in (a made-up sysfs tree in the temporary folder), each at its kind's
    /// speed, named by what it says it is and written by its stable `/dev/serial/by-id/...` name where it has one: sure
    /// only when its product string names an OBD adapter (the OBDLink EX's manufacturer string is "ScanTool.net LLC",
    /// which names none: the product decides); a tuner is none.
    #[test]
    fn usb_adapters_are_the_obd_cables_plugged_in() {
        let root = std::env::temp_dir().join(format!("icarus-app-usb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (dev, vendor, product, maker, name, port) in [
            (
                "1-1",
                "0403",
                "6015",
                "ScanTool.net LLC",
                "OBDLink EX",
                Some("ttyUSB0"),
            ),
            ("1-2", "5059", "4040", "SCT LLC", "SCT MB103", None),
            (
                "1-3",
                "10c4",
                "ea60",
                "Silicon Labs",
                "CP2102 USB to UART Bridge Controller",
                Some("ttyUSB1"),
            ),
        ] {
            let d = root.join(dev);
            std::fs::create_dir_all(&d).unwrap();
            for (f, v) in [
                ("idVendor", vendor),
                ("idProduct", product),
                ("manufacturer", maker),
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
        let by_id = |port: &str| {
            (port == "ttyUSB0").then(|| {
                "/dev/serial/by-id/usb-ScanTool.net_LLC_OBDLink_EX_MADEUP0-if00-port0".to_string()
            })
        };
        let c = usb_candidates(&icarus_obd::devices::scan(&root), &by_id);
        assert_eq!(
            c,
            [
                Candidate {
                    spec: "/dev/serial/by-id/usb-ScanTool.net_LLC_OBDLink_EX_MADEUP0-if00-port0@115200"
                        .into(),
                    label: "OBDLink EX on ttyUSB0".into(),
                    sure: true,
                    port: Some("/dev/ttyUSB0".into()),
                },
                Candidate {
                    spec: "/dev/ttyUSB1@38400".into(),
                    label: "CP2102 USB to UART Bridge Controller on ttyUSB1".into(),
                    sure: false,
                    port: Some("/dev/ttyUSB1".into()),
                }
            ]
        );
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
        let two_usb = || {
            (
                vec![usb("ttyUSB0", "OBDLink EX"), usb("ttyUSB1", "OBDLink SX")],
                Vec::new(),
            )
        };
        let bare = || (vec![usb("ttyUSB0", "CP2102 USB to UART")], Vec::new());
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
        assert_eq!(
            choose(None, None, bare),
            chosen("sim", false, false),
            "a bare chip is never started with by itself"
        );
        assert_eq!(choose(None, None, none), chosen("sim", false, false));
    }

    /// ICA-233, the owner's case: the remembered Bluetooth adapter is off and one OBD adapter is plugged in: that one
    /// is taken after a moment, and the words say which and why. A bare chip beside it is not taken, only named.
    #[test]
    fn a_remembered_adapter_that_is_off_gives_way_to_the_one_plugged_in() {
        let tried = "bt:AA:BB:CC:DD:EE:01";
        let ex = usb("ttyUSB0", "OBDLink EX");
        let chip = usb("ttyUSB1", "CP2102 USB to UART");
        match after_failure(
            tried,
            "host is down",
            &[ex.clone(), chip.clone()],
            &[bt("AA:BB:CC:DD:EE:01")],
            false,
            &[],
        ) {
            After::Switch(c, words) => {
                assert_eq!(c, ex);
                assert_eq!(
                    words,
                    "bt:AA:BB:CC:DD:EE:01 did not answer (host is down). One adapter is plugged in: connecting to \
                     OBDLink EX on ttyUSB0 in 2 s."
                );
            }
            other => panic!("{other:?}"),
        }
        // the bare chip alone: never taken, named for picking
        match after_failure(tried, "host is down", std::slice::from_ref(&chip), &[], false, &[]) {
            After::Nothing(w) => assert!(
                w.contains("does not name itself an OBD adapter is plugged in (CP2102 USB to UART on ttyUSB1)"),
                "{w}"
            ),
            other => panic!("{other:?}"),
        }
        // the adapter tried is not its own way out, at another speed either
        let same = Candidate {
            spec: "/dev/ttyUSB0@38400".into(),
            ..ex.clone()
        };
        assert!(matches!(
            after_failure("/dev/ttyUSB0", "no answer", &[same], &[], false, &[]),
            After::Nothing(_)
        ));
        // nor one tried already in this round (the review: two that do not answer never take turns)
        assert!(matches!(
            after_failure(tried, "down", std::slice::from_ref(&ex), &[], false, std::slice::from_ref(&ex.spec)),
            After::Nothing(w) if w.contains(&format!("trying {tried} again every 10 s"))
        ));
    }

    /// Several plugged in: offered, not picked; none at all: what was tried, in words.
    #[test]
    fn several_are_offered_and_none_is_said() {
        let two = [usb("ttyUSB0", "OBDLink EX"), usb("ttyUSB1", "OBDLink SX")];
        match after_failure("bt:AA:BB:CC:DD:EE:01", "down", &two, &[], false, &[]) {
            After::Choose(c, words) => {
                assert_eq!(c.len(), 2);
                assert!(words.contains(
                    "2 adapters are plugged in (OBDLink EX on ttyUSB0; OBDLink SX on ttyUSB1)"
                ));
                assert!(words.contains("choose one in the adapter list"));
            }
            other => panic!("{other:?}"),
        }
        match after_failure("bt:AA:BB:CC:DD:EE:01", "down", &[], &[], false, &[]) {
            After::Nothing(words) => {
                assert!(words.starts_with(
                    "Waiting for the adapter: bt:AA:BB:CC:DD:EE:01 did not answer (down)."
                ));
                assert!(words.contains(
                    "no other adapter that names itself an OBD adapter is plugged in on USB"
                ));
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
                false,
                &[]
            ),
            After::Probe(vec![a.clone()])
        );
        assert!(matches!(
            after_failure(tried, "down", &[], std::slice::from_ref(&a), true, &[]),
            After::Nothing(w) if w.contains("did not answer (OBDLink MX+ (Bluetooth))")
        ));
        assert!(matches!(
            after_probe(tried, "down", &[(a.clone(), Ok(())), (b.clone(), Err("off".into()))], &[]),
            After::Switch(c, w) if c == a && w.ends_with("OBDLink MX+ (Bluetooth) answered: connecting to it instead in 2 s.")
        ));
        assert!(matches!(
            after_probe(tried, "down", &[(a.clone(), Ok(())), (b.clone(), Ok(()))], &[]),
            After::Choose(c, _) if c.len() == 2
        ));
        assert!(matches!(
            after_probe(
                tried,
                "down",
                &[(a.clone(), Ok(()))],
                std::slice::from_ref(&a.spec)
            ),
            After::Nothing(_)
        ));
        assert!(matches!(
            after_probe(tried, "down", &[(a, Err("host is down".into()))], &[]),
            After::Nothing(w) if w.contains("OBDLink MX+ (Bluetooth): host is down")
        ));
    }

    /// Plugging in and unplugging, told by the device whatever its speed; a port is the same through a symlink (a GPS
    /// named by `/dev/serial/by-id/...` is the adapter candidate on the port it leads to).
    #[test]
    fn plugging_in_and_unplugging_are_noticed() {
        let ex = usb("ttyUSB0", "OBDLink EX");
        let other = usb("ttyUSB1", "OBDLink SX");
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
        let dir = std::env::temp_dir().join(format!("icarus-app-port-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let port = dir.join("ttyUSB9");
        std::fs::write(&port, "").unwrap();
        let by_id = dir.join("usb-made-up-gps-if00-port0");
        std::os::unix::fs::symlink(&port, &by_id).unwrap();
        assert!(same_port(
            &format!("{}@38400", port.display()),
            &by_id.display().to_string()
        ));
        assert!(!same_port(
            "/dev/ttyUSB0@115200",
            &by_id.display().to_string()
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
