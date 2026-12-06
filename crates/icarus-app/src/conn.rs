//! The worker's connection to a vehicle (ICA-67): an ELM327/STN adapter, or a link of Icarus's own (a Linux CAN interface
//! through SocketCAN), both opened the one way the command line opens them (`icarus_obd::connect`). Everything the worker
//! reads goes through `Link`; what only an ELM327 adapter does (its battery reading, ATRV; watching the bus in its
//! monitor mode; holding it with nothing sent) is asked here, and a link without it says so plainly: no voltage is
//! `None`, never a guess.

use icarus_obd::connect::Opened;
use icarus_obd::elm::{Answer, Elm, ObdError, Protocol};
use icarus_obd::link::{Bus, Link, Reach, StandIn};
use std::time::Instant;

/// Whether the connection `held` (or, with none held, the adapter last written as `spec`) reads the battery at all
/// (ICA-241: derived, never kept by hand). With nothing held and nothing written yet, it is taken to: an ELM327 adapter
/// is the usual one. (An SLCAN or replay spec also reads as true, but neither is ever a held `Conn`, so it is moot.)
pub fn reads_battery_of(held: Option<&Conn>, spec: &str) -> bool {
    use icarus_obd::port::Target;
    match held {
        Some(c) => c.reads_battery(),
        None => !matches!(
            Target::parse(spec.trim()),
            Ok(Target::Can(_) | Target::J2534(_) | Target::Doip(_))
        ),
    }
}

/// A connection the worker holds.
pub enum Conn {
    Elm(Box<Elm>),
    /// A link of Icarus's own, and how many requests onto the bus brought an answer back on it (as `Elm::answered`
    /// counts them: a parked window reads the vehicle again once one does, ICA-180).
    Own {
        link: Box<dyn Link>,
        answered: u64,
    },
}

impl From<Elm> for Conn {
    fn from(e: Elm) -> Conn {
        Conn::Elm(Box::new(e))
    }
}

impl From<Opened> for Conn {
    fn from(o: Opened) -> Conn {
        match o {
            Opened::Elm(e) => Conn::Elm(e),
            Opened::Link(link) => Conn::Own { link, answered: 0 },
        }
    }
}

impl Conn {
    fn link(&mut self) -> &mut dyn Link {
        match self {
            Conn::Elm(e) => &mut **e,
            Conn::Own { link, .. } => &mut **link,
        }
    }

    fn link_ref(&self) -> &dyn Link {
        match self {
            Conn::Elm(e) => &**e,
            Conn::Own { link, .. } => &**link,
        }
    }

    /// The ELM327 adapter, when this is one (its monitor mode watches the bus).
    pub fn elm_mut(&mut self) -> Option<&mut Elm> {
        match self {
            Conn::Elm(e) => Some(&mut **e),
            Conn::Own { .. } => None,
        }
    }

    /// How many requests onto the bus brought an answer back on this connection, whoever asked.
    pub fn answered(&self) -> u64 {
        match self {
            Conn::Elm(e) => e.answered,
            Conn::Own { answered, .. } => *answered,
        }
    }

    /// Whether this connection reads the battery's voltage at all: an ELM327 adapter does (ATRV); a SocketCAN interface
    /// does not, so the worker parks on silence alone and never takes a reading for a charger's (ICA-67).
    pub fn reads_battery(&self) -> bool {
        matches!(self, Conn::Elm(_))
    }

    /// The battery measured now: an ELM327 adapter's ATRV, with what went wrong kept (`Elm::read_voltage`: an error when
    /// the adapter could not be asked); Ok(None) on a link that measures nothing.
    pub fn read_voltage(&mut self) -> Result<Option<f64>, ObdError> {
        match self {
            Conn::Elm(e) => e.read_voltage(),
            Conn::Own { link, .. } => Ok(link.voltage()),
        }
    }

    /// `read_voltage`, any failure as None.
    pub fn measure_voltage(&mut self) -> Option<f64> {
        self.read_voltage().ok().flatten()
    }

    /// The battery when the connection was made, for showing: an ELM327 adapter's reading then; None on a link that
    /// measures nothing.
    pub fn voltage_at_connect(&self) -> Option<f64> {
        match self {
            Conn::Elm(e) => e.voltage,
            Conn::Own { .. } => None,
        }
    }

    /// What went onto the bus since the last call (ICA-80's comparison with a listening device): an ELM327 adapter and a
    /// CAN interface (`canlink::CanLink`, ICA-241) keep it, in the same form; a link that keeps none gives none.
    pub fn take_sent(&mut self) -> Vec<(Instant, u32, Vec<u8>)> {
        self.link().take_sent()
    }

