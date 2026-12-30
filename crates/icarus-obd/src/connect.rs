//! Opening what an adapter as written names (ICA-67): one way, for the command line, the window and `icarus mcp`. An
//! ELM327/STN adapter is opened as `elm::Elm`; a Linux CAN interface (`can:can0`, `vcan0`) as `canlink::CanLink` over
//! SocketCAN; a J2534 cable through `passthru`; a vehicle over Ethernet through `doip`. An SLCAN adapter (`slcan:`) is never
//! opened to talk through: it is opened listen-only for watching the bus (`watch`).
//!
//! What sits underneath (a SocketCAN interface, a serial port) is opened through `Devices`: this computer's, or a test's
//! simulated bus and recorded serial sessions, so a test goes through the same code a real connection does.

use crate::bus::Frame;
use crate::canlink::{CanLink, Frames};
use crate::elm::{Elm, Search};
use crate::link::Link;
use crate::port::{Port, Target};
use std::io;
use std::time::Duration;

/// What an adapter opened as: an ELM327/STN adapter (the window reads its battery with ATRV and watches the bus through
/// it), or a link of Icarus's own (SocketCAN, J2534, DoIP), which does neither.
pub enum Opened {
    Elm(Box<Elm>),
    Link(Box<dyn Link>),
}

impl Opened {
    /// The link, whichever kind it is.
    pub fn into_link(self) -> Box<dyn Link> {
        match self {
            Opened::Elm(e) => e,
            Opened::Link(l) => l,
        }
    }
}

/// A SocketCAN interface opened by name: its frames, and its bit rate when the kernel tells it.
pub type OpenCan<'a> = dyn Fn(&str) -> io::Result<(Box<dyn Frames>, Option<u32>)> + 'a;
/// A serial port opened at a speed (an SLCAN adapter's).
pub type OpenSerial<'a> = dyn Fn(&str, u32) -> io::Result<Box<dyn Port>> + 'a;

/// What holds a SocketCAN interface for sending on it (ICA-241): taken when a link is opened to send, kept as long as the
/// link lives, an error (the holder named) when another program holds it.
pub type OpenLock<'a> = dyn Fn(&str) -> Result<Box<dyn std::any::Any>, String> + 'a;

/// What opens the devices under a link: this computer's (`Devices::this`), or a test's own.
pub struct Devices<'a> {
    pub can: &'a OpenCan<'a>,
    pub serial: &'a OpenSerial<'a>,
    /// The interface lock a link that sends takes (never a watch).
    pub lock: &'a OpenLock<'a>,
}

/// A test's interface lock: none is taken.
pub fn no_lock(_: &str) -> Result<Box<dyn std::any::Any>, String> {
    Ok(Box::new(()))
}

/// This computer's interface lock (`ifacelock::take`).
fn this_lock(ifn: &str) -> Result<Box<dyn std::any::Any>, String> {
    crate::ifacelock::take(ifn).map(|h| Box::new(h) as Box<dyn std::any::Any>)
}

/// A frame source with the interface lock it was opened under: the lock lives as long as the frames.
struct Locked {
    frames: Box<dyn Frames>,
    _held: Box<dyn std::any::Any>,
}

impl Frames for Locked {
    fn send(&mut self, f: &Frame) -> io::Result<()> {
        self.frames.send(f)
    }
    fn recv(&mut self, timeout: Duration) -> io::Result<Option<Frame>> {
        self.frames.recv(timeout)
    }
    fn voltage(&mut self) -> Option<f64> {
        self.frames.voltage()
    }
    fn wired(&self) -> bool {
        self.frames.wired()
    }
    fn watch_errors(&mut self) -> io::Result<()> {
        self.frames.watch_errors()
    }
    fn take_trouble(&mut self) -> Option<crate::canlink::BusTrouble> {
        self.frames.take_trouble()
    }
    fn link_state(&mut self) -> Option<crate::socketcan::LinkState> {
        self.frames.link_state()
    }
    fn fd_len(&self) -> Option<usize> {
        self.frames.fd_len()
    }
    fn take_dropped(&mut self) -> Vec<String> {
        self.frames.take_dropped()
    }
}

