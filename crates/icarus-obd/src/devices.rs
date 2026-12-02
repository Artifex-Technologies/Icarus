//! Tuners and vehicle interfaces Icarus knows by their USB IDs, and which of them are plugged in now (`icarus devices`).
//!
//! The IDs come from the makers' own Windows and macOS driver files, read as data (docs/INTERFACES.md): what a device is on
//! the wire and how Linux reaches it, never how the maker's software works. Recognising a device and opening it is the first
//! step; speaking each one's own protocol comes device by device, learned by watching its maker's program in Limbo.
//!
//! Nothing here sends anything to a device: the scan reads `/sys`, and "can be opened" is checked with access(2), not by
//! opening it.

use std::path::{Path, PathBuf};

use crate::systree::SystemTree;

/// How Linux reaches a device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// A USB-serial chip Linux drives itself (cp210x, ftdi_sio, cdc_acm): the device is a `/dev/ttyUSB*` or `/dev/ttyACM*` port.
    Serial,
    /// No Linux driver binds: Icarus opens it through usbfs (`/dev/bus/usb/BBB/DDD`), as libusb does, which is how the
    /// makers' own macOS programs reach these devices too. FTDI chips under a maker's own IDs are reached this way (as FTDI's
    /// D2XX library does on Windows), so Linux's serial driver is not forced onto them.
    RawUsb,
}

/// A device (or, with no product ID, any device of that maker) Icarus recognises.
#[derive(Clone, Copy, Debug)]
pub struct Known {
    pub vendor: u16,
    pub product: Option<u16>,
    pub maker: &'static str,
    pub name: &'static str,
    pub access: Access,
    /// What it is for and what Icarus does with it so far.
    pub note: &'static str,
    /// The serial speed an OBD adapter on this chip is set to out of the box, when it is one Icarus speaks to (an ELM327
    /// or STN adapter on a USB-serial chip): the speed it is opened at first (a connection tries the other usual speeds
    /// when it does not answer there, `elm::SERIAL_SPEEDS`). None for a device that is no such adapter.
    pub speed: Option<u32>,
}

const fn dev(
    vendor: u16,
    product: u16,
    maker: &'static str,
    name: &'static str,
    access: Access,
    note: &'static str,
) -> Known {
    Known {
        vendor,
        product: Some(product),
        maker,
        name,
        access,
        note,
        speed: None,
    }
}

/// `k`, an OBD adapter's USB-serial chip whose adapters come set to `speed`.
const fn obd_cable(k: Known, speed: u32) -> Known {
    Known {
        speed: Some(speed),
        ..k
    }
}

