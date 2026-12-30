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
    /// What it can do for a job (ICA-131), when Icarus knows its lines: the Tactrix cables. None for a tuner whose lines
    /// are not learned, and for an OBD adapter's USB-serial chip, whose record comes from what the device calls itself
    /// (`Found::capability`): the same chips are in many devices that are no OBD adapter.
    pub capability: Option<&'static Capability>,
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
        capability: None,
    }
}

/// `k`, an OBD adapter's USB-serial chip whose adapters come set to `speed`.
const fn obd_cable(k: Known, speed: u32) -> Known {
    Known {
        speed: Some(speed),
        ..k
    }
}

/// `k`, which can do what `c` says.
const fn able(k: Known, c: &'static Capability) -> Known {
    Known {
        capability: Some(c),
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
        capability: None,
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
        capability: None,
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
    able(
        dev(
            0x0403,
            0xcc4d,
            "Tactrix",
            "OpenPort 2.0",
            Access::Serial,
            "a J2534 cable (Linux's cdc_acm makes it /dev/ttyACM*): icarus obd --adapter openport",
        ),
        &OPENPORT_20,
    ),
    // the OpenPort 1.3: FTDI chips under Tactrix's own IDs, which Linux's ftdi_sio binds (the kernel's ftdi_sio_ids.h,
    // FTDI_TACTRIX_OPENPORT_13M_PID, _13S_PID and _13U_PID, listed in ftdi_sio.c's id_table)
    able(
        dev(
            0x0403,
            0xcc48,
            "Tactrix",
            "OpenPort 1.3 (Mitsubishi)",
            Access::Serial,
            OPENPORT_13,
        ),
        &OPENPORT_13_CABLE,
    ),
    able(
        dev(
            0x0403,
            0xcc49,
            "Tactrix",
            "OpenPort 1.3 (Subaru)",
            Access::Serial,
            OPENPORT_13,
        ),
        &OPENPORT_13_CABLE,
    ),
    able(
        dev(
            0x0403,
            0xcc4a,
            "Tactrix",
            "OpenPort 1.3 (Universal)",
            Access::Serial,
            OPENPORT_13,
        ),
        &OPENPORT_13_CABLE,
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
    // generic USB-serial chips many cheap ELM327 cables are built on: WCH's, which Linux's ch341 driver binds (its
    // id_table in ch341.c lists 1a86:7523 and 1a86:5523), and Prolific's, which the pl2303 driver binds (pl2303.h's
    // PL2303_PRODUCT_ID 2303 and PL2303_PRODUCT_ID_GC 23a3, both in pl2303.c's id_table)
    obd_cable(
        dev(
            0x1a86,
            0x7523,
            "WCH",
            "CH340/CH341 USB-serial (many ELM327 cables)",
            Access::Serial,
            GENERIC_SERIAL,
        ),
        38400,
    ),
    obd_cable(
        dev(
            0x1a86,
            0x5523,
            "WCH",
            "CH340/CH341 USB-serial (many ELM327 cables)",
            Access::Serial,
            GENERIC_SERIAL,
        ),
        38400,
    ),
    obd_cable(
        dev(
            0x067b,
            0x2303,
            "Prolific",
            "PL2303 USB-serial (many ELM327 cables)",
            Access::Serial,
            GENERIC_SERIAL,
        ),
        38400,
    ),
    obd_cable(
        dev(
            0x067b,
            0x23a3,
            "Prolific",
            "PL2303GC USB-serial",
            Access::Serial,
            GENERIC_SERIAL,
        ),
        38400,
    ),
];

/// What a Tactrix OpenPort 1.3 is to Icarus: recognized, nothing more.
const OPENPORT_13: &str =
    "a K-line serial cable (Linux's ftdi_sio makes it /dev/ttyUSB*): recognized; Icarus has no \
                           driver for it, and it has no CAN";

/// What a generic USB-serial chip is: a serial port, opened as an OBD adapter when named or picked.
const GENERIC_SERIAL: &str = "a serial port: icarus obd --adapter /dev/ttyUSB0";

/// How far Icarus has gone with a device (ICA-131).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Support {
    /// Driven: Icarus speaks its language (the ELM327 and STN commands) and uses it.
    Driven,
    /// Icarus has a driver for it, tried against a stand-in only, never with one in hand.
    Untested,
    /// Recognized by its USB IDs; Icarus has no driver for it.
    Recognized,
    /// No adapter at all: the simulated vehicle or a capture played back.
    StandIn,
}

impl Support {
    pub fn word(self) -> &'static str {
        match self {
            Support::Driven => "driven",
            Support::Untested => "untested",
            Support::Recognized => "recognized",
            Support::StandIn => "a stand-in",
        }
    }
}

/// The pins a device can drive besides the bus it talks on (ICA-131): a boot pin, or programming voltage on a pin, what
/// a bench recovery of a module needs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pins {
    /// None: it only talks on its buses (an ELM327 or STN adapter, a CAN interface).
    None,
    /// Not learned: SAE J2534 has a call for programming voltage, and Icarus's driver for the device makes none.
    NotLearned,
}

/// What a device can do for a job (ICA-131): the lines it has, the pins it drives, whether it is a J2534 device, wired,
/// measures the battery, can listen only, how Linux reaches it, and how far Icarus has gone with it. Advice for the
/// cables grid (`cables`, `icarus cables`, the window's device list), never a gate: no write path reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capability {
    pub name: &'static str,
    /// The CAN Icarus reaches through it (`link::Reach`: 11- and 29-bit IDs, Ford's medium-speed CAN on pins 3 and 11).
    pub reach: crate::link::Reach,
    /// The K-line (ISO 9141-2, ISO 14230-4) and SAE J1850 (PWM or VPW), as its maker or its data sheet lists them.
    pub k_line: bool,
    pub j1850: bool,
    pub pins: Pins,
    pub j2534: bool,
    /// A cable all the way, as `port::Target::wired` judges a port (a device on USB); never Bluetooth or Wi-Fi.
    pub wired: bool,
    /// How it is attached, in a word ("USB", "Bluetooth", "Wi-Fi").
    pub link: &'static str,
    /// It gives the battery's voltage at the OBD port (ATRV, J2534's READ_VBATT).
    pub voltage: bool,
    /// Icarus asks the vehicle through it; and can watch the bus through it without a request (listen only).
    pub talk: bool,
    pub listen_only: bool,
    /// How Linux reaches it.
    pub linux: &'static str,
    pub support: Support,
    /// Its lines are the ones a chip's data sheet lists, which a clone may not all have (an ELM327 adapter).
    pub clone_lines: bool,
}