/// This computer's SocketCAN interface `ifn`, with its bit rate from the kernel (ICA-68).
fn this_can(ifn: &str) -> io::Result<(Box<dyn Frames>, Option<u32>)> {
    let sock = crate::socketcan::open(ifn)?;
    Ok((Box::new(sock), crate::socketcan::bitrate(ifn)))
}

/// This computer's serial port `path` at `baud`, opened for an SLCAN adapter: not when the device on it is one Icarus
/// recognizes as an ELM327/STN adapter or a J2534 cable (ICA-241), which an SLCAN setup (`C`, `S6`, `L`) must never reach.
fn this_serial(path: &str, baud: u32) -> io::Result<Box<dyn Port>> {
    serial_unless_refused(path, baud, &crate::devices::slcan_refusal, &|p, b| {
        Ok(Box::new(crate::port::open_serial(p, b)?))
    })
}

#[allow(clippy::type_complexity)]
/// `this_serial` with the refusal check and the opening given (a test injects both: nothing opens a real port).
fn serial_unless_refused(
    path: &str,
    baud: u32,
    refusal: &dyn Fn(&str) -> Option<String>,
    open: &dyn Fn(&str, u32) -> io::Result<Box<dyn Port>>, // (path, baud)
) -> io::Result<Box<dyn Port>> {
    if let Some(why) = refusal(path) {
        return Err(io::Error::other(why));
    }
    open(path, baud)
}

impl Devices<'static> {
    /// This computer's devices.
    pub fn this() -> Devices<'static> {
        Devices {
            can: &this_can,
            serial: &this_serial,
            lock: &this_lock,
        }
    }
}

/// The link `target` (written `spec`) names, opened and set up, with a note on how (a serial adapter found at another
/// speed). An ELM327 adapter searches as `search` says (ICA-188). The command line opens every kind through this.
pub fn link(
    spec: &str,
    target: &Target,
    search: Search,
    devices: &Devices,
) -> Result<(Opened, Option<String>), String> {
    match target {
        // a vehicle over Ethernet (ICA-191): routing activated with the tester's address, read-only
        Target::Doip(d) => {
            let tester = crate::doip::tester_from_env()?;
            crate::doip::DoipLink::connect(d, tester)
                .map(|l| (Opened::Link(Box::new(l)), None))
                .map_err(|e| format!("{spec}: {e}"))
        }
        Target::J2534(dev) => crate::passthru::open_link(dev)
            .map(|l| (Opened::Link(l), None))
            .map_err(|e| format!("{spec}: {e}")),
        Target::Can(ifn) => {
            // ICA-241: one program sends on an interface at a time; a second is refused, naming the first
            let held = (devices.lock)(ifn)?;
            let (frames, rate) = (devices.can)(ifn).map_err(|x| x.to_string())?;
            let frames = Locked {
                frames,
                _held: held,
            };
            // the interface's bit rate from the kernel (ICA-68): shown, and 250 kbit/s named as such
            CanLink::connect(frames, ifn)
                .map(|l| (Opened::Link(Box::new(l.with_bitrate(rate))), None))
                .map_err(|x| x.to_string())
        }
        // everything else is an ELM327/STN adapter (an SLCAN adapter is refused there: it is opened listen-only only)
        t => crate::elm::connect_target_as(t, search)
            .map(|(e, note)| (Opened::Elm(Box::new(e)), note))
            .map_err(|e| format!("{spec}: {e}")),
    }
}

