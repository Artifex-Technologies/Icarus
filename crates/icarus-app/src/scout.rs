//! Looking for adapters while the window runs (ICA-233), on a thread of its own so the window never waits: the OBD adapters
//! plugged in on USB every couple of seconds (a sysfs read, so plugging one in or out is noticed without restarting the
//! window), the paired Bluetooth OBD adapters after the first look at USB and now and then (`bluetoothctl devices
//! Paired`, ended when it has not answered in a few seconds: it waits for ever without bluetoothd), and, when asked, whether
//! paired Bluetooth adapters answer (an RFCOMM connection opened and closed at once: nothing is sent through it). What
//! it sees goes to the window (`Sight`); the window decides (`autoconn`). A test gives a `Look` of its own.

use crate::autoconn::{self, Candidate};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

/// How often the USB adapters are looked at.
pub const EVERY: Duration = Duration::from_secs(2);

/// The paired Bluetooth adapters are listed again every this many looks at USB (about half a minute).
const PAIRED_EVERY: u32 = 15;

/// Where the adapters are seen: this computer, or one a test makes up.
pub trait Look: Send + 'static {
    /// The OBD adapters plugged in on USB (`autoconn::usb_candidates`).
    fn usb(&mut self) -> Vec<Candidate>;
    /// The paired Bluetooth OBD adapters (`autoconn::paired_candidates`).
    fn paired(&mut self) -> Vec<Candidate>;
    /// Whether a paired Bluetooth adapter answers now (why not, when it does not).
    fn reach(&mut self, c: &Candidate) -> Result<(), String>;
    /// The Linux CAN interfaces (ICA-67: `autoconn::can_candidates`), offered in the adapter list and opened only when
    /// picked. None unless the computer has a way to list them.
    fn can(&mut self) -> Vec<Candidate> {
        Vec::new()
    }
}

/// This computer: `/sys/bus/usb/devices`, `bluetoothctl`, and an RFCOMM connection opened and closed.
pub struct ThisComputer;

impl Look for ThisComputer {
    /// Windows' own list of serial ports, Bluetooth's included: offered, and opened only when picked (ICA-164).
    #[cfg(windows)]
    fn usb(&mut self) -> Vec<Candidate> {
        let ports = icarus_obd::winports::list().unwrap_or_default();
        icarus_obd::winports::offered(&ports)
            .into_iter()
            .map(|(spec, label)| Candidate {
                port: spec.split('@').next().map(str::to_string),
                spec,
                label,
                sure: false,
            })
            .collect()
    }

    #[cfg(not(windows))]
    fn usb(&mut self) -> Vec<Candidate> {
        // each port's stable name: the /dev/serial/by-id link that leads to it (udev's, with its maker, product and
        // serial number), so an adapter is remembered as that device and not as whatever takes its port after a replug
        let by_id = |port: &str| -> Option<String> {
            let dir = std::path::Path::new("/dev/serial/by-id");
            std::fs::read_dir(dir).ok()?.flatten().find_map(|e| {
                let to = std::fs::canonicalize(e.path()).ok()?;
                (to.file_name()? == port).then(|| e.path().display().to_string())
            })
        };
        autoconn::usb_candidates(
            &icarus_obd::devices::scan(std::path::Path::new("/sys/bus/usb/devices")),
            &by_id,
        )
    }

    fn paired(&mut self) -> Vec<Candidate> {
        // through the doctor's read-only door, which ends `bluetoothctl` when it has not answered in a few seconds (it
        // waits for ever when bluetoothd is not running)
        use icarus_obd::systree::SystemTree;
        icarus_obd::systree::ThisSystem
            .output("bluetoothctl", &["devices", "Paired"])
            .map(|o| autoconn::paired_candidates(&o))
            .unwrap_or_default()
    }

    fn reach(&mut self, c: &Candidate) -> Result<(), String> {
        match icarus_obd::port::Target::parse(&c.spec)? {
            icarus_obd::port::Target::Bluetooth { addr, channel } => {
                icarus_obd::port::open_rfcomm(addr, channel)
                    .map(drop)
                    .map_err(|e| e.to_string())
            }
            _ => Err("not a Bluetooth adapter".into()),
        }
    }