impl Capability {
    /// The buses and lines it has, in words ("CAN (11- and 29-bit), MS-CAN, K-line, J1850"; "no CAN, K-line").
    pub fn lines(&self) -> String {
        let r = self.reach;
        let mut w = vec![match (r.can11, r.can29) {
            (true, true) => "CAN (11- and 29-bit)",
            (true, false) => "CAN (11-bit)",
            (false, true) => "CAN (29-bit)",
            (false, false) => "no CAN",
        }];
        for (has, name) in [
            (r.ms_can, "MS-CAN"),
            (self.k_line, "K-line"),
            (self.j1850, "J1850"),
        ] {
            if has {
                w.push(name);
            }
        }
        w.join(", ")
    }

    /// Every field in one line: the lines, the pins, J2534, wired, the voltage, listen-only, how Linux reaches it and
    /// how far Icarus has gone with it.
    pub fn summary(&self) -> String {
        [
            if self.clone_lines {
                format!("{} (a clone may lack some lines)", self.lines())
            } else {
                self.lines()
            },
            match self.pins {
                Pins::None => "no boot-pin or programming-voltage control".into(),
                Pins::NotLearned => "boot-pin and programming-voltage control not learned".into(),
            },
            if self.j2534 { "J2534" } else { "not J2534" }.into(),
            format!(
                "{} ({})",
                if self.wired { "wired" } else { "not wired" },
                self.link
            ),
            if self.voltage {
                "reads the battery's voltage"
            } else {
                "no voltage reading"
            }
            .into(),
            match (self.talk, self.listen_only) {
                (true, true) => "talks or listens only",
                (true, false) => "talks; Icarus does not watch the bus through it",
                (false, true) => "listens only",
                (false, false) => "Icarus neither talks nor listens through it",
            }
            .into(),
            format!("Linux: {}", self.linux),
            self.support.word().into(),
        ]
        .join("; ")
    }
}

/// Every CAN Icarus asks on: 11- and 29-bit IDs, the vehicle's own bus.
const CAN: crate::link::Reach = crate::link::Reach {
    can11: true,
    can29: true,
    ms_can: false,
    switch29: false,
};

/// No CAN at all.
const NO_CAN: crate::link::Reach = crate::link::Reach {
    can11: false,
    can29: false,
    ms_can: false,
    switch29: false,
};

/// An OBDLink MX+ (STN chip, Bluetooth): every legislated OBD-II protocol, Ford's MS-CAN and GM's single-wire CAN, as
/// OBDLink's product page lists them (the STN's MS-CAN switch is `elm::STN_UNVERIFIED`'s).
pub const OBDLINK_MX_PLUS: Capability = Capability {
    name: "OBDLink MX+",
    reach: crate::link::Reach {
        ms_can: true,
        switch29: false,
        ..CAN
    },
    k_line: true,
    j1850: true,
    pins: Pins::None,
    j2534: false,
    wired: false,
    link: "Bluetooth",
    voltage: true,
    talk: true,
    listen_only: true,
    linux: "Bluetooth RFCOMM (bt:ADDRESS, no rfcomm binding)",
    support: Support::Driven,
    clone_lines: false,
};

/// An OBDLink EX (STN chip, USB): HS-CAN, MS-CAN, ISO 9141-2, ISO 14230-4 and SAE J1850, as OBDLink's product page lists
/// them; no J2534 and no boot pin.
pub const OBDLINK_EX: Capability = Capability {
    name: "OBDLink EX",
    wired: true,
    link: "USB",
    linux: "serial (ftdi_sio, /dev/ttyUSB*; 0403:6015)",
    ..OBDLINK_MX_PLUS
};

/// An ELM327 adapter or clone on a USB-serial chip: every protocol the ELM327 data sheet lists (a clone may lack some),
/// no MS-CAN switch.
pub const ELM327_USB: Capability = Capability {
    name: "ELM327 adapter (USB)",
    reach: CAN,
    k_line: true,
    j1850: true,
    pins: Pins::None,
    j2534: false,
    wired: true,
    link: "USB",
    voltage: true,
    talk: true,
    listen_only: true,
    linux: "serial (ftdi_sio, cp210x, ch341 or pl2303: /dev/ttyUSB*)",
    support: Support::Driven,
    clone_lines: true,
};

/// An ELM327 adapter or clone over Bluetooth.
pub const ELM327_BLUETOOTH: Capability = Capability {
    name: "ELM327 adapter (Bluetooth)",
    wired: false,
    link: "Bluetooth",
    linux: "Bluetooth RFCOMM (bt:ADDRESS)",
    ..ELM327_USB
};

/// An ELM327 adapter or clone over Wi-Fi.
pub const ELM327_WIFI: Capability = Capability {
    name: "ELM327 adapter (Wi-Fi)",
    wired: false,
    link: "Wi-Fi",
    linux: "TCP (tcp:HOST:PORT)",
    ..ELM327_USB
};

/// A Tactrix OpenPort 2.0: a J2534 cable, as Icarus's driver uses it (ISO 15765 on 11-bit IDs, the battery at pin 16;
/// `openport.rs`); its J2534 channels include the K-line. Tried against a stand-in cable only.
pub const OPENPORT_20: Capability = Capability {
    name: "Tactrix OpenPort 2.0",
    reach: crate::link::Reach {
        can29: false,
        ..CAN
    },
    k_line: true,
    j1850: false,
    pins: Pins::NotLearned,
    j2534: true,
    wired: true,
    link: "USB",
    voltage: true,
    talk: true,
    listen_only: false,
    linux: "serial (cdc_acm, /dev/ttyACM*; 0403:cc4d): --adapter openport",
    support: Support::Untested,
    clone_lines: false,
};

/// A Tactrix OpenPort 1.3 (Mitsubishi, Subaru or Universal): a K-line cable with no CAN, recognized only.
pub const OPENPORT_13_CABLE: Capability = Capability {
    name: "Tactrix OpenPort 1.3",
    reach: NO_CAN,
    k_line: true,
    j1850: false,
    pins: Pins::None,
    j2534: false,
    wired: true,
    link: "USB",
    voltage: false,
    talk: false,
    listen_only: false,
    linux: "serial (ftdi_sio, /dev/ttyUSB*; 0403:cc48, cc49, cc4a), not opened as an adapter",
    support: Support::Recognized,
    clone_lines: false,
};

/// A Drewtech Mongoose Pro: a J2534 cable, as Icarus's driver uses it (raw CAN at 500 kbit/s, 11-bit only; no battery
/// reading; `mongoose.rs`). Tried against a stand-in cable only.
pub const MONGOOSE: Capability = Capability {
    name: "Drewtech Mongoose Pro",
    reach: crate::link::Reach {
        can29: false,
        ..CAN
    },
    voltage: false,
    linux: "serial (/dev/ttyACM*; its USB IDs not learned): --adapter mongoose:PORT",
    k_line: false,
    ..OPENPORT_20
};

/// What a device is attached by when Icarus cannot tell (`capability_of` with no judgment made): wired only where Linux
/// shows it on USB (`port::Target::wired`), which a PCI card, a vcan interface or a port not seen is not.
const NOT_SEEN: &str = "not seen on USB";