/// `link`, for the window and `icarus mcp`: an ELM327/STN adapter or a Linux CAN interface (ICA-67). A J2534 cable and
/// a vehicle over Ethernet are the command line's only for now, and refused here with nothing opened; an SLCAN adapter
/// is refused as `link` refuses it (it is for watching).
pub fn adapter_or_can(
    spec: &str,
    search: Search,
    devices: &Devices,
) -> Result<(Opened, Option<String>), String> {
    let target = Target::parse(spec.trim())?;
    match &target {
        Target::J2534(_) => Err(format!(
            "{spec}: a J2534 cable is reached through Icarus's own driver for it: the commands that ask the vehicle \
             (icarus obd, scan, module, live...) take it; the window and icarus mcp need an ELM327 adapter or a CAN \
             interface for now"
        )),
        Target::Doip(_) => Err(format!(
            "{spec}: a DoIP vehicle is reached through Icarus's own DoIP link: the commands that ask the vehicle \
             (icarus obd info, codes, module...) take it; the window and icarus mcp need an ELM327 adapter or a CAN \
             interface for now"
        )),
        t => link(spec, t, search, devices),
    }
}

/// A source of frames opened for watching the bus: it only reads. Nothing in it sends a frame, and an SLCAN adapter's
/// channel is opened listen-only (`L`, never `O`).
pub trait Watch {
    /// The next data frame, waiting up to `timeout`, `at` seconds into the watch (None: none came in time).
    fn read(&mut self, timeout: Duration, at: f64) -> io::Result<Option<Frame>>;
    /// Ends the watch (an SLCAN adapter's channel closed).
    fn close(&mut self) -> Result<(), String> {
        Ok(())
    }
    /// What is watched, in words: "the CAN interface can0", "the SLCAN adapter /dev/ttyACM0".
    fn words(&self) -> String;
    /// Notes on frames the source lost before they were read (an OpenPort's inbox that overflowed), taken. None by default.
    fn take_dropped(&mut self) -> Vec<String> {
        Vec::new()
    }
    /// The bit rate the bus runs at, when it is known (ICA-248: the interface's, or the SLCAN adapter's).
    fn bitrate(&self) -> Option<u32> {
        None
    }
    /// The interface's controller state and error counters now, when it tells them (SocketCAN, ICA-248): read, never
    /// sent.
    fn link_state(&mut self) -> Option<crate::socketcan::LinkState> {
        None
    }
}

/// A CAN interface's frames, read and never sent: the watch holds the frames privately and asks only `recv`.
struct Listening {
    frames: Box<dyn Frames>,
    name: String,
    bitrate: Option<u32>,
}

impl Watch for Listening {
    fn read(&mut self, timeout: Duration, at: f64) -> io::Result<Option<Frame>> {
        Ok(self.frames.recv(timeout)?.map(|mut f| {
            f.at = at;
            f
        }))
    }
    fn words(&self) -> String {
        format!("the CAN interface {}", self.name)
    }
    fn bitrate(&self) -> Option<u32> {
        self.bitrate
    }
    fn link_state(&mut self) -> Option<crate::socketcan::LinkState> {
        self.frames.link_state()
    }
}

/// An SLCAN adapter whose channel was opened listen-only.
struct SlcanWatch {
    slcan: crate::slcan::Slcan,
    path: String,
    bitrate: u32,
}

impl Watch for SlcanWatch {
    fn read(&mut self, timeout: Duration, at: f64) -> io::Result<Option<Frame>> {
        self.slcan.read(timeout, at)
    }
    fn close(&mut self) -> Result<(), String> {
        self.slcan.close().map_err(|e| e.to_string())
    }
    fn words(&self) -> String {
        format!("the SLCAN adapter {}", self.path)
    }
    fn bitrate(&self) -> Option<u32> {
        Some(self.bitrate)
    }
}