/// Most specific first: a vendor-only entry comes after that vendor's products.
pub const KNOWN: &[Known] = &[
    dev(
        0x5059,
        0x4040,
        "SCT",
        "X4 (7015) / MB103",
        Access::RawUsb,
        "Ford tuner; its protocol is locked (a challenge-response with SCT's secret, encrypted data): use SCT's own program in a Limbo Windows guest",
    ),
    dev(
        0x5059,
        0x4080,
        "SCT / Derive",
        "device on Derive's WinUSB driver",
        Access::RawUsb,
        "recognised, its protocol not yet learned",
    ),
    Known {
        vendor: 0x5059,
        product: None,
        maker: "SCT / Derive",
        name: "device",
        access: Access::RawUsb,
        note: "a model Icarus has not seen",
        speed: None,
    },
    dev(
        0x1a84,
        0x0120,
        "COBB",
        "AccessPORT 2.0",
        Access::RawUsb,
        "recognised, its protocol not yet learned",
    ),
    dev(
        0x1a84,
        0x0121,
        "COBB",
        "AccessPORT 2.0B",
        Access::RawUsb,
        "recognised, its protocol not yet learned",
    ),
    dev(
        0x1a84,
        0x0210,
        "COBB",
        "USB to OBD cable (FTDI)",
        Access::RawUsb,
        "the AccessPORT's cable; recognised",
    ),
    dev(
        0x1a84,
        0x0211,
        "COBB",
        "USB to OBD cable (Atmel)",
        Access::RawUsb,
        "the AccessPORT's cable; recognised",
    ),
    dev(
        0x1a84,
        0x0212,
        "COBB",
        "USB to OBD cable (SS, FTDI)",
        Access::RawUsb,
        "the AccessPORT's cable; recognised",
    ),
    dev(
        0x1a84,
        0x0213,
        "COBB",
        "USB to OBD cable (Atmel)",
        Access::RawUsb,
        "the AccessPORT's cable; recognised",
    ),
    Known {
        vendor: 0x1a84,
        product: None,
        maker: "COBB",
        name: "device",
        access: Access::RawUsb,
        note: "a model Icarus has not seen",
        speed: None,
    },
    dev(
        0x0403,
        0xd018,
        "HP Tuners",
        "MPVI (two channels, A and B)",
        Access::RawUsb,
        "an FTDI FT2232 under HP Tuners' ID; recognised",
    ),
    dev(
        0x0403,
        0xd019,
        "HP Tuners",
        "CDV",
        Access::RawUsb,
        "an FTDI chip under HP Tuners' ID; recognised",
    ),
    dev(
        0x0403,
        0xcc4d,
        "Tactrix",
        "OpenPort 2.0",
        Access::Serial,
        "a J2534 cable (Linux's cdc_acm makes it /dev/ttyACM*): icarus obd --adapter openport",
    ),
    obd_cable(
    dev(
            0x10c4,
            0xea60,
            "Silicon Labs",
            "CP210x USB-serial (VF Tuner's WiFlash, many OBD cables)",
            Access::Serial,
            "a serial port; the WiFlash also answers over Wi-Fi at 192.168.4.1",
        ),
        38400,
    ),
    obd_cable(
    dev(
            0x0403,
            0x6001,
            "FTDI",
            "FT232R USB-serial (many ELM327 cables)",
            Access::Serial,
            "a serial port: icarus obd --adapter /dev/ttyUSB0",
        ),
        38400,
    ),
    obd_cable(
    dev(
            0x0403,
            0x6015,
            "FTDI",
            "FT231X USB-serial (OBDLink SX/EX and others)",
            Access::Serial,
            "a serial port: icarus obd --adapter /dev/ttyUSB0",
        ),
        115200,
    ),
];

/// What one plugged-in device is, by its IDs.
pub fn identify(vendor: u16, product: u16) -> Option<&'static Known> {
    KNOWN
        .iter()
        .find(|k| k.vendor == vendor && k.product == Some(product))
        .or_else(|| {
            KNOWN
                .iter()
                .find(|k| k.vendor == vendor && k.product.is_none())
        })
}

/// A recognised device that is plugged in.
#[derive(Clone, Debug)]
pub struct Found {
    pub known: &'static Known,
    pub vendor: u16,
    pub product: u16,
    /// What the device says it is (its USB strings), when it says.
    pub label: String,
    /// Its USB product string alone (what the udev rule's `ATTRS{product}` matches), empty when it gives none.
    pub product_name: String,
    /// Its usbfs node.
    pub node: PathBuf,
    /// Its serial ports, for a serial device.
    pub ports: Vec<String>,
}

/// Whether Icarus's udev rule (`packaging/70-icarus-tuners.rules`, which the icarus-git package installs) gives the
/// person at the seat this device, by its IDs and its USB product string. FTDI's own 0403:6001 is on too many other
/// devices to give out, and 0403:6015 only on OBDLink's cables (their product string says "OBDLink"). A test holds this
/// to the rule file, line by line.
pub fn udev_rule_covers(vendor: u16, product: u16, product_name: &str) -> bool {
    match (vendor, product) {
        (0x5059, _) | (0x1a84, _) => true,
        (0x10c4, 0xea60 | 0xea63 | 0xea70) => true,
        (0x0403, 0xd018 | 0xd019 | 0xcc4d) => true,
        (0x0403, 0x6015) => product_name.starts_with("OBDLink"),
        _ => false,
    }
}

/// What a serial port's owner group gives: on Arch and Labyrinth OS, the uucp group owns /dev/ttyUSB* and /dev/ttyACM*.
pub const UUCP: &str = "join the uucp group (sudo usermod -aG uucp $USER), then log in again";

/// Words that name an OBD adapter, as an adapter names itself over Bluetooth or in its USB product string: matched as
/// whole words of the name (letters and digits), so "obd" finds "OBD-II" and "OBDLink" finds "OBDLink MX+", and no word
/// is found inside another ("icar" is not in "Ricardo").
const OBD_WORDS: [&str; 14] = [
    "obd", "obd2", "obdii", "obdlink", "elm327", "vlinker", "vlink", "veepeak", "vgate", "bafx",
    "carista", "konnwei", "icar", "stn1110",
];