/// A Linux CAN interface (SocketCAN, `can0`): diagnostics through `canlink` and watching the bus. Tested on the simulated
/// bus only. Wired only where Linux shows the interface on USB: a PCI card or a vcan interface is not.
pub const SOCKETCAN: Capability = Capability {
    name: "CAN interface (SocketCAN)",
    reach: CAN,
    k_line: false,
    j1850: false,
    pins: Pins::None,
    j2534: false,
    wired: false,
    link: NOT_SEEN,
    voltage: false,
    talk: true,
    listen_only: true,
    linux: "SocketCAN (can:can0), on USB, PCI or virtual (vcan), as Linux has it",
    support: Support::Untested,
    clone_lines: false,
};

/// An SLCAN adapter (a CANable on slcan firmware, a Lawicel CANUSB): watching only, opened listen-only (`slcan.rs`).
pub const SLCAN: Capability = Capability {
    name: "SLCAN adapter",
    talk: false,
    linux: "serial (/dev/ttyACM*): --adapter slcan:PORT",
    ..SOCKETCAN
};

/// A vehicle over Ethernet (DoIP, ISO 13400-2: `doip:HOST`, ICA-191), through an Ethernet OBD cable: read-only, its
/// modules reached through the vehicle's gateway, so no CAN of Icarus's own. Tested on the simulated entity only.
pub const DOIP: Capability = Capability {
    name: "DoIP over Ethernet (read-only)",
    reach: crate::link::Reach {
        can11: false,
        can29: false,
        ms_can: false,
        switch29: false,
    },
    k_line: false,
    j1850: false,
    pins: Pins::None,
    j2534: false,
    wired: false,
    link: "Ethernet",
    voltage: false,
    talk: true,
    listen_only: false,
    linux: "TCP/IP (doip:HOST[:PORT][#TARGET]), an Ethernet OBD cable on a wired network port",
    support: Support::Untested,
    clone_lines: false,
};

/// The simulated vehicle (every `sim` form): no adapter and no vehicle.
pub const STAND_IN: Capability = Capability {
    name: "the simulated vehicle (a stand-in)",
    reach: crate::link::Reach {
        ms_can: true,
        switch29: false,
        ..CAN
    },
    k_line: true,
    j1850: true,
    pins: Pins::None,
    j2534: false,
    wired: true,
    link: "none",
    voltage: true,
    talk: true,
    listen_only: true,
    linux: "nothing to reach: --adapter sim",
    support: Support::StandIn,
    clone_lines: false,
};

/// A capture played back (`replay:FILE`): no adapter and no vehicle.
pub const REPLAY: Capability = Capability {
    name: "a capture played back (a stand-in)",
    linux: "nothing to reach: --adapter replay:FILE",
    ..STAND_IN
};

/// The devices the cables grid lists (`icarus cables`): the adapters and interfaces whose lines Icarus knows.
pub const ADAPTERS: [&Capability; 10] = [
    &OBDLINK_MX_PLUS,
    &OBDLINK_EX,
    &ELM327_USB,
    &ELM327_BLUETOOTH,
    &ELM327_WIFI,
    &OPENPORT_20,
    &OPENPORT_13_CABLE,
    &MONGOOSE,
    &SOCKETCAN,
    &SLCAN,
];

/// What the adapter `spec` (as `port::Target::parse` reads it) can do (ICA-131), by its kind and by what it calls itself
/// (`label`: a USB product string or a Bluetooth name, "OBDLink EX", "OBDLink MX+ 29999"). `wired` is the wired judgment
/// made of it (`Link::wired` for the adapter connected, a USB device seen at a serial port), None to keep its kind's.
/// None for an adapter that does not parse.
pub fn capability_of(spec: &str, label: Option<&str>, wired: Option<bool>) -> Option<Capability> {
    use crate::port::{J2534Device, Target};
    let named = |words: &str| label.is_some_and(|l| l.to_ascii_lowercase().contains(words));
    let mut c = match Target::parse(spec.trim()).ok()? {
        Target::Sim { .. }
        | Target::SimReplay(_)
        | Target::SimBench(_)
        | Target::J2534(J2534Device::Sim) => STAND_IN,
        Target::Replay(_) => REPLAY,
        Target::Bluetooth { .. } if named("obdlink mx") => OBDLINK_MX_PLUS,
        Target::Bluetooth { .. } | Target::Ble { .. } => ELM327_BLUETOOTH,
        Target::Tcp(_) => ELM327_WIFI,
        Target::Serial { .. } if named("obdlink ex") => OBDLINK_EX,
        Target::Serial { .. } => ELM327_USB,
        Target::J2534(J2534Device::OpenPort(_)) => OPENPORT_20,
        Target::J2534(J2534Device::Mongoose(_)) => MONGOOSE,
        Target::Can(_) => SOCKETCAN,
        Target::Slcan { .. } => SLCAN,
        Target::Doip(_) => DOIP,
    };
    if c.support != Support::StandIn {
        if let Some(w) = wired {
            c.wired = w;
            if w && c.link == NOT_SEEN {
                c.link = "USB";
            } else if !w && c.link == "USB" {
                c.link = NOT_SEEN;
            }
        }
    }
    Some(c)
}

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
        (0x0403, 0xd018 | 0xd019 | 0xcc4d | 0xcc48 | 0xcc49 | 0xcc4a) => true,
        (0x0403, 0x6015) => product_name.starts_with("OBDLink"),
        _ => false,
    }
}

/// What a serial port's owner group gives: on Arch and Labyrinth OS, the uucp group owns /dev/ttyUSB* and /dev/ttyACM*.
pub const UUCP: &str = "join the uucp group (sudo usermod -aG uucp $USER), then log in again";

/// Words that name an OBD adapter, as an adapter names itself over Bluetooth or in its USB product string: matched as
/// whole words of the name (letters and digits), so "obd" finds "OBD-II" and "OBDLink" finds "OBDLink MX+", and no word
/// is found inside another ("icar" is not in "Ricardo"). A word written with a hyphen in it counts as one word too, so
/// "V-LINK" is "vlink" (Vgate's own pages give its adapters' Bluetooth names, "vLinker MC" and "Android-Vlink").
const OBD_WORDS: [&str; 14] = [
    "obd", "obd2", "obdii", "obdlink", "elm327", "vlinker", "vlink", "veepeak", "vgate", "bafx",
    "carista", "konnwei", "icar", "stn1110",
];

