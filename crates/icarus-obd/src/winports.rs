//! Windows' serial ports (ICA-165): which `COM` ports there are and what is on each, as Windows' own device list has them
//! (SetupAPI, the class "Ports"). Read only: no port is opened. What Windows says of a port is taken apart by functions
//! that run, and are tested, on every system.

use crate::devices::{identify, Known};

/// What a port is on, by where Windows put it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum On {
    Usb,
    Bluetooth,
    /// Built in, virtual or not told.
    Other,
}

/// A serial port as Windows lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComPort {
    /// 3 for `COM3`.
    pub number: u16,
    /// Windows' name for it, without the port: "USB Serial Port".
    pub name: String,
    pub on: On,
    /// The USB vendor and product of what it is on.
    pub ids: Option<(u16, u16)>,
}

impl ComPort {
    /// The port of a device Windows calls `friendly` ("USB Serial Port (COM3)") with the hardware ID `hardware`
    /// (`FTDIBUS\COMPORT&VID_0403&PID_6015`, `USB\VID_1A86&PID_7523&REV_0264`, `BTHENUM\{0000...}_LOCALMFG&0000`); None for
    /// one that is no COM port (a printer's `LPT1`).
    pub fn of(friendly: &str, hardware: &str) -> Option<ComPort> {
        let (name, port) = friendly.trim().strip_suffix(')')?.rsplit_once('(')?;
        let id = hardware.to_ascii_uppercase();
        let hex = |key: &str| {
            let at = id.find(key)? + key.len();
            u16::from_str_radix(id.get(at..at + 4)?, 16).ok()
        };
        let bus = id.split('\\').next().unwrap_or("");
        Some(ComPort {
            number: crate::port::com_port(port)?,
            name: name.trim().to_string(),
            on: match bus {
                "USB" | "FTDIBUS" => On::Usb,
                "BTHENUM" | "BTHLEDEVICE" => On::Bluetooth,
                _ => On::Other,
            },
            ids: hex("VID_").zip(hex("PID_")),
        })
    }

    /// What Icarus knows of the USB device it is on.
    pub fn known(&self) -> Option<&'static Known> {
        let (vendor, product) = self.ids.filter(|_| self.on == On::Usb)?;
        identify(vendor, product)
    }
}

/// The ports an OBD adapter can be on, as the window offers them: how each is written for `--adapter`, and its name. A
/// built-in port, and one of a tuner Icarus does not use on Windows, is left out.
pub fn offered(ports: &[ComPort]) -> Vec<(String, String)> {
    ports
        .iter()
        .filter(|p| p.on != On::Other && p.known().is_none_or(|k| k.speed.is_some()))
        .map(|p| {
            let speed = p
                .known()
                .and_then(|k| k.speed)
                .map(|s| format!("@{s}"))
                .unwrap_or_default();
            let what = p.known().map_or(p.name.as_str(), |k| k.name);
            let over = if p.on == On::Bluetooth {
                " (Bluetooth)"
            } else {
                ""
            };
            (
                format!("COM{}{speed}", p.number),
                format!("{what} on COM{}{over}", p.number),
            )
        })
        .collect()
}

/// What `icarus devices` says of these ports.
pub fn listing(ports: &[ComPort]) -> String {
    if ports.is_empty() {
        return "No serial port on this computer: plug the adapter in, or pair a Bluetooth one in Windows' settings. \
                Windows may need the adapter maker's driver first.\n"
            .into();
    }
    let mut out = String::new();
    for p in ports {
        let ids = p
            .ids
            .map(|(v, d)| format!(" ({v:04x}:{d:04x})"))
            .unwrap_or_default();
        let on = match p.on {
            On::Usb => "on USB",
            On::Bluetooth => "over Bluetooth",
            On::Other => "not on USB or Bluetooth",
        };
        out += &format!("COM{}  {}, {on}{ids}\n", p.number, p.name);
        if let Some(k) = p.known() {
            out += &format!("    {} {}\n", k.maker, k.name);
        }
        // an adapter's own chip says its speed; a tuner's or a J2534 cable's port is no ELM327
        match p.known() {
            Some(k) if k.speed.is_none() => {
                out += "    not an ELM327 adapter: Icarus does not use it on Windows yet\n"
            }
            k => {
                let speed = k
                    .and_then(|k| k.speed)
                    .map(|s| format!("@{s}"))
                    .unwrap_or_default();
                out += &format!(
                    "    if it is an OBD adapter: icarus obd info --adapter COM{}{speed}\n",
                    p.number
                );
            }
        }
    }
    out
}