/// Whether `name` names an OBD adapter (`OBD_WORDS`, as whole words).
pub fn obd_name(name: &str) -> bool {
    name.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .any(|w| OBD_WORDS.contains(&w.to_ascii_lowercase().as_str()))
}

/// Whether the adapter `spec` may be opened by itself (ICA-233 review: the window's automatic connects and `icarus
/// record` with the remembered adapter), reading `/sys/bus/usb/devices` and the port's links.
pub fn may_open_by_itself(spec: &str) -> Result<(), String> {
    may_open_by_itself_in(
        &crate::systree::ThisSystem,
        Path::new("/sys/bus/usb/devices"),
        spec,
    )
}

/// `may_open_by_itself` through `tree`, the USB devices at `usb_root`: a serial port only when the device on it now names
/// itself an OBD adapter in its USB product string (`Found::names_obd_adapter`). A remembered port path can be any device
/// after a replug (a J2534 flasher or a microcontroller board on the same USB-serial chip takes `/dev/ttyUSB0` while the
/// adapter is unplugged), so what is there now decides, never the path. A port with nothing at it is let through (the
/// open fails, opening nothing); one with a device Icarus does not recognize as an OBD adapter's is not. Anything that is
/// not a serial port (Bluetooth, Wi-Fi, a stand-in) is let through.
pub fn may_open_by_itself_in(
    tree: &dyn SystemTree,
    usb_root: &Path,
    spec: &str,
) -> Result<(), String> {
    let spec = spec.trim();
    // a J2534 cable or an SLCAN adapter on a port (`openport:`, `mongoose:`, `slcan:`): the device there must be that
    // driver's own, by its USB IDs (`openport` alone finds its cable by them itself)
    for (prefix, ids, what) in [
        (
            "openport:",
            Some((0x0403u16, 0xcc4du16)),
            "a Tactrix OpenPort 2.0",
        ),
        ("mongoose:", None, "a Drewtech Mongoose"),
        ("slcan:", None, "an SLCAN adapter"),
    ] {
        let Some(rest) = spec.strip_prefix(prefix) else {
            continue;
        };
        let path = rest.split(['@', '#']).next().unwrap_or(rest);
        let Some(real) = tree.resolve(Path::new(path)) else {
            return Ok(());
        };
        let tty = real
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let found = scan_in(tree, usb_root)
            .into_iter()
            .find(|f| f.ports.contains(&tty));
        return match (found, ids) {
            (Some(f), Some(ids)) if (f.vendor, f.product) == ids => Ok(()),
            (Some(f), _) => Err(format!(
                "{path} is now {} {}, not {what} Icarus recognizes by its USB IDs: Icarus opens it only when picked \
                 or named",
                f.known.maker, f.known.name
            )),
            (None, _) => Err(format!(
                "{path} is not {what} Icarus recognizes by its USB IDs: Icarus opens it only when picked or named"
            )),
        };
    }
    if !spec.starts_with('/') {
        return Ok(());
    }
    let path = spec.split('@').next().unwrap_or(spec);
    let Some(real) = tree.resolve(Path::new(path)) else {
        return Ok(());
    };
    let tty = real
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    match scan_in(tree, usb_root)
        .into_iter()
        .find(|f| f.ports.contains(&tty))
    {
        Some(f) if f.names_obd_adapter() => Ok(()),
        Some(f) => Err(format!(
            "{path} is now {}, which does not name itself an OBD adapter: Icarus opens it only when picked or named",
            if f.product_name.is_empty() {
                f.known.name.to_string()
            } else {
                f.product_name.clone()
            }
        )),
        None => Err(format!(
            "{path} is not an OBD adapter Icarus recognizes on USB: Icarus opens it only when picked or named"
        )),
    }
}

impl Found {
    /// Whether its USB product string names an OBD adapter (`obd_name`): "OBDLink EX" does; a bare "CP2102 USB to UART
    /// Bridge Controller" or "FT232R USB UART" does not. The manufacturer string does not count (OBDLink's cables say
    /// "ScanTool.net LLC").
    pub fn names_obd_adapter(&self) -> bool {
        obd_name(&self.product_name)
    }