/// The words of `name` in lower case: split at anything but letters and digits, and again split only at what is neither
/// those nor a hyphen, the hyphens taken out ("V-LINK OBD-II" gives v, link, obd, ii, vlink, obdii).
fn name_words(name: &str) -> Vec<String> {
    let lower = name.to_ascii_lowercase();
    let parts = |keep_hyphens: bool| -> Vec<String> {
        lower
            .split(|c: char| !(c.is_ascii_alphanumeric() || keep_hyphens && c == '-'))
            .map(|w| w.replace('-', ""))
            .filter(|w| !w.is_empty())
            .collect()
    };
    let mut words = parts(false);
    words.extend(parts(true));
    words
}

/// Whether `name` names an OBD adapter (`OBD_WORDS`, as whole words).
pub fn obd_name(name: &str) -> bool {
    name_words(name)
        .iter()
        .any(|w| OBD_WORDS.contains(&w.as_str()))
}

/// Whether a Bluetooth name is one an adapter gives only over Bluetooth Low Energy, which Icarus does not speak (it
/// reaches a Bluetooth adapter over RFCOMM, classic Bluetooth's serial port): the word "ios", and two of Vgate's names
/// by themselves. Vgate's own pages give its adapters' names for iPhones ("IOS -Vlink", "vLinker MC-IOS", "vLinker
/// BM-IOS") beside the names to pair on Android ("Android-Vlink", "vLinker MC", "vLinker MC-Android", "vLinker BM"),
/// and say not to pair "vLinker MC+" or "vLinker BM+" on Android: those two are taken by their whole names (a trailing
/// "+" alone says nothing: "OBDLink MX+" is a classic adapter's name).
pub fn low_energy_name(name: &str) -> bool {
    let n = name.trim();
    n.eq_ignore_ascii_case("vLinker MC+")
        || n.eq_ignore_ascii_case("vLinker BM+")
        || n.to_ascii_lowercase()
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|w| w == "ios")
}

/// The adapters made to work with their makers' own apps alone, which Icarus cannot use, in words.
pub const MAKER_LOCKED: &str =
    "ThinkDiag/ThinkCar, BlueDriver and Launch's (X431, EasyDiag, golo, DBScar)";

/// What a paired Bluetooth device is when its name is a maker-locked adapter's, by a name its maker gives it; None for
/// any other name. Only a name the maker's own documents give is known: Launch's X431 iDiag manual (on Launch's
/// x431.com) gives a DBScar's Bluetooth name as its serial number, 96529 and seven more digits for the iPhone dongle,
/// 96579 and seven more for the Android one. The others in `MAKER_LOCKED` have no name of their makers' that Icarus
/// could check, so they are named in words only.
pub fn maker_locked(name: &str) -> Option<&'static str> {
    let n = name.trim();
    (n.len() == 12
        && n.bytes().all(|b| b.is_ascii_digit())
        && (n.starts_with("96529") || n.starts_with("96579")))
    .then_some(
        "a Launch DBScar (X431 iDiag) dongle, made for Launch's own app: maker-locked, so Icarus cannot use it",
    )
}

/// The devices `bluetoothctl devices Paired` lists ("Device AA:BB:CC:DD:EE:FF OBDLink MX+"): (address, name), in the
/// order listed; a line without an address is left out.
pub fn paired_in_listing(listing: &str) -> Vec<(String, String)> {
    listing
        .lines()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            (w.next()? == "Device").then_some(())?;
            let mac = w.next()?;
            let ok = mac.len() == 17
                && mac
                    .split(':')
                    .all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_hexdigit()));
            ok.then(|| (mac.to_ascii_uppercase(), w.collect::<Vec<_>>().join(" ")))
        })
        .collect()
}

/// The paired Bluetooth devices, read through `tree` (`bluetoothctl devices Paired`, a listing only); none when
/// bluetoothctl is not there or does not answer.
pub fn paired_in(tree: &dyn SystemTree) -> Vec<(String, String)> {
    tree.which("bluetoothctl")
        .and_then(|_| tree.output("bluetoothctl", &["devices", "Paired"]))
        .map(|t| paired_in_listing(&t))
        .unwrap_or_default()
}

/// `error`, a connection to the Bluetooth adapter at `addr` that failed, with what the adapter is when its name in
/// `paired` (`paired_in`, read once by the caller) is a maker-locked adapter's (`maker_locked`).
pub fn with_locked_note(paired: &[(String, String)], addr: [u8; 6], error: String) -> String {
    let mac = addr
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":");
    match paired
        .iter()
        .find(|(a, _)| *a == mac)
        .and_then(|(_, name)| maker_locked(name).map(|note| (name, note)))
    {
        Some((name, note)) => format!("{error}. {name} is {note}"),
        None => error,
    }
}

/// Whether the serial port `path` may be opened as an ELM327 adapter, read through `tree` (the USB devices at
/// `usb_root`): not when the device on it is a serial cable `KNOWN` gives no adapter speed (the OpenPort 1.3, which
/// Icarus has no driver for, or an OpenPort 2.0 named as a plain port), since opening one as an adapter sends ATZ at
/// several speeds onto it, and so onto a K-line. The refusal says what the device is. Any other port, one Icarus cannot
/// place on USB included, may be.
pub fn driverless_port_in(
    tree: &dyn SystemTree,
    usb_root: &Path,
    path: &str,
) -> Result<(), String> {
    let Some(tty) = tree
        .resolve(Path::new(path))
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
    else {
        return Ok(());
    };
    match scan_in(tree, usb_root)
        .into_iter()
        .find(|f| f.ports.contains(&tty))
    {
        Some(f) if f.known.access == Access::Serial && f.known.speed.is_none() => Err(format!(
            "{path} is {} {}: {}; Icarus does not open it as an OBD adapter",
            f.known.maker, f.known.name, f.known.note
        )),
        _ => Ok(()),
    }
}

