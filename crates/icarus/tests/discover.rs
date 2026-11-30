//! ICA-125: the discovery reads through the command itself, on the simulated vehicle: `obd module ID --discover` and the
//! info types in `obd info`. Each test gets a home of its own (HOME and the XDG folders in a temp folder, removed
//! after), so nothing of the real home is read or written.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A home of the test's own, removed when dropped.
struct Home(PathBuf);

impl Home {
    fn new(tag: &str) -> Home {
        let dir = std::env::temp_dir().join(format!(
            "icarus-discover-{tag}-{}-{:?}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Home(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    /// A file's path in this home, as a command line takes it.
    fn at(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }

    /// `icarus ARGS` in this home, with no default adapter and no read-only variable.
    fn icarus(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_icarus"))
            .args(args)
            .env("HOME", self.path())
            .env("XDG_CONFIG_HOME", self.path().join("config"))
            .env("XDG_STATE_HOME", self.path().join("state"))
            .env("XDG_DATA_HOME", self.path().join("data"))
            .env_remove("ICARUS_ADAPTER")
            .env_remove("ICARUS_READ_ONLY")
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap()
    }

    /// The command's output, which must have ended well.
    fn ok(&self, args: &[&str]) -> String {
        let o = self.icarus(args);
        assert!(
            o.status.success(),
            "icarus {args:?} failed:\n{}\n{}",
            text(&o.stdout),
            text(&o.stderr)
        );
        text(&o.stdout)
    }

    /// `icarus ARGS --record FILE` in this home: what it said, and the session it recorded.
    fn recorded(&self, args: &[&str], file: &str) -> (String, String) {
        let file = self.at(file);
        let mut all = args.to_vec();
        all.extend(["--record", &file]);
        let said = self.ok(&all);
        (said, std::fs::read_to_string(&file).unwrap())
    }

    /// Every file under this home, as paths from it.
    fn files(&self) -> Vec<String> {
        fn walk(dir: &Path, root: &Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, root, out);
                } else {
                    out.push(p.strip_prefix(root).unwrap().to_string_lossy().into_owned());
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.0, &self.0, &mut out);
        out.sort();
        out
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// The requests a recorded session (`--record FILE`) sent to the module at request ID `header`, in order: the lines
/// between the adapter's `ATSH<header>` and its next `ATSH`.
fn sent_to(session: &str, header: &str) -> Vec<String> {
    let mut to = String::new();
    let mut out = Vec::new();
    for line in session.lines().filter_map(|l| l.strip_prefix('>')) {
        match line.strip_prefix("ATSH") {
            Some(h) => to = h.to_string(),
            None if to == header && !line.starts_with("AT") => out.push(line.to_string()),
            None => {}
        }
    }
    out
}

/// What `obd module` asks of any module before discovery: whether it is there, its identity and its codes.
const IDENTITY_AND_CODES: [&str; 9] = [
    "3E00", "22F187", "22F188", "22F189", "22F18A", "22F191", "22F197", "22F190", "1902FF",
];

/// `obd module 7E0 --discover` on the simulated vehicle: its identity and codes as before, then the codes it can set,
/// its identification block and its local identifiers by their bit maps, with the identifier that is there but locked
/// kept as such. The simulated vehicle is no vehicle: nothing lands under Documents, and the only file kept is its
/// record in Icarus's state folder.
#[test]
fn obd_module_discover_shows_what_a_module_has() {
    assert!(icarus_obd::test_home_active());
    let home = Home::new("module");
    let out = home.ok(&["obd", "module", "7E0", "--discover", "--adapter", "sim"]);
    for line in [
        "     part number       89661-ICARUS",
        "     trouble code      P0171-00  failing now, confirmed (UDS)",
        "     codes it can set  3 (19 0A; status bits it supports: FF)",
        "                       P0171-00 U0100-00 U0121-00",
        "     ID block          22 F180-F1FF: 2 of 124 asked answered",
        "                       F187  89661-ICARUS  (answered, 12 bytes)",
        "                       122 not there",
        "     local identifiers bit maps at 21 00 20 40 60 80 A0 C0",
        "                       their bytes: 28000001 08000001 00000001 00000001 00000001 02000001 40000000",
        "                       listed: 03 05 25 A7 C2",
        "                       no map lists 04: answered, 3 bytes",
        "                       no map lists 26: exists, locked (security access denied; Icarus unlocks nothing)",
        "                       neighbors asked and not there: 02 06 24 A6 A8 C1 C3",
    ] {
        assert!(out.contains(line), "no {line:?} in:\n{out}");
    }
    let files = home.files();
    assert_eq!(files, ["state/icarus/sim/record.json"], "{files:#?}");
    // without the flag, the command is what it was
    let plain = home.ok(&["obd", "module", "7E0", "--adapter", "sim"]);
    assert!(
        plain.contains("part number") && !plain.contains("codes it can set"),
        "{plain}"
    );
}

/// A module behind the gateway is named by its address byte (750.40, the main body module): its identity and codes, and
/// with `--discover` its reads, each request with that address byte. A value of the cluster's identification block
/// that holds the vehicle's VIN is shown masked.
#[test]
fn a_module_behind_the_gateway_and_a_vin_in_a_value() {
    let home = Home::new("gateway");
    let out = home.ok(&["obd", "module", "750.40", "--discover", "--adapter", "sim"]);
    for line in [
        "     behind the gateway at 750, address 40 (read only)",
        "     part number       89221-ICARUS",
        "     codes it can set  19 0A: not there (7F 12: sub-function not supported)",
        "     ID block          22 F180-F1FF: 2 of 124 asked answered",
    ] {
        assert!(out.contains(line), "no {line:?} in:\n{out}");
    }
    let o = home.icarus(&["obd", "module", "750.4G", "--adapter", "sim"]);
    assert!(!o.status.success() && text(&o.stderr).contains("4G is not an address byte in hex"));
    let cluster = home.ok(&["obd", "module", "7C0", "--discover", "--adapter", "sim"]);
    for line in [
        "                       F1A0  *****************  (answered, 17 bytes; a VIN in it is masked)",
        "                       F1A2  exists, locked (security access denied; Icarus unlocks nothing)",
    ] {
        assert!(cluster.contains(line), "no {line:?} in:\n{cluster}");
    }
}

/// A module kept to identity gets strictly what `obd module` already reads of it: with `--discover` the session
/// recorded holds the same requests to it as without, and the reason is shown. So for the airbag module, and for a
/// module at an address nothing names (the tire pressure module behind the gateway, which the Toyota profile does not
/// list). A chassis module (the ABS) gets the one code request, said twice, and neither sweep.
#[test]
fn a_module_kept_to_identity_is_sent_nothing_more_with_discover() {
    let home = Home::new("identity");
    let module = |id: &'static str, discover: bool, file: &str| {
        let mut args = vec!["obd", "module", id, "--fresh", "--adapter", "sim"];
        if discover {
            args.push("--discover");
        }
        home.recorded(&args, file)
    };
    let (_, plain) = module("780", false, "plain.txt");
    let (said, discovered) = module("780", true, "discover.txt");
    assert!(
        said.contains(
            "     discovery         780: none of the discovery reads is made (airbag module: identity only); \
             nothing was sent to it"
        ),
        "{said}"
    );
    let to_airbag = sent_to(&discovered, "780");
    assert_eq!(to_airbag, sent_to(&plain, "780"));
    assert_eq!(to_airbag, IDENTITY_AND_CODES);
    // an address nothing names
    let (said, tires) = module("750.2A", true, "tires.txt");
    assert!(
        said.contains("what 750.2A is, is not known: the toyota profile names no module at 750.2A")
            && said.contains("nothing was sent to it"),
        "{said}"
    );
    assert_eq!(sent_to(&tires, "750"), IDENTITY_AND_CODES);
    // the ABS: 19 0A (it speaks KWP2000 and refuses it, asked once more before that is kept), and no identifier of
    // either sweep
    let (said, abs) = module("7B0", true, "abs.txt");
    assert!(
        said.contains("codes it can set  19 0A: not there (7F 11: service not supported)"),
        "{said}"
    );
    assert_eq!(
        said.matches("chassis and driver-assist modules get identity only")
            .count(),
        2,
        "{said}"
    );
    assert!(said.contains("none of 21 00-FF is listed"), "{said}");
    let to_abs = sent_to(&abs, "7B0");
    assert_eq!(to_abs.iter().filter(|r| *r == "190A").count(), 2);
    assert!(
        !to_abs
            .iter()
            .any(|r| r.starts_with("21") || r.starts_with("22F1A")),
        "{to_abs:?}"
    );
}

/// `--make` beside a VIN that says another make lifts nothing: the gates of both hold, and that is said. Ford's
/// profile alone would have the Toyota's ABS swept whole by `obd asbuilt`; with both, nothing is sent to it. A make or
/// a set that is not there is said before the adapter is opened.
#[test]
fn a_make_named_beside_the_vins_adds_its_gates_and_lifts_none() {
    let home = Home::new("makes");
    let o = home.icarus(&[
        "obd",
        "module",
        "7C0",
        "--discover",
        "--make",
        "ford",
        "--adapter",
        "sim",
    ]);
    let (said, err) = (text(&o.stdout), text(&o.stderr));
    assert!(o.status.success(), "{said}{err}");
    assert!(
        err.contains(
            "the VIN says this is a toyota and --make names ford: the gates of both makes hold"
        ),
        "{err}"
    );
    assert!(
        said.contains("the ford profile names no module at 7C0") && !said.contains("ID block"),
        "{said}"
    );
    let session = home.at("asbuilt.txt");
    let o = home.icarus(&[
        "obd",
        "asbuilt",
        "7B0",
        "--make",
        "ford",
        "--adapter",
        "sim",
        "--record",
        &session,
    ]);
    let err = text(&o.stderr);
    assert!(!o.status.success(), "{err}");
    assert!(
        err.contains("the gates of both makes hold")
            && err.contains("by the toyota profile's gates:")
            && err.contains("chassis and driver-assist")
            && err.contains("nothing was sent to it"),
        "{err}"
    );
    let tape = std::fs::read_to_string(&session).unwrap();
    assert!(sent_to(&tape, "7B0").is_empty(), "{tape}");
    // the make's own name changes nothing
    let o = home.icarus(&[
        "obd",
        "asbuilt",
        "7C0",
        "--make",
        "toyota",
        "--adapter",
        "sim",
    ]);
    assert!(o.status.success() && !text(&o.stderr).contains("both makes"));
    // names that are not there: said before the adapter is opened
    for args in [
        &["obd", "module", "7C0", "--discover", "--make", "nosuchmake"][..],
        &["obd", "module", "7C0", "--discover", "--set", "nosuchset"][..],
        &["obd", "asbuilt", "7C0", "--make", "nosuchmake"][..],
        &["obd", "asbuilt", "7C0", "--set", "nosuchset"][..],
    ] {
        let all: Vec<&str> = args.iter().copied().chain(["--adapter", "sim"]).collect();
        let o = home.icarus(&all);
        let (said, err) = (text(&o.stdout), text(&o.stderr));
        assert!(!o.status.success(), "{args:?}");
        assert!(
            err.contains("nosuch") && !err.contains("connecting") && said.is_empty(),
            "{args:?}: {said}{err}"
        );
    }
}

/// A recorded session holds only what went out: on a second run the vehicle's record spares the reads the module
/// refused for good, and they are not on that run's tape.
#[test]
fn a_recording_leaves_out_the_reads_the_record_spared() {
    let home = Home::new("spared");
    let args = ["obd", "module", "780", "--adapter", "sim"];
    let (_, first) = home.recorded(&args, "first.txt");
    let (_, second) = home.recorded(&args, "second.txt");
    assert_eq!(sent_to(&first, "780"), IDENTITY_AND_CODES);
    // F189, F18A, F191, F197 and F190 are "not there" at the airbag module: refused for good, so not asked again
    assert_eq!(
        sent_to(&second, "780"),
        ["3E00", "22F187", "22F188", "1902FF"]
    );
}

/// `obd info` lists the service 09 info types each module offers, from one `09 00`.
#[test]
fn obd_info_lists_each_modules_info_types() {
    let home = Home::new("info");
    let (out, session) = home.recorded(&["obd", "info", "--adapter", "sim"], "info.txt");
    for line in [
        "        info types (service 09): 02 VIN, 04 calibration IDs, 06 calibration verification numbers (CVN), 08 \
         in-use performance counters, 0A module name",
        "        info types (service 09): 04 calibration IDs, 0A module name",
    ] {
        assert!(out.contains(line), "no {line:?} in:\n{out}");
    }
    let asked = sent_to(&session, "7DF");
    assert_eq!(
        asked.iter().filter(|r| *r == "0900").count(),
        1,
        "{asked:?}"
    );
}