    /// The adapter as Icarus opens it (`/dev/ttyUSB0@115200`: `Target::parse`'s form), when this device is an OBD
    /// adapter's USB-serial chip (`Known::speed`) with a serial port: its first port, at the speed its kind is set to out
    /// of the box. None for anything else (a tuner, a J2534 cable, a chip Linux's driver has not taken yet).
    pub fn adapter(&self) -> Option<String> {
        let speed = self.known.speed?;
        let port = self.ports.first()?;
        Some(format!("/dev/{port}@{speed}"))
    }

    /// Whether Icarus can use it now, and if not, what to do: the udev rule where it covers the device (and the uucp group
    /// for a serial port when the rule is installed already), the uucp group alone for a serial port it does not cover.
    pub fn status(&self, can_open: impl Fn(&Path) -> bool) -> String {
        let rule = udev_rule_covers(self.vendor, self.product, &self.product_name);
        match self.known.access {
            Access::Serial if self.ports.is_empty() => {
                "no serial port yet (Linux's driver did not take it)".into()
            }
            Access::Serial => {
                let p = Path::new("/dev").join(&self.ports[0]);
                if can_open(&p) {
                    format!("ready: {}", p.display())
                } else if rule {
                    format!(
                        "{} is there but not yours to open: install the icarus-git package (its udev rule), then plug it \
                         in again; with the package installed already, {UUCP}",
                        p.display()
                    )
                } else {
                    format!("{} is there but not yours to open: {UUCP}", p.display())
                }
            }
            Access::RawUsb if can_open(&self.node) => "ready: Icarus can open it (raw USB)".into(),
            Access::RawUsb if rule => {
                "plugged in, but not yours to open: install the icarus-git package (its udev rule), then plug it in again"
                    .into()
            }
            Access::RawUsb => {
                "plugged in, but not yours to open: Icarus's udev rule does not cover it yet (it would need a line for \
                 its IDs)"
                    .into()
            }
        }
    }
}

fn hex(tree: &dyn SystemTree, root: &Path, dev: &str, file: &str) -> Option<u16> {
    u16::from_str_radix(tree.read(&root.join(dev).join(file))?.trim(), 16).ok()
}

fn text(tree: &dyn SystemTree, root: &Path, dev: &str, file: &str) -> String {
    tree.read(&root.join(dev).join(file))
        .map(|s| s.trim().to_string())
        .unwrap_or_default()
}

/// The recognised devices plugged in now, read from `root` (`/sys/bus/usb/devices`).
pub fn scan(root: &Path) -> Vec<Found> {
    scan_in(&crate::systree::ThisSystem, root)
}