    /// The CAN interfaces under /sys/class/net (link type 280): a read of sysfs, nothing opened.
    fn can(&mut self) -> Vec<Candidate> {
        autoconn::can_candidates(&icarus_obd::devices::can_interfaces())
    }
}

/// What the scout saw.
#[derive(Clone, Debug, PartialEq)]
pub enum Sight {
    /// The OBD adapters plugged in on USB now (sent first, then whenever it changes).
    Usb(Vec<Candidate>),
    /// The paired Bluetooth OBD adapters (sent first, then whenever it changes).
    Paired(Vec<Candidate>),
    /// The answer to `Scout::probe`: each adapter asked, and whether it answered.
    Reached(Vec<(Candidate, Result<(), String>)>),
    /// The Linux CAN interfaces now (ICA-67; sent first, then whenever it changes): offered, never opened by themselves.
    Can(Vec<Candidate>),
}

/// The scout's two ends: what it saw, and the window's requests to probe.
pub struct Scout {
    pub rx: Receiver<Sight>,
    ask: Sender<Vec<Candidate>>,
}

impl Scout {
    /// Starts looking through `look`, at USB every `every`; `repaint` wakes the window when there is something new. The
    /// thread ends when the `Scout` is dropped.
    pub fn start(
        mut look: impl Look,
        every: Duration,
        repaint: impl Fn() + Send + 'static,
    ) -> Scout {
        let (tx, rx) = channel();
        let (ask, asked) = channel::<Vec<Candidate>>();
        std::thread::spawn(move || {
            let send = |s: Sight| {
                let ok = tx.send(s).is_ok();
                repaint();
                ok
            };
            // USB first: a slow Bluetooth listing never holds up noticing what is plugged in
            let mut usb = look.usb();
            if !send(Sight::Usb(usb.clone())) {
                return;
            }
            let mut paired = look.paired();
            if !send(Sight::Paired(paired.clone())) {
                return;
            }
            let mut can = look.can();
            if !send(Sight::Can(can.clone())) {
                return;
            }
            let mut looks = 0u32;
            loop {
                match asked.recv_timeout(every) {
                    Ok(list) => {
                        let reached = list
                            .into_iter()
                            .map(|c| {
                                let r = look.reach(&c);
                                (c, r)
                            })
                            .collect();
                        if !send(Sight::Reached(reached)) {
                            return;
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {
                        let now = look.usb();
                        if now != usb {
                            usb = now;
                            if !send(Sight::Usb(usb.clone())) {
                                return;
                            }
                        }
                        let now = look.can();
                        if now != can {
                            can = now;
                            if !send(Sight::Can(can.clone())) {
                                return;
                            }
                        }
                        looks += 1;
                        if looks.is_multiple_of(PAIRED_EVERY) {
                            let now = look.paired();
                            if now != paired {
                                paired = now;
                                if !send(Sight::Paired(paired.clone())) {
                                    return;
                                }
                            }
                        }
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        });
        Scout { rx, ask }
    }

    /// Asks whether each of `list` answers (`Sight::Reached` comes back).
    pub fn probe(&self, list: Vec<Candidate>) {
        let _ = self.ask.send(list);
    }
}

/// A made-up computer for the tests: the adapters plugged in and paired, and which paired ones answer, each changed by
/// the test while the scout runs; and a gate the paired listing waits behind (a Bluetooth service that does not answer).
#[cfg(test)]
pub mod made_up {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    pub struct Desk {
        pub usb: Arc<Mutex<Vec<Candidate>>>,
        pub paired: Arc<Mutex<Vec<Candidate>>>,
        /// The paired adapters that answer, by spec.
        pub answering: Arc<Mutex<Vec<String>>>,
        /// The USB listing waits while the test holds this (a first look that comes after the first connection).
        pub slow_usb: Arc<Mutex<()>>,
        /// The paired listing waits while the test holds this.
        pub slow_paired: Arc<Mutex<()>>,
        /// Asking whether an adapter answers waits while the test holds this.
        pub slow_reach: Arc<Mutex<()>>,
        /// The CAN interfaces (ICA-67).
        pub can: Arc<Mutex<Vec<Candidate>>>,
    }

    impl Look for Desk {
        fn usb(&mut self) -> Vec<Candidate> {
            let _wait = self.slow_usb.lock().unwrap();
            self.usb.lock().unwrap().clone()
        }
        fn paired(&mut self) -> Vec<Candidate> {
            let _wait = self.slow_paired.lock().unwrap();
            self.paired.lock().unwrap().clone()
        }
        fn reach(&mut self, c: &Candidate) -> Result<(), String> {
            let _wait = self.slow_reach.lock().unwrap();
            if self.answering.lock().unwrap().contains(&c.spec) {
                Ok(())
            } else {
                Err("host is down".into())
            }
        }
        fn can(&mut self) -> Vec<Candidate> {
            self.can.lock().unwrap().clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::made_up::Desk;
    use super::*;

    fn until(s: &Scout, what: &str, ok: impl Fn(&Sight) -> bool) -> Sight {
        loop {
            match s.rx.recv_timeout(Duration::from_secs(30)) {
                Ok(x) if ok(&x) => return x,
                Ok(_) => {}
                Err(_) => panic!("no {what}"),
            }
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

    /// ICA-233: what is plugged in is sent at once and again when it changes (plugged in, unplugged), and a probe says
    /// which paired adapters answer.
    #[test]
    fn the_scout_notices_plugging_and_probes_when_asked() {
        let desk = Desk::default();
        let s = Scout::start(desk.clone(), Duration::from_millis(10), || {});
        assert_eq!(
            until(&s, "the first look", |x| matches!(x, Sight::Usb(_))),
            Sight::Usb(vec![])
        );
        let ex = Candidate {
            spec: "/dev/ttyUSB0@115200".into(),
            label: "OBDLink EX on ttyUSB0".into(),
            sure: true,
            port: Some("/dev/ttyUSB0".into()),
        };
        desk.usb.lock().unwrap().push(ex.clone());
        assert_eq!(
            until(
                &s,
                "the plug",
                |x| matches!(x, Sight::Usb(v) if !v.is_empty())
            ),
            Sight::Usb(vec![ex])
        );
        desk.usb.lock().unwrap().clear();
        until(
            &s,
            "the unplug",
            |x| matches!(x, Sight::Usb(v) if v.is_empty()),
        );
        desk.answering
            .lock()
            .unwrap()
            .push("bt:AA:BB:CC:DD:EE:02".into());
        s.probe(vec![bt("AA:BB:CC:DD:EE:01"), bt("AA:BB:CC:DD:EE:02")]);
        match until(&s, "the probe", |x| matches!(x, Sight::Reached(_))) {
            Sight::Reached(r) => {
                assert_eq!(r.len(), 2);
                assert_eq!(r[0].1, Err("host is down".to_string()));
                assert_eq!(r[1].1, Ok(()));
            }
            other => panic!("{other:?}"),
        }
    }

    /// The review's finding: a Bluetooth listing that does not answer (bluetoothd not running) never holds up the first
    /// look at USB; the paired adapters come once it answers.
    #[test]
    fn a_slow_bluetooth_listing_does_not_hold_up_usb() {
        let desk = Desk::default();
        desk.paired.lock().unwrap().push(bt("AA:BB:CC:DD:EE:01"));
        let gate = desk.slow_paired.lock().unwrap();
        let s = Scout::start(desk.clone(), Duration::from_millis(10), || {});
        assert_eq!(
            until(&s, "the first look at USB", |_| true),
            Sight::Usb(vec![]),
            "USB first, while the listing waits"
        );
        drop(gate);
        assert_eq!(
            until(&s, "the paired adapters", |x| matches!(x, Sight::Paired(_))),
            Sight::Paired(vec![bt("AA:BB:CC:DD:EE:01")])
        );
    }
}