/// The serial ports there are now, by number.
#[cfg(windows)]
pub fn list() -> std::io::Result<Vec<ComPort>> {
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW,
        SetupDiGetDeviceRegistryPropertyW, DIGCF_PRESENT, GUID_DEVCLASS_PORTS, HDEVINFO,
        SPDRP_FRIENDLYNAME, SPDRP_HARDWAREID, SP_DEVINFO_DATA,
    };

    struct Devices(HDEVINFO);
    impl Drop for Devices {
        fn drop(&mut self) {
            // SAFETY: the list made below, given back once
            unsafe { SetupDiDestroyDeviceInfoList(self.0) };
        }
    }

    // SAFETY: the class's own constant, no enumerator and no window
    let all = unsafe {
        SetupDiGetClassDevsW(
            &GUID_DEVCLASS_PORTS,
            std::ptr::null(),
            std::ptr::null_mut(),
            DIGCF_PRESENT,
        )
    };
    if all == -1 {
        return Err(std::io::Error::last_os_error());
    }
    let all = Devices(all);
    // the first text of a property (a list has several, most exact first)
    let text = |d: &SP_DEVINFO_DATA, what: u32| {
        let mut b = [0u16; 512];
        // SAFETY: the buffer's true size in bytes is given; what is written is read only up to its first NUL
        let ok = unsafe {
            SetupDiGetDeviceRegistryPropertyW(
                all.0,
                d,
                what,
                std::ptr::null_mut(),
                b.as_mut_ptr().cast(),
                std::mem::size_of_val(&b) as u32,
                std::ptr::null_mut(),
            )
        };
        let end = b.iter().position(|c| *c == 0).unwrap_or(b.len());
        (ok != 0).then(|| String::from_utf16_lossy(&b[..end]))
    };
    let mut out = Vec::new();
    for n in 0.. {
        // SAFETY: plain data, its size set as the call wants it
        let d = unsafe {
            let mut d: SP_DEVINFO_DATA = std::mem::zeroed();
            d.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
            if SetupDiEnumDeviceInfo(all.0, n, &mut d) == 0 {
                break;
            }
            d
        };
        let hardware = text(&d, SPDRP_HARDWAREID).unwrap_or_default();
        out.extend(text(&d, SPDRP_FRIENDLYNAME).and_then(|f| ComPort::of(&f, &hardware)));
    }
    out.sort_by_key(|p| p.number);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Made-up entries in the forms Windows writes: an FTDI chip under its own bus, a plain USB chip, a Bluetooth port, a
    /// built-in one, and a printer port, which is none.
    #[test]
    fn a_port_is_told_by_what_windows_says_of_it() {
        let p = ComPort::of(
            "USB Serial Port (COM3)",
            r"FTDIBUS\COMPORT&VID_0403&PID_6015",
        )
        .unwrap();
        assert_eq!((p.number, p.name.as_str()), (3, "USB Serial Port"));
        assert_eq!((p.on, p.ids), (On::Usb, Some((0x0403, 0x6015))));
        assert!(p.known().is_some_and(|k| k.speed == Some(115_200)));
        let ch = ComPort::of(
            "USB-SERIAL CH340 (COM12)",
            r"USB\VID_1A86&PID_7523&REV_0264",
        )
        .unwrap();
        assert_eq!((ch.number, ch.ids), (12, Some((0x1a86, 0x7523))));
        let bt = ComPort::of(
            "Standard Serial over Bluetooth link (COM5)",
            r"BTHENUM\{00001101-0000-1000-8000-00805f9b34fb}_LOCALMFG&0000",
        )
        .unwrap();
        assert_eq!((bt.on, bt.ids), (On::Bluetooth, None));
        assert!(bt.known().is_none());
        let own = ComPort::of("Communications Port (COM1)", r"ACPI\PNP0501").unwrap();
        assert_eq!((own.on, own.ids), (On::Other, None));
        for (name, id) in [
            ("ECP Printer Port (LPT1)", r"ACPI\PNP0401"),
            ("USB Serial Port", r"USB\VID_1A86&PID_7523"),
            ("", ""),
        ] {
            assert_eq!(ComPort::of(name, id), None, "{name}");
        }
        // cut short, or not a number
        for id in [
            r"USB\VID_04",
            r"USB\VID_é403&PID_6015",
            r"USB\VID_ZZZZ&PID_6015",
        ] {
            assert_eq!(ComPort::of("x (COM4)", id).unwrap().ids, None, "{id}");
        }
    }

    #[test]
    fn the_listing_says_how_to_use_each() {
        let of = |n, id| ComPort::of(&format!("USB Serial Port (COM{n})"), id).unwrap();
        let said = listing(&[
            of(3, r"FTDIBUS\COMPORT&VID_0403&PID_6015"),
            of(4, r"USB\VID_0403&PID_CC4D"),
            of(9, r"BTHENUM\{00001101}"),
        ]);
        for want in [
            "COM3  USB Serial Port, on USB (0403:6015)",
            "--adapter COM3@115200",
            "COM4  USB Serial Port, on USB (0403:cc4d)\n    Tactrix OpenPort 2.0\n    not an ELM327",
            "COM9  USB Serial Port, over Bluetooth\n",
            "--adapter COM9\n",
        ] {
            assert!(said.contains(want), "{want}: {said}");
        }
        assert!(!said.contains("--adapter COM4"));
        // the window offers the same ones, and no built-in port
        let built_in = ComPort::of("Communications Port (COM1)", r"ACPI\PNP0501").unwrap();
        let there = offered(&[
            of(3, r"FTDIBUS\COMPORT&VID_0403&PID_6015"),
            of(4, r"USB\VID_0403&PID_CC4D"),
            of(9, r"BTHENUM\{00001101}"),
            built_in,
        ]);
        let specs: Vec<&str> = there.iter().map(|(s, _)| s.as_str()).collect();
        assert_eq!(specs, ["COM3@115200", "COM9"]);
        assert_eq!(there[1].1, "USB Serial Port on COM9 (Bluetooth)");
        assert!(listing(&[]).contains("No serial port"));
    }

    /// Windows answers, whatever ports this computer has, each once and in order.
    #[cfg(windows)]
    #[test]
    fn windows_lists_its_ports() {
        let ports = list().unwrap();
        assert!(
            ports.windows(2).all(|w| w[0].number < w[1].number),
            "{ports:?}"
        );
    }
}