/// What `icarus devices` says, read through `tree` (the USB devices at `usb_root`, and the paired Bluetooth devices):
/// each recognized device plugged in with what it is, whether this user may open it and what to do if not; each paired
/// Bluetooth device that names an OBD adapter or is a maker-locked one; and which adapters are maker-locked.
pub fn listing_in(tree: &dyn SystemTree, usb_root: &Path) -> String {
    let mut out = Vec::new();
    let found = scan_in(tree, usb_root);
    if found.is_empty() {
        out.push("No tuner or vehicle interface Icarus knows is plugged in on USB.".to_string());
        out.push(format!(
            "Known: {}.",
            KNOWN
                .iter()
                .filter(|k| k.product.is_some())
                .map(|k| format!("{} {}", k.maker, k.name))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    for f in &found {
        out.push(format!(
            "{} {}  ({:04x}:{:04x}{})",
            f.known.maker,
            f.known.name,
            f.vendor,
            f.product,
            if f.label.is_empty() {
                String::new()
            } else {
                format!(", says \"{}\"", f.label)
            }
        ));
        out.push(format!("    {}", f.status(|p| tree.may_open(p))));
        out.push(format!("    {}", f.known.note));
        match f.capability() {
            Some(c) => out.push(format!(
                "    as {}: {} (which jobs it is capable of: icarus cables)",
                c.name,
                c.summary()
            )),
            None if f.known.speed.is_some() => out.push(
                "    if it is an ELM327 cable, icarus cables says what one can do; its USB product string names no OBD \
                 adapter, so nothing is claimed for it"
                    .into(),
            ),
            None => {}
        }
    }
    for (addr, name) in paired_in(tree) {
        let note = match maker_locked(&name) {
            Some(note) => note.to_string(),
            None if !obd_name(&name) => continue,
            None if low_energy_name(&name) => {
                "its maker's name for iPhones (Bluetooth Low Energy), which Icarus does not speak: pair the \
                 adapter's other name"
                    .to_string()
            }
            None => format!("an OBD adapter by its name: icarus obd --adapter bt:{addr}"),
        };
        out.push(format!("{name} ({addr}, paired over Bluetooth)"));
        out.push(format!("    {note}"));
    }
    out.push(format!(
        "Maker-locked adapters, made for their makers' own apps, which Icarus cannot use: {MAKER_LOCKED}."
    ));
    out.join("\n") + "\n"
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
/// open fails, opening nothing); one with a device Icarus does not recognize as an OBD adapter's is not. A Linux CAN
/// interface never is (ICA-67). Anything else that is not a serial port (Bluetooth, Wi-Fi, a stand-in) is let through.
pub fn may_open_by_itself_in(
    tree: &dyn SystemTree,
    usb_root: &Path,
    spec: &str,
) -> Result<(), String> {
    let spec = spec.trim();
    // a Linux CAN interface (ICA-67): never by itself. Its name says nothing of what is on it (a vcan bridged to another
    // bus, an slcan interface over Bluetooth), and nothing on it names itself an OBD adapter
    if matches!(
        crate::port::Target::parse(spec),
        Ok(crate::port::Target::Can(_))
    ) {
        return Err(format!(
            "{spec} is a CAN interface: Icarus opens one only when picked or named"
        ));
    }
    // Windows (ICA-164): its port list does not give the name the device on a port gives itself, and a COM number can be
    // another device's after a replug, so none is opened by itself
    if tree.com_ports().is_some() {
        let port = ["openport:", "mongoose:", "slcan:"]
            .iter()
            .find_map(|p| spec.strip_prefix(p))
            .unwrap_or(spec);
        let port = port.split(['@', '#']).next().unwrap_or(port);
        if crate::port::com_port(port).is_some() {
            return Err(format!(
                "{port} may be another device since it was last used: Icarus opens a COM port only when picked or named"
            ));
        }
    }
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

/// Why the serial port `path` is not opened as an SLCAN adapter (ICA-241), reading `/sys/bus/usb/devices` and the port's
/// links: the device on it is one Icarus recognizes as an ELM327/STN adapter or a J2534 cable, and writing an SLCAN
/// channel setup (`C`, `S6`, `L`) to those would be talking to a different kind of device in its own language. None for
/// anything else (a CANable, a bare chip, a port with nothing at it: the open fails by itself).
pub fn slcan_refusal(path: &str) -> Option<String> {
    slcan_refusal_in(
        &crate::systree::ThisSystem,
        Path::new("/sys/bus/usb/devices"),
        path,
    )
}

/// `slcan_refusal` through `tree`, the USB devices at `usb_root`.
pub fn slcan_refusal_in(tree: &dyn SystemTree, usb_root: &Path, path: &str) -> Option<String> {
    let real = tree.resolve(Path::new(path))?;
    let tty = real.file_name()?.to_string_lossy().into_owned();
    let found = scan_in(tree, usb_root)
        .into_iter()
        .find(|f| f.ports.contains(&tty))?;
    let cap = found.capability()?;
    // (what the device says it is first: the chip's name alone says little)
    let what = if found.product_name.is_empty() {
        format!("{} {}", found.known.maker, found.known.name)
    } else {
        found.product_name.clone()
    };
    let kind = if cap.j2534 {
        format!("a J2534 cable ({})", cap.name)
    } else {
        format!("an OBD adapter ({})", cap.name)
    };
    Some(format!(
        "{what}, {kind}, is not an SLCAN adapter: Icarus does not send an SLCAN setup to it (it would be \
         talking to it in a language it does not speak). Connect to it as an adapter instead"
    ))
}

impl Found {
    /// Whether its USB product string names an OBD adapter (`obd_name`): "OBDLink EX" does; a bare "CP2102 USB to UART
    /// Bridge Controller" or "FT232R USB UART" does not. The manufacturer string does not count (OBDLink's cables say
    /// "ScanTool.net LLC").
    pub fn names_obd_adapter(&self) -> bool {
        obd_name(&self.product_name)
    }

    /// What it can do (ICA-131): its kind's (`Known::capability`); on an OBD adapter's USB-serial chip, only when its
    /// product string names an OBD adapter (`names_obd_adapter`), an OBDLink EX's when it names one, else an ELM327
    /// cable's. A bare chip (a CP210x in a VF Tuner WiFlash, an FT232R on a microcontroller board) gets none.
    pub fn capability(&self) -> Option<&'static Capability> {
        if self.known.speed.is_none() {
            return self.known.capability;
        }
        if !self.names_obd_adapter() {
            return None;
        }
        Some(if self.product_name.starts_with("OBDLink EX") {
            &OBDLINK_EX
        } else {
            &ELM327_USB
        })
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

/// The link type of a CAN interface in sysfs (`class/net/NAME/type`: the kernel's ARPHRD_CAN).
const CAN_TYPE: &str = "280";

/// A Linux CAN interface seen in sysfs (ICA-67): a CANable on gs_usb, a vcan, an slcan interface.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CanInterface {
    pub name: String,
    /// It is up (`flags` has IFF_UP): a down one must be brought up at the vehicle's bit rate first.
    pub up: bool,
    /// It has a device behind it (`device` in its folder): a vcan or an slcan interface has none.
    pub device: bool,
}

impl CanInterface {
    /// The adapter as written: `can:can0`.
    pub fn spec(&self) -> String {
        format!("can:{}", self.name)
    }

    /// In words, for the window's adapter list.
    pub fn label(&self) -> String {
        let mut notes = vec!["SocketCAN"];
        if !self.device {
            notes.push("no device behind it: vcan or slcan");
        }
        if !self.up {
            notes.push("down");
        }
        format!("CAN interface {} ({})", self.name, notes.join(", "))
    }
}

/// The CAN interfaces under `/sys/class/net` now.
pub fn can_interfaces() -> Vec<CanInterface> {
    can_interfaces_in(&crate::systree::ThisSystem, Path::new("/sys/class/net"))
}

/// `can_interfaces`, reading through `tree` the interfaces at `net` (`/sys/class/net`): those whose `type` is 280 (CAN),
/// by name. Reads only; nothing is opened.
pub fn can_interfaces_in(tree: &dyn SystemTree, net: &Path) -> Vec<CanInterface> {
    let mut out = Vec::new();
    for name in tree.list(net).unwrap_or_default() {
        let dir = net.join(&name);
        if tree.read(&dir.join("type")).as_deref().map(str::trim) != Some(CAN_TYPE) {
            continue;
        }
        let flags = tree
            .read(&dir.join("flags"))
            .and_then(|f| u32::from_str_radix(f.trim().trim_start_matches("0x"), 16).ok())
            .unwrap_or(0);
        out.push(CanInterface {
            up: flags & 1 != 0,
            device: tree.exists(&dir.join("device")),
            name,
        });
    }
    out
}

/// Whether this user may read and write `p` (access(2): permissions and ACLs, such as udev's uaccess). Opens nothing.
/// Not asked on Windows, where no device is found by a path.
#[cfg(not(unix))]
pub fn can_open(_: &Path) -> bool {
    false
}

/// Whether this user may read and write `p` (access(2): permissions and ACLs, such as udev's uaccess). Opens nothing.
#[cfg(unix)]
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

    /// ICA-130: each OpenPort 1.3 ID (the kernel's ftdi_sio table) is a Tactrix OpenPort 1.3 of its kind, a serial port
    /// recognized only (no driver: never opened as an ELM327 adapter) with no CAN; the CH340/CH341 and PL2303 IDs (the
    /// ch341 and pl2303 drivers' tables) are generic USB-serial chips an OBD cable can be on, with the --adapter hint, and
    /// a port of theirs that cannot be opened gets the uucp group, not the udev rule.
    #[cfg(unix)]
    #[test]
    fn more_cables_are_known_by_the_kernels_ids() {
        for (product, kind) in [
            (0xcc48, "Mitsubishi"),
            (0xcc49, "Subaru"),
            (0xcc4a, "Universal"),
        ] {
            let k = identify(0x0403, product).unwrap();
            assert_eq!(
                format!("{} {}", k.maker, k.name),
                format!("Tactrix OpenPort 1.3 ({kind})")
            );
            assert_eq!(k.access, Access::Serial);
            assert_eq!(
                k.speed, None,
                "recognized only: not opened as an OBD adapter"
            );
            assert!(
                k.note.contains("Icarus has no driver for it") && k.note.contains("no CAN"),
                "{}",
                k.note
            );
            assert!(udev_rule_covers(0x0403, product, ""));
        }
        let uucp = "is there but not yours to open: join the uucp group (sudo usermod -aG uucp $USER), then log in again";
        for (vendor, product) in [
            (0x1a86, 0x7523),
            (0x1a86, 0x5523),
            (0x067b, 0x2303),
            (0x067b, 0x23a3),
        ] {
            let k = identify(vendor, product).unwrap();
            assert_eq!((k.access, k.speed), (Access::Serial, Some(38400)));
            assert!(k.note.contains("icarus obd --adapter /dev/ttyUSB0"));
            assert!(!udev_rule_covers(vendor, product, "USB Serial"));
            let f = Found {
                known: k,
                vendor,
                product,
                label: String::new(),
                product_name: "USB Serial".into(),
                node: PathBuf::from("/dev/bus/usb/001/002"),
                ports: vec!["ttyUSB0".into()],
            };
            let said = f.status(|_| false);
            assert!(
                said == format!("/dev/ttyUSB0 {uucp}") && !said.contains("udev"),
                "{said}"
            );
            // a bare chip names no adapter: listed, opened only when picked
            assert!(!f.names_obd_adapter());
            assert_eq!(f.adapter().as_deref(), Some("/dev/ttyUSB0@38400"));
        }
    }

    /// A made-up computer (`systree::MadeUp`): an OpenPort 1.3 and a CH340 cable on USB and three paired Bluetooth
    /// devices (made-up addresses).
    fn desk() -> crate::systree::MadeUp {
        let mut t = crate::systree::MadeUp::new();
        let usb = "/sys/bus/usb/devices";
        for (dev, vendor, product, maker, name, port) in [
            (
                "1-1",
                "0403",
                "cc4a",
                "Tactrix Inc.",
                "OpenPort 1.3U",
                "ttyUSB0",
            ),
            ("1-2", "1a86", "7523", "", "USB Serial", "ttyUSB1"),
        ] {
            for (f, v) in [
                ("idVendor", vendor),
                ("idProduct", product),
                ("manufacturer", maker),
                ("product", name),
                ("busnum", "1"),
                ("devnum", "4"),
            ] {
                t.file(&format!("{usb}/{dev}/{f}"), &format!("{v}\n"));
            }
            t.dir(&format!("{usb}/{dev}:1.0/{port}"));
        }
        t.program("bluetoothctl").answer(
            "bluetoothctl",
            &["devices", "Paired"],
            "Device AA:BB:CC:DD:EE:01 OBDLink MX+ 00000\nDevice AA:BB:CC:DD:EE:02 965790000000\n\
             Device AA:BB:CC:DD:EE:03 Pixel Buds\nDevice AA:BB:CC:DD:EE:04 IOS-Vlink\n",
        );
        t
    }

    /// ICA-130 review: a port named by hand (`--adapter /dev/ttyUSB0`, or through a by-id link) whose device is the
    /// OpenPort 1.3 is refused before it is opened as an adapter, with what it is; the CH340 cable's port, a port with
    /// nothing at it and a path that leads nowhere may be opened.
    #[test]
    fn a_cable_icarus_has_no_driver_for_is_not_opened_as_an_adapter() {
        let mut tree = desk();
        tree.file("/dev/ttyUSB0", "")
            .file("/dev/ttyUSB1", "")
            .file("/dev/ttyUSB5", "")
            .link(
                "/dev/serial/by-id/usb-Tactrix_Inc._OpenPort_1.3U-if00-port0",
                "../../ttyUSB0",
            );
        let usb = Path::new("/sys/bus/usb/devices");
        for path in [
            "/dev/ttyUSB0",
            "/dev/serial/by-id/usb-Tactrix_Inc._OpenPort_1.3U-if00-port0",
        ] {
            let why = driverless_port_in(&tree, usb, path).unwrap_err();
            assert!(
                why.starts_with(&format!(
                    "{path} is Tactrix OpenPort 1.3 (Universal): a K-line serial cable"
                )) && why.ends_with("Icarus does not open it as an OBD adapter"),
                "{why}"
            );
        }
        for path in ["/dev/ttyUSB1", "/dev/ttyUSB5", "/dev/ttyUSB9"] {
            assert!(driverless_port_in(&tree, usb, path).is_ok(), "{path}");
        }
        assert!(tree.writes().is_empty());
    }

    /// ICA-130: `icarus devices` lists the OpenPort 1.3 with its /dev/ttyUSB port, the CH340 cable with the uucp group's
    /// advice, a paired OBD adapter by its address, a DBScar's serial-number name as maker-locked, an iPhone-only name
    /// as one Icarus does not speak, and the maker-locked adapters in words; a headset is not listed.
    #[cfg(unix)]
    #[test]
    fn devices_lists_the_cables_ports_and_the_maker_locked_adapters() {
        let tree = desk();
        let t = listing_in(&tree, Path::new("/sys/bus/usb/devices"));
        for want in [
            "Tactrix OpenPort 1.3 (Universal)  (0403:cc4a, says \"Tactrix Inc. OpenPort 1.3U\")",
            "    /dev/ttyUSB0 is there but not yours to open: install the icarus-git package (its udev rule)",
            "    a K-line serial cable (Linux's ftdi_sio makes it /dev/ttyUSB*): recognized; Icarus has no driver for it, \
             and it has no CAN",
            "WCH CH340/CH341 USB-serial (many ELM327 cables)  (1a86:7523, says \"USB Serial\")",
            "    /dev/ttyUSB1 is there but not yours to open: join the uucp group",
            "    a serial port: icarus obd --adapter /dev/ttyUSB0",
            "OBDLink MX+ 00000 (AA:BB:CC:DD:EE:01, paired over Bluetooth)\n    an OBD adapter by its name: icarus obd \
             --adapter bt:AA:BB:CC:DD:EE:01",
            "965790000000 (AA:BB:CC:DD:EE:02, paired over Bluetooth)\n    a Launch DBScar (X431 iDiag) dongle, made \
             for Launch's own app: maker-locked, so Icarus cannot use it",
            "IOS-Vlink (AA:BB:CC:DD:EE:04, paired over Bluetooth)\n    its maker's name for iPhones",
            "Maker-locked adapters, made for their makers' own apps, which Icarus cannot use: ThinkDiag/ThinkCar, \
             BlueDriver and Launch's (X431, EasyDiag, golo, DBScar).",
        ] {
            assert!(t.contains(want), "missing {want:?} in\n{t}");
        }
        assert!(!t.contains("Pixel Buds"), "{t}");
        assert!(tree.writes().is_empty());
        // ICA-131: each device whose lines Icarus knows says what it can do; a bare USB-serial chip (the CH340 saying
        // "USB Serial") is claimed to be nothing
        for want in [
            "    as Tactrix OpenPort 1.3: no CAN, K-line; ",
            "; recognized (which jobs it is capable of: icarus cables)",
            "    if it is an ELM327 cable, icarus cables says what one can do; its USB product string names no OBD \
             adapter, so nothing is claimed for it",
        ] {
            assert!(t.contains(want), "missing {want:?} in\n{t}");
        }
        assert!(!t.contains("as ELM327 adapter (USB)"), "{t}");
    }

    /// ICA-131: a device's capability record by its kind and what it calls itself, the wired judgment made of it taking
    /// the place of its kind's; an OBDLink EX on its FTDI chip by its product string; a tuner whose lines are not learned
    /// has none.
    #[test]
    fn a_device_is_known_by_what_it_can_do() {
        let cap = |spec: &str, label: Option<&str>, wired: Option<bool>| {
            capability_of(spec, label, wired).unwrap()
        };
        assert_eq!(
            cap("bt:AA:BB:CC:DD:EE:01", Some("OBDLink MX+ 00000"), None),
            OBDLINK_MX_PLUS
        );
        assert_eq!(
            cap("bt:AA:BB:CC:DD:EE:01", Some("OBDII"), None),
            ELM327_BLUETOOTH
        );
        assert_eq!(
            cap("/dev/ttyUSB0@115200", Some("OBDLink EX"), Some(true)),
            OBDLINK_EX
        );
        let off_usb = cap("/dev/ttyUSB0", None, Some(false));
        assert_eq!(off_usb.name, ELM327_USB.name);
        assert!(
            !off_usb.wired && off_usb.link == "not seen on USB",
            "{off_usb:?}"
        );
        assert_eq!(cap("tcp:192.0.2.10:35000", None, None), ELM327_WIFI);
        assert_eq!(cap("openport", None, None), OPENPORT_20);
        assert_eq!(cap("mongoose:/dev/ttyACM0", None, None), MONGOOSE);
        // a CAN interface is wired only where Linux shows it on USB: a PCI card or vcan is not
        let can = cap("can0", None, None);
        assert_eq!(can, SOCKETCAN);
        assert!(
            !can.wired && can.summary().contains("not wired (not seen on USB)"),
            "{can:?}"
        );
        let usb_can = cap("can0", None, Some(true));
        assert!(usb_can.wired && usb_can.link == "USB", "{usb_can:?}");
        assert_eq!(cap("replay:/nonexistent/capture.txt", None, None), REPLAY);
        assert!(!REPLAY.name.contains("simulated"));
        assert_eq!(cap("slcan:/dev/ttyACM0", None, None), SLCAN);
        // a stand-in stays one, whatever is said of its link
        for s in ["sim", "sim:j2534", "sim:bench"] {
            assert_eq!(cap(s, None, Some(false)), STAND_IN, "{s}");
        }
        assert!(capability_of("bt:nonsense", None, None).is_none());
        // by the USB IDs: the OBDLink EX by its product string on FTDI's chip, a tuner with no record
        let ex = |product: &str| Found {
            known: identify(0x0403, 0x6015).unwrap(),
            vendor: 0x0403,
            product: 0x6015,
            label: String::new(),
            product_name: product.into(),
            node: PathBuf::new(),
            ports: vec![],
        };
        assert_eq!(ex("OBDLink EX").capability(), Some(&OBDLINK_EX));
        assert_eq!(ex("OBDLink SX").capability(), Some(&ELM327_USB));
        // a bare chip names no adapter: nothing is claimed for it
        assert_eq!(ex("FT231X USB UART").capability(), None);
        assert!(ELM327_USB
            .summary()
            .contains("(a clone may lack some lines)"));
        assert!(ELM327_BLUETOOTH
            .summary()
            .contains("(a clone may lack some lines)"));
        assert!(!OBDLINK_EX.summary().contains("clone"));
        assert!(identify(0x5059, 0x4040).unwrap().capability.is_none());
        assert_eq!(
            identify(0x0403, 0xcc4d).unwrap().capability,
            Some(&OPENPORT_20)
        );
    }

    /// ICA-130: a Bluetooth connection that fails says so of a maker-locked adapter by its paired name, and adds nothing
    /// for another adapter or an address not paired.
    #[test]
    fn a_failed_connection_to_a_maker_locked_adapter_says_it_is_one() {
        let tree = desk();
        let paired = paired_in(&tree);
        let said = with_locked_note(
            &paired,
            [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0x02],
            "no answer".into(),
        );
        assert_eq!(
            said,
            "no answer. 965790000000 is a Launch DBScar (X431 iDiag) dongle, made for Launch's own app: maker-locked, \
             so Icarus cannot use it"
        );
        for last in [0x01, 0x09] {
            assert_eq!(
                with_locked_note(
                    &paired,
                    [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, last],
                    "no answer".into()
                ),
                "no answer"
            );
        }
        assert!(maker_locked("965290000000").is_some());
        for not in [
            "96579000000",
            "9657900000000",
            "123456789012",
            "ThinkDiag",
            "",
        ] {
            assert!(maker_locked(not).is_none(), "{not}");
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

    #[cfg(unix)]
    #[test]
    fn a_scan_finds_tuners_and_their_ports() {
        let root = crate::TestDir::new("usb");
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
    }

    /// ICA-233's second review: by itself, a port is opened only while the device on it names itself an OBD adapter in
    /// its USB product string (the OBDLink EX's manufacturer string is "ScanTool.net LLC": the product decides), also
    /// through a `/dev/serial/by-id/...` link; a bare chip or an unknown device at the remembered port is not; a port
    /// with nothing at it, Bluetooth and a stand-in are let through. A made-up sysfs tree and /dev in the temporary
    /// folder.
    #[cfg(unix)]
    #[test]
    fn only_an_obd_adapter_is_opened_by_itself() {
        let root = crate::TestDir::new("usb-gate");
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
    }

    /// ICA-241: the Bus page's SLCAN watch refuses a serial port whose device is an ELM327/STN adapter or a J2534 cable
    /// (it would be sent SLCAN's channel setup), and lets a device that is neither, and a port with nothing at it, through.
    #[test]
    fn an_slcan_watch_refuses_an_obd_adapter_or_a_j2534_cable() {
        let mut t = crate::systree::MadeUp::new();
        let usb = "/sys/bus/usb/devices";
        for (dev, vendor, product, maker, name, port) in [
            (
                "1-1",
                "0403",
                "6015",
                "ScanTool.net LLC",
                "OBDLink EX",
                "ttyUSB0",
            ),
            (
                "1-2",
                "0403",
                "cc4d",
                "Tactrix Inc.",
                "OpenPort 2.0",
                "ttyUSB1",
            ),
            (
                "1-3",
                "10c4",
                "ea60",
                "Silicon Labs",
                "CP2102 USB to UART Bridge Controller",
                "ttyUSB2",
            ),
        ] {
            for (f, v) in [
                ("idVendor", vendor),
                ("idProduct", product),
                ("manufacturer", maker),
                ("product", name),
                ("busnum", "1"),
                ("devnum", "4"),
            ] {
                t.file(&format!("{usb}/{dev}/{f}"), &format!("{v}\n"));
            }
            t.dir(&format!("{usb}/{dev}:1.0/{port}"));
            t.file(&format!("/dev/{port}"), "");
        }
        let root = Path::new(usb);
        let elm = slcan_refusal_in(&t, root, "/dev/ttyUSB0").unwrap();
        assert!(
            elm.contains("OBDLink EX") && elm.contains("an OBD adapter ("),
            "{elm}"
        );
        let j = slcan_refusal_in(&t, root, "/dev/ttyUSB1").unwrap();
        assert!(j.contains("J2534"), "{j}");
        assert_eq!(
            slcan_refusal_in(&t, root, "/dev/ttyUSB2"),
            None,
            "a bare chip"
        );
        assert_eq!(
            slcan_refusal_in(&t, root, "/dev/ttyUSB9"),
            None,
            "nothing there"
        );
    }

    /// ICA-67: a Linux CAN interface is never opened by itself, however it is written: only when picked or named.
    #[test]
    fn a_can_interface_is_never_opened_by_itself() {
        let tree = crate::systree::MadeUp::new();
        for spec in ["can:can0", "can0", "vcan0", "can:vcan1", " can:can0 "] {
            let why =
                may_open_by_itself_in(&tree, Path::new("/sys/bus/usb/devices"), spec).unwrap_err();
            assert!(why.contains("opens one only when picked or named"), "{why}");
        }
    }

    /// ICA-67: the CAN interfaces are those whose link type is 280 in /sys/class/net (a made-up one here), with
    /// whether each is up and has a device behind it; an Ethernet or loopback interface is not one.
    #[test]
    fn can_interfaces_are_found_by_their_link_type() {
        let mut tree = crate::systree::MadeUp::new();
        let net = "/sys/class/net";
        tree.file(&format!("{net}/can0/type"), "280\n")
            .file(&format!("{net}/can0/flags"), "0x40081\n")
            .dir(&format!("{net}/can0/device"))
            .file(&format!("{net}/vcan0/type"), "280\n")
            .file(&format!("{net}/vcan0/flags"), "0x80\n")
            .file(&format!("{net}/eth0/type"), "1\n")
            .file(&format!("{net}/eth0/flags"), "0x1003\n")
            .file(&format!("{net}/lo/type"), "772\n");
        let found = can_interfaces_in(&tree, Path::new(net));
        assert_eq!(
            found,
            vec![
                CanInterface {
                    name: "can0".into(),
                    up: true,
                    device: true
                },
                CanInterface {
                    name: "vcan0".into(),
                    up: false,
                    device: false
                },
            ]
        );
        assert_eq!(found[0].spec(), "can:can0");
        assert_eq!(found[0].label(), "CAN interface can0 (SocketCAN)");
        assert_eq!(
            found[1].label(),
            "CAN interface vcan0 (SocketCAN, no device behind it: vcan or slcan, down)"
        );
        assert!(can_interfaces_in(&tree, Path::new("/sys/class/none")).is_empty());
    }

    /// ICA-203: a serial cable that cannot be opened gets the udev rule's advice only when the rule covers it (an OBDLink
    /// EX, a CP210x), and the uucp group's otherwise (an FT232R cable, a 0403:6015 that is not OBDLink's).
    #[cfg(unix)]
    #[test]
    fn a_cable_the_rule_does_not_cover_gets_the_uucp_group() {
        let root = crate::TestDir::new("usb-uucp");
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

    /// ICA-164: on Windows no COM port is opened by itself, whatever driver it is written for; the rest are as elsewhere.
    #[test]
    fn a_com_port_waits_to_be_picked() {
        let mut windows = crate::systree::MadeUp::new();
        windows.set_com_ports(Ok(vec![]));
        let may = |spec: &str| may_open_by_itself_in(&windows, Path::new("/none"), spec);
        for spec in [
            "COM3",
            "com3@115200",
            " COM12 ",
            "slcan:COM4#500000",
            "openport:COM5",
            "mongoose:COM6",
        ] {
            assert!(may(spec).is_err(), "{spec}");
        }
        for spec in ["sim", "tcp:192.168.0.10:35000", "bt:00:04:3E:12:34:56"] {
            assert!(may(spec).is_ok(), "{spec}");
        }
    }
}