/// The bus `spec` names, opened for watching only: a Linux CAN interface (`can0`, `can:can0`: its frames read, none sent)
/// or an SLCAN adapter (`slcan:/dev/ttyACM0[@baud][#bitrate]`: its channel opened listen-only). Anything else is refused:
/// an ELM327 adapter watches through its own monitor mode (`Elm::monitor`).
pub fn watch(spec: &str, devices: &Devices) -> Result<Box<dyn Watch>, String> {
    match Target::parse(spec.trim())? {
        Target::Can(ifn) => {
            let (frames, bitrate) = (devices.can)(&ifn).map_err(|x| x.to_string())?;
            Ok(Box::new(Listening {
                frames,
                name: ifn,
                bitrate,
            }))
        }
        Target::Slcan {
            path,
            baud,
            bitrate,
        } => {
            let port = (devices.serial)(&path, baud).map_err(|x| format!("{path}: {x}"))?;
            let slcan =
                crate::slcan::Slcan::listen(port, bitrate).map_err(|x| format!("{path}: {x}"))?;
            Ok(Box::new(SlcanWatch {
                slcan,
                path,
                bitrate,
            }))
        }
        _ => Err(format!(
            "{spec} is not a CAN interface or an SLCAN adapter (can0, can:can0, slcan:/dev/ttyACM0)"
        )),
    }
}