/// `scan`, reading through `tree` (ICA-216: `icarus doctor` and its tests' made-up computer). A device's serial number
/// (its `serial` file) is never read.
pub fn scan_in(tree: &dyn SystemTree, root: &Path) -> Vec<Found> {
    let Some(names) = tree.list(root) else {
        return vec![];
    };
    let mut out = Vec::new();
    for dev in names.iter().filter(|n| !n.contains(':')) {
        let (Some(vendor), Some(product)) = (
            hex(tree, root, dev, "idVendor"),
            hex(tree, root, dev, "idProduct"),
        ) else {
            continue;
        };
        let Some(known) = identify(vendor, product) else {
            continue;
        };
        let product_name = text(tree, root, dev, "product");
        let label = [text(tree, root, dev, "manufacturer"), product_name.clone()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let bus: u32 = text(tree, root, dev, "busnum").parse().unwrap_or(0);
        let num: u32 = text(tree, root, dev, "devnum").parse().unwrap_or(0);
        let mut ports = Vec::new();
        for iface in names.iter().filter(|n| n.starts_with(&format!("{dev}:"))) {
            let d = root.join(iface);
            for n in tree.list(&d).unwrap_or_default() {
                if n.starts_with("ttyUSB") {
                    ports.push(n);
                } else if n == "tty" {
                    ports.extend(tree.list(&d.join("tty")).unwrap_or_default());
                }
            }
        }
        ports.sort();
        out.push(Found {
            known,
            vendor,
            product,
            label,
            product_name,
            node: PathBuf::from(format!("/dev/bus/usb/{bus:03}/{num:03}")),
            ports,
        });
    }
    out
}

/// Whether this user may read and write `p` (access(2): permissions and ACLs, such as udev's uaccess). Opens nothing.
pub fn can_open(p: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) else {
        return false;
    };
    unsafe { libc::access(c.as_ptr(), libc::R_OK | libc::W_OK) == 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usb(
        root: &Path,
        dev: &str,
        vendor: &str,
        product: &str,
        label: (&str, &str),
        bus: u32,
        num: u32,
    ) {
        let d = root.join(dev);
        std::fs::create_dir_all(&d).unwrap();
        for (f, v) in [
            ("idVendor", vendor),
            ("idProduct", product),
            ("manufacturer", label.0),
            ("product", label.1),
        ] {
            std::fs::write(d.join(f), format!("{v}\n")).unwrap();
        }
        std::fs::write(d.join("busnum"), format!("{bus}\n")).unwrap();
        std::fs::write(d.join("devnum"), format!("{num}\n")).unwrap();
    }

    /// The table here and the one in docs/INTERFACES.md ("Recognised now") list the same devices: the window's settings show
    /// this one (ICA-79), the doc explains it.
    #[test]
    fn every_known_device_is_in_the_interfaces_doc() {
        let doc = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/INTERFACES.md"
        ))
        .unwrap();
        let table: String = doc
            .split("## Recognised now")
            .nth(1)
            .and_then(|t| t.split("\n## ").next())
            .unwrap()
            .to_string();
        for k in KNOWN {
            let vendor = format!("{:04x}", k.vendor);
            let found = match k.product {
                // written in full ("5059:4040"), or after the vendor's first ID in the same cell ("1a84:0120` / `0121")
                Some(p) => {
                    table.contains(&format!("{vendor}:{p:04x}"))
                        || table.lines().any(|l| {
                            l.contains(&format!("`{vendor}:")) && l.contains(&format!("`{p:04x}`"))
                        })
                }
                None => table.contains(&format!("{vendor}:")),
            };
            assert!(
                found,
                "{} {} ({vendor}:{:04x?}) is not in docs/INTERFACES.md's table",
                k.maker, k.name, k.product
            );
        }
    }

    #[test]
    fn known_devices_are_named_by_their_ids() {
        assert_eq!(identify(0x5059, 0x4040).unwrap().name, "X4 (7015) / MB103");
        assert_eq!(identify(0x1a84, 0x0121).unwrap().name, "AccessPORT 2.0B");
        assert_eq!(
            identify(0x1a84, 0x0999).unwrap().note,
            "a model Icarus has not seen",
            "any COBB device is still COBB's"
        );
        assert_eq!(identify(0x0403, 0xd018).unwrap().maker, "HP Tuners");
        assert!(identify(0x046d, 0xc52b).is_none(), "a mouse is not a tuner");
    }

    #[test]
    fn a_scan_finds_tuners_and_their_ports() {
        let root = std::env::temp_dir().join(format!("icarus-usb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        usb(&root, "1-9", "5059", "4040", ("SCT LLC", "SCT MB103"), 1, 8);
        usb(&root, "1-4", "046d", "c52b", ("Logitech", "Receiver"), 1, 3);
        usb(
            &root,
            "3-2",
            "10c4",
            "ea60",
            ("Silicon Labs", "CP2102 USB to UART Bridge Controller"),
            3,
            5,
        );
        std::fs::create_dir_all(root.join("3-2:1.0/ttyUSB0")).unwrap();
        let found = scan(&root);
        assert_eq!(found.len(), 2, "{found:?}");
        let sct = &found[0];
        assert_eq!(
            (sct.known.maker, sct.label.as_str()),
            ("SCT", "SCT LLC SCT MB103")
        );
        assert_eq!(sct.node, PathBuf::from("/dev/bus/usb/001/008"));
        assert_eq!(sct.status(|_| true), "ready: Icarus can open it (raw USB)");
        assert!(sct.status(|_| false).contains("udev rule"));
        let cp = &found[1];
        assert_eq!(cp.ports, vec!["ttyUSB0"]);
        assert_eq!(cp.status(|_| true), "ready: /dev/ttyUSB0");
        // ICA-233: an OBD cable's chip is an adapter, at its kind's speed; a tuner is not
        assert_eq!(cp.adapter().as_deref(), Some("/dev/ttyUSB0@38400"));
        assert_eq!(sct.adapter(), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// ICA-233's second review: by itself, a port is opened only while the device on it names itself an OBD adapter in
    /// its USB product string (the OBDLink EX's manufacturer string is "ScanTool.net LLC": the product decides), also
    /// through a `/dev/serial/by-id/...` link; a bare chip or an unknown device at the remembered port is not; a port
    /// with nothing at it, Bluetooth and a stand-in are let through. A made-up sysfs tree and /dev in the temporary
    /// folder.
    #[test]
    fn only_an_obd_adapter_is_opened_by_itself() {
        let root = std::env::temp_dir().join(format!("icarus-usb-gate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let sys = root.join("sys");
        usb(
            &sys,
            "1-1",
            "0403",
            "6015",
            ("ScanTool.net LLC", "OBDLink EX"),
            1,
            2,
        );
        usb(
            &sys,
            "1-2",
            "10c4",
            "ea60",
            ("Silicon Labs", "CP2102 USB to UART Bridge Controller"),
            1,
            3,
        );
        for (dev, port) in [("1-1", "ttyUSB0"), ("1-2", "ttyUSB1")] {
            std::fs::create_dir_all(sys.join(format!("{dev}:1.0/{port}"))).unwrap();
        }
        let dev = root.join("dev");
        std::fs::create_dir_all(dev.join("serial/by-id")).unwrap();
        for t in ["ttyUSB0", "ttyUSB1", "ttyUSB2"] {
            std::fs::write(dev.join(t), "").unwrap();
        }
        let by_id = dev.join("serial/by-id/usb-ScanTool.net_LLC_OBDLink_EX_MADEUP0-if00-port0");
        std::os::unix::fs::symlink(dev.join("ttyUSB0"), &by_id).unwrap();
        let tree = crate::systree::ThisSystem;
        let gate = |spec: String| may_open_by_itself_in(&tree, &sys, &spec);
        let ex = scan(&sys).into_iter().find(|f| f.vendor == 0x0403).unwrap();
        assert!(ex.names_obd_adapter() && ex.label == "ScanTool.net LLC OBDLink EX");
        assert!(gate(format!("{}@115200", dev.join("ttyUSB0").display())).is_ok());
        assert!(gate(format!("{}@115200", by_id.display())).is_ok());
        let chip = gate(format!("{}@38400", dev.join("ttyUSB1").display())).unwrap_err();
        assert!(
            chip.contains("is now CP2102 USB to UART Bridge Controller, which does not name itself an OBD adapter"),
            "{chip}"
        );
        let unknown = gate(dev.join("ttyUSB2").display().to_string()).unwrap_err();
        assert!(
            unknown.contains("not an OBD adapter Icarus recognizes"),
            "{unknown}"
        );
        for spec in [
            dev.join("ttyUSB9").display().to_string(),
            "bt:AA:BB:CC:DD:EE:01".into(),
            "sim".into(),
            "openport".into(),
        ] {
            assert!(gate(spec.clone()).is_ok(), "{spec}");
        }
        // the third review: a driver's own port form is judged by that driver's USB IDs
        usb(
            &sys,
            "1-3",
            "0403",
            "cc4d",
            ("Tactrix Inc.", "OpenPort 2.0"),
            1,
            4,
        );
        std::fs::create_dir_all(sys.join("1-3:1.0/tty/ttyACM0")).unwrap();
        std::fs::write(dev.join("ttyACM0"), "").unwrap();
        let acm0 = dev.join("ttyACM0").display().to_string();
        assert!(gate(format!("openport:{acm0}")).is_ok());
        let not_openport = gate(format!("openport:{}", dev.join("ttyUSB1").display())).unwrap_err();
        assert!(
            not_openport.contains("not a Tactrix OpenPort 2.0 Icarus recognizes"),
            "{not_openport}"
        );
        assert!(gate(format!("mongoose:{acm0}")).is_err());
        assert!(gate(format!("slcan:{acm0}@115200#500k")).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// ICA-203: a serial cable that cannot be opened gets the udev rule's advice only when the rule covers it (an OBDLink
    /// EX, a CP210x), and the uucp group's otherwise (an FT232R cable, a 0403:6015 that is not OBDLink's).
    #[test]
    fn a_cable_the_rule_does_not_cover_gets_the_uucp_group() {
        let root = std::env::temp_dir().join(format!("icarus-usb-uucp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (dev, vendor, product, label, num) in [
            ("1-1", "0403", "6015", ("OBDLink", "OBDLink EX"), 2),
            ("1-2", "0403", "6015", ("FTDI", "FT231X USB UART"), 3),
            ("1-3", "0403", "6001", ("FTDI", "FT232R USB UART"), 4),
            (
                "1-4",
                "10c4",
                "ea60",
                ("Silicon Labs", "CP2102 USB to UART Bridge Controller"),
                5,
            ),
        ] {
            usb(&root, dev, vendor, product, label, 1, num);
            std::fs::create_dir_all(root.join(format!("{dev}:1.0/ttyUSB{}", num - 2))).unwrap();
        }
        let found = scan(&root);
        // ICA-233: the OBDLink EX's chip at the speed OBDLink's cables come set to
        assert_eq!(
            found
                .iter()
                .find(|f| f.product_name == "OBDLink EX")
                .and_then(Found::adapter)
                .as_deref(),
            Some("/dev/ttyUSB0@115200")
        );
        let said: Vec<(String, String)> = found
            .iter()
            .map(|f| (f.product_name.clone(), f.status(|_| false)))
            .collect();
        assert_eq!(said.len(), 4, "{said:?}");
        let udev = "install the icarus-git package (its udev rule), then plug it in again";
        let uucp = "join the uucp group (sudo usermod -aG uucp $USER), then log in again";
        for (name, status) in &said {
            match name.as_str() {
                "OBDLink EX" | "CP2102 USB to UART Bridge Controller" => {
                    assert!(
                        status.contains(udev) && status.ends_with(uucp),
                        "{name}: {status}"
                    )
                }
                _ => assert!(
                    !status.contains("udev")
                        && status.ends_with(&format!("not yours to open: {uucp}")),
                    "{name}: {status}"
                ),
            }
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The rule file's lines, each as (vendor, products: empty for any, product string prefix: empty for any).
    fn rule_lines() -> Vec<(String, Vec<String>, String)> {
        let rules = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../packaging/70-icarus-tuners.rules"
        ))
        .unwrap();
        let value = |line: &str, key: &str| -> Option<String> {
            line.split(',')
                .map(str::trim)
                .find_map(|m| m.strip_prefix(key)?.strip_prefix("==\""))
                .map(|v| v.trim_end_matches('"').to_string())
        };
        rules
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(|l| {
                let attr = |k: &str| {
                    value(l, &format!("ATTRS{{{k}}}")).or_else(|| value(l, &format!("ATTR{{{k}}}")))
                };
                (
                    attr("idVendor").unwrap_or_default(),
                    attr("idProduct")
                        .map(|p| p.split('|').map(str::to_string).collect())
                        .unwrap_or_default(),
                    attr("product")
                        .unwrap_or_default()
                        .trim_end_matches('*')
                        .to_string(),
                )
            })
            .collect()
    }

    /// ICA-203: every known device the udev advice is given for has a line in the rule that matches it, and the ones it is
    /// not given for have none: what `status` says and what the package installs agree.
    #[test]
    fn the_udev_advice_follows_the_rule_file() {
        let lines = rule_lines();
        assert!(lines.len() >= 6, "{lines:?}");
        let matches = |vendor: u16, product: u16, name: &str| {
            lines.iter().any(|(v, ps, prefix)| {
                *v == format!("{vendor:04x}")
                    && (ps.is_empty() || ps.contains(&format!("{product:04x}")))
                    && name.starts_with(prefix.as_str())
            })
        };
        for k in KNOWN {
            // a vendor-only entry: any product of that maker
            let product = k.product.unwrap_or(0x0001);
            for name in ["OBDLink EX", "FT231X USB UART", ""] {
                assert_eq!(
                    udev_rule_covers(k.vendor, product, name),
                    matches(k.vendor, product, name),
                    "{} {} ({:04x}:{product:04x}, {name:?}): status and the rule file disagree",
                    k.maker,
                    k.name,
                    k.vendor
                );
            }
        }
        assert!(!matches(0x0403, 0x6001, "FT232R USB UART"));
        assert!(
            matches(0x0403, 0x6015, "OBDLink EX") && !matches(0x0403, 0x6015, "FT231X USB UART")
        );
    }
}