    /// Counts an answer that came back on a link of Icarus's own: any module's message (a refusal included), not silence.
    fn count<T>(&mut self, r: &Result<Vec<T>, ObdError>) {
        if let Conn::Own { answered, .. } = self {
            if matches!(r, Ok(a) if !a.is_empty()) || matches!(r, Err(ObdError::Garbled(_))) {
                *answered += 1;
            }
        }
    }
}

impl Link for Conn {
    fn request(&mut self, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        let r = self.link().request(data);
        self.count(&r);
        r
    }
    fn request_counted(&mut self, data: &[u8], frames: usize) -> Result<Vec<Answer>, ObdError> {
        let r = self.link().request_counted(data, frames);
        self.count(&r);
        r
    }
    fn take_asked_again(&mut self) -> usize {
        self.link().take_asked_again()
    }
    fn request_to(&mut self, tx: u32, rx: u32, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        let r = self.link().request_to(tx, rx, data);
        self.count(&r);
        r
    }
    fn probe(&mut self, tx: u32, rx: u32, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        let r = self.link().probe(tx, rx, data);
        self.count(&r);
        r
    }
    fn protocol(&self) -> Protocol {
        self.link_ref().protocol()
    }
    fn adapter(&self) -> String {
        self.link_ref().adapter()
    }
    fn voltage(&mut self) -> Option<f64> {
        self.link().voltage()
    }
    fn wired(&self) -> bool {
        self.link_ref().wired()
    }
    fn stand_in(&self) -> Option<StandIn> {
        self.link_ref().stand_in()
    }
    fn set_ext(&mut self, ext: Option<u8>) -> Result<(), ObdError> {
        self.link().set_ext(ext)
    }
    fn reach(&self) -> Reach {
        self.link_ref().reach()
    }
    fn set_bus(&mut self, bus: Bus) -> Result<(), ObdError> {
        self.link().set_bus(bus)
    }
    fn take_dropped(&mut self) -> Vec<String> {
        self.link().take_dropped()
    }
    fn take_sent(&mut self) -> Vec<(Instant, u32, Vec<u8>)> {
        self.link().take_sent()
    }
    fn take_outcomes(&mut self) -> Vec<icarus_obd::record::Outcome> {
        self.link().take_outcomes()
    }
    fn remember(&mut self, record: &icarus_obd::record::Record) {
        self.link().remember(record)
    }
    fn forget(&mut self, tx: u32, ext: Option<u8>) {
        self.link().forget(tx, ext)
    }
    fn spared(&self) -> usize {
        self.link_ref().spared()
    }
    fn bench_make(&self) -> Option<String> {
        self.link_ref().bench_make()
    }
    fn keep_bench_make(&mut self, make: Option<String>) -> bool {
        self.link().keep_bench_make(make)
    }
    fn obd_on_uds(&self) -> bool {
        self.link_ref().obd_on_uds()
    }
    fn doip_target(&self) -> Option<u16> {
        self.link_ref().doip_target()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ICA-241: the battery reading is derived from the connection held, or from the adapter as written when none is: an
    /// ELM327 adapter reads it (ATRV), a CAN interface does not; and an ELM327 connection still keeps what it sent.
    #[test]
    fn reads_battery_follows_the_connection_and_an_elm327_keeps_what_it_sent() {
        let mut elm = Conn::from(Elm::connect(Box::new(icarus_obd::sim::SimCar::new())).unwrap());
        assert!(elm.reads_battery());
        assert!(
            reads_battery_of(Some(&elm), "can:can0"),
            "the one held decides"
        );
        assert!(
            !elm.take_sent().is_empty(),
            "an ELM327 adapter logs what it sent"
        );
        let bus = icarus_obd::canlink::SimBus::new(icarus_obd::sim::SimCar::new());
        let link = icarus_obd::canlink::CanLink::connect(bus, "vcan0").unwrap();
        let mut own = Conn::Own {
            link: Box::new(link),
            answered: 0,
        };
        assert!(!own.reads_battery());
        assert!(!reads_battery_of(Some(&own), "/dev/ttyUSB0"));
        assert!(
            !own.take_sent().is_empty(),
            "a CAN link logs what it sent too"
        );
        for (spec, reads) in [
            ("", true),
            ("/dev/ttyUSB0@115200", true),
            ("bt:AA:BB:CC:DD:EE:01", true),
            ("sim", true),
            ("can:can0", false),
            ("can0", false),
        ] {
            assert_eq!(reads_battery_of(None, spec), reads, "{spec:?}");
        }
    }
}