/// A Tactrix OpenPort 2.0 on `path`, opened for watching the bus in its sniff mode (ICA-133): it takes no part in the bus,
/// acknowledges nothing and cannot send. `bitrate` is the vehicle profile's: there is no default and no search. A cable
/// that refuses sniff mode is not watched through, and normal mode is never the fallback.
pub fn watch_openport(
    path: &str,
    bitrate: u32,
    devices: &Devices,
) -> Result<Box<dyn Watch>, String> {
    let port = (devices.serial)(path, 115_200).map_err(|x| format!("{path}: {x}"))?;
    let w = crate::openport::sniff(port, path, bitrate).map_err(|x| format!("{path}: {x}"))?;
    Ok(Box::new(w))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canlink::SimBus;
    use crate::elm::Protocol;
    use crate::sim::SimCar;

    fn no_serial(_: &str, _: u32) -> io::Result<Box<dyn Port>> {
        Err(io::Error::other("no serial port in this test"))
    }

    /// ICA-241: a second program opening the same interface to send is refused, naming the first's purpose; watching
    /// it is not refused; another interface is free; and the lock goes with the link.
    #[cfg(unix)]
    #[test]
    fn a_second_sender_on_one_interface_is_refused_but_a_watch_is_not() {
        let dir = crate::TestDir::new("connect-lock");
        let can = |_: &str| -> io::Result<(Box<dyn Frames>, Option<u32>)> {
            Ok((
                Box::new(crate::canlink::SimBus::new(crate::sim::SimCar::new())),
                None,
            ))
        };
        let serial = |_: &str, _: u32| -> io::Result<Box<dyn Port>> { Err(io::Error::other("no")) };
        let window = |ifn: &str| {
            crate::ifacelock::take_in(&dir, ifn, "the Icarus window")
                .map(|h| Box::new(h) as Box<dyn std::any::Any>)
        };
        let mcp = |ifn: &str| {
            crate::ifacelock::take_in(&dir, ifn, "icarus mcp")
                .map(|h| Box::new(h) as Box<dyn std::any::Any>)
        };
        let first = Devices {
            can: &can,
            serial: &serial,
            lock: &window,
        };
        let second = Devices {
            can: &can,
            serial: &serial,
            lock: &mcp,
        };
        let (held, _) = adapter_or_can("can:vcan0", Search::ObdIi, &first).unwrap();
        let refused = adapter_or_can("can:vcan0", Search::ObdIi, &second)
            .err()
            .unwrap();
        assert!(refused.contains("the Icarus window"), "{refused}");
        assert!(watch("can:vcan0", &second).is_ok(), "a watch sends nothing");
        assert!(adapter_or_can("can:vcan1", Search::ObdIi, &second).is_ok());
        drop(held);
        assert!(adapter_or_can("can:vcan0", Search::ObdIi, &second).is_ok());
    }

    /// ICA-241: an ELM327 adapter connection is opened as before: no interface lock is asked for it, and it comes back as
    /// `Opened::Elm`.
    #[test]
    fn an_elm327_connection_takes_no_interface_lock() {
        let asked = std::cell::Cell::new(0);
        let lock = |_: &str| -> Result<Box<dyn std::any::Any>, String> {
            asked.set(asked.get() + 1);
            Ok(Box::new(()))
        };
        let can = |_: &str| -> io::Result<(Box<dyn Frames>, Option<u32>)> {
            Err(io::Error::other("no CAN"))
        };
        let serial = |_: &str, _: u32| -> io::Result<Box<dyn Port>> { Err(io::Error::other("no")) };
        let devices = Devices {
            can: &can,
            serial: &serial,
            lock: &lock,
        };
        let (opened, _) = adapter_or_can("sim", Search::ObdIi, &devices).unwrap();
        assert!(matches!(opened, Opened::Elm(_)));
        assert_eq!(asked.get(), 0);
    }

    /// ICA-241: a device refused as no SLCAN adapter is refused before the port is opened, for an adapter and a watch.
    #[test]
    fn a_refused_slcan_port_is_never_opened() {
        let opened = std::cell::Cell::new(0);
        let refuse =
            |p: &str| (p == "/dev/ttyUSB7").then(|| "an ELM327 is no SLCAN adapter".to_string());
        let open = |_: &str, _: u32| -> io::Result<Box<dyn Port>> {
            opened.set(opened.get() + 1);
            Err(io::Error::other("would open"))
        };
        let e = serial_unless_refused("/dev/ttyUSB7", 115_200, &refuse, &open)
            .err()
            .unwrap();
        assert!(e.to_string().contains("no SLCAN adapter"), "{e}");
        assert_eq!(opened.get(), 0, "refused before the port was opened");
        let e = serial_unless_refused("/dev/ttyUSB8", 115_200, &refuse, &open)
            .err()
            .unwrap();
        assert!(e.to_string().contains("would open"), "{e}");
        assert_eq!(opened.get(), 1);
        // and `watch` reports the refusal the serial opener gives, naming the path
        let serial = |p: &str, b: u32| serial_unless_refused(p, b, &refuse, &open);
        let can =
            |_: &str| -> io::Result<(Box<dyn Frames>, Option<u32>)> { Err(io::Error::other("no")) };
        let lock = |_: &str| -> Result<Box<dyn std::any::Any>, String> { Ok(Box::new(())) };
        let devices = Devices {
            can: &can,
            serial: &serial,
            lock: &lock,
        };
        let e = watch("slcan:/dev/ttyUSB7", &devices).err().unwrap();
        assert!(
            e.contains("/dev/ttyUSB7") && e.contains("no SLCAN adapter"),
            "{e}"
        );
        assert_eq!(opened.get(), 1, "the watch did not open it either");
    }

    /// `can:vcan0` and a bare `vcan0` open a CanLink on the frames the devices give, named by the interface, its bit
    /// rate as the kernel would tell it; 250 kbit/s moves the protocol.
    #[test]
    fn a_can_interface_opens_as_a_can_link() {
        for (spec, rate, protocol) in [
            ("can:vcan0", None, Protocol::Can11At500),
            ("vcan0", Some(250_000), Protocol::Can11At250),
        ] {
            let can = move |ifn: &str| -> io::Result<(Box<dyn Frames>, Option<u32>)> {
                assert_eq!(ifn, "vcan0");
                Ok((Box::new(SimBus::new(SimCar::new())), rate))
            };
            let devices = Devices {
                can: &can,
                serial: &no_serial,
                lock: &no_lock,
            };
            let (opened, note) = adapter_or_can(spec, Search::ObdIi, &devices).unwrap();
            assert!(note.is_none());
            let Opened::Link(mut l) = opened else {
                panic!("{spec}: not a link of Icarus's own")
            };
            assert!(
                l.adapter().starts_with("SocketCAN vcan0"),
                "{}",
                l.adapter()
            );
            assert_eq!(l.protocol(), protocol, "{spec}");
            assert_eq!(l.voltage(), None, "SocketCAN measures no battery");
            assert_eq!(
                crate::j1979::vin(&mut l).unwrap().as_deref(),
                Some(crate::sim::VIN)
            );
        }
    }

    /// The window and `icarus mcp` take an ELM327 adapter or a CAN interface: an SLCAN adapter (listen-only), a J2534
    /// cable and a DoIP vehicle are refused with nothing opened.
    #[test]
    fn the_window_and_mcp_refuse_what_they_cannot_talk_through() {
        let can = |_: &str| -> io::Result<(Box<dyn Frames>, Option<u32>)> {
            panic!("no CAN interface is opened here")
        };
        let devices = Devices {
            can: &can,
            serial: &no_serial,
            lock: &no_lock,
        };
        for (spec, says) in [
            ("slcan:/dev/ttyACM0", "listen-only"),
            ("openport", "J2534"),
            ("doip:127.0.0.1", "DoIP"),
        ] {
            let Err(e) = adapter_or_can(spec, Search::ObdIi, &devices) else {
                panic!("{spec} opened")
            };
            assert!(e.contains(says), "{spec}: {e}");
        }
        // the simulated vehicle is an ELM327 adapter as ever
        assert!(matches!(
            adapter_or_can("sim", Search::ObdIi, &devices),
            Ok((Opened::Elm(_), _))
        ));
    }

    /// Watching an SLCAN adapter: the serial port the devices give, opened listen-only (`L`, never `O`), its frames read,
    /// the channel closed at the end; a CAN interface's frames read with their time; an ELM327 adapter refused.
    #[test]
    fn a_watch_opens_slcan_listen_only_and_can_for_reading() {
        use crate::slcan::recorded::Session;
        let (session, sent) = Session::new(&["t2C48031AF8001C000000", "T18DAF1103410D00"]);
        let session = std::cell::RefCell::new(Some(session));
        let serial = |path: &str, baud: u32| -> io::Result<Box<dyn Port>> {
            assert_eq!((path, baud), ("/dev/ttyACM0", 115_200));
            Ok(Box::new(session.borrow_mut().take().unwrap()))
        };
        let can = |_: &str| -> io::Result<(Box<dyn Frames>, Option<u32>)> {
            let mut bus = SimBus::new(SimCar::new());
            // a frame waiting on the bus, as another tool's request would be
            bus.send(&Frame {
                id: 0x7E0,
                ext: false,
                data: vec![0x02, 0x01, 0x0C, 0, 0, 0, 0, 0],
                at: 0.0,
            })
            .unwrap();
            Ok((Box::new(bus), None))
        };
        let devices = Devices {
            can: &can,
            serial: &serial,
            lock: &no_lock,
        };
        let mut w = watch("slcan:/dev/ttyACM0", &devices).unwrap();
        assert_eq!(w.words(), "the SLCAN adapter /dev/ttyACM0");
        let mut ids = Vec::new();
        while ids.len() < 2 {
            if let Some(f) = w.read(Duration::from_millis(200), 1.5).unwrap() {
                assert_eq!(f.at, 1.5);
                ids.push(f.id);
            }
        }
        assert_eq!(ids, vec![0x2C4, 0x18DA_F110]);
        w.close().unwrap();
        let sent = sent.lock().unwrap().clone();
        assert!(sent.iter().any(|c| c == "L\r"), "{sent:?}");
        assert!(!sent.iter().any(|c| c == "O\r"), "never O: {sent:?}");
        assert_eq!(sent.last().map(String::as_str), Some("C\r"));
        let mut w = watch("can:vcan0", &devices).unwrap();
        assert_eq!(w.words(), "the CAN interface vcan0");
        let f = w.read(Duration::from_millis(50), 2.0).unwrap().unwrap();
        assert_eq!((f.id, f.at), (0x7E8, 2.0), "the engine's answer, read");
        assert!(watch("sim", &devices).is_err());
    }
}
