//! Live values out to a dashboard app (ICA-245): Icarus serves its readings over TCP as RealDash CAN frames, for RealDash
//! on a phone or tablet (or a Pi dash) to show. The format is from RealDash's own published protocol description
//! (janimm/RealDash-extras, Unlicense; nothing copied): the 0x44 frame, 16 bytes, `44 33 22 11`, a 32-bit little-endian
//! frame ID, and 8 payload bytes. Each frame here holds four 16-bit signed little-endian values; `xml` writes the channel
//! description file RealDash loads to learn which value is where (`<RealDashCAN version="2">`, engine speed bound to its
//! own input 37, the others as named custom inputs).
//!
//! Read-only both ways. Towards the vehicle: the values are asked with the ordinary service 01 reads (`PIDS`) and this
//! module sends nothing else to a link. Towards the network: the server binds only the address I name (127.0.0.1 unless
//! I name another; `parse_bind`, never 0.0.0.0 on its own), and what a dashboard sends back (RealDash can write frames to
//! a bus) is read and thrown away: nothing a client sends reaches the vehicle. A value the vehicle has not answered keeps
//! the last one it gave; a frame none of whose values has ever been answered is not sent at all, so RealDash shows
//! nothing rather than a false zero (and the description file gives every frame a timeout, so values RealDash stops
//! receiving go offline instead of sticking). At most `MAX_CLIENTS` dashboards are served at once; each has its own
//! writer thread and a small queue, and one that stops reading is dropped, so it never slows the others or the polling.

use crate::j1979;
use crate::link::Link;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};

/// The first frame ID; the rest follow it.
pub const BASE_ID: u32 = 3200;
/// The port when none is named.
pub const DEFAULT_PORT: u16 = 35000;
/// The frame header RealDash's 0x44 frames start with.
pub const HEADER: [u8; 4] = [0x44, 0x33, 0x22, 0x11];

/// One value in a frame: where it comes from and how it is packed (`raw = round(value / scale)`, 16-bit signed).
pub struct Signal {
    pub name: &'static str,
    pub pid: u8,
    /// RealDash's unit name for its automatic conversion, where it has one (`C`, `km/h`).
    pub units: Option<&'static str>,
    pub scale: f64,
}

const fn s(name: &'static str, pid: u8, units: Option<&'static str>, scale: f64) -> Signal {
    Signal {
        name,
        pid,
        units,
        scale,
    }
}

/// The values served, four to a frame, in order: frame `BASE_ID + n` holds `SIGNALS[4n..4n+4]`.
pub const SIGNALS: [Signal; 16] = [
    s("Engine speed", 0x0C, None, 1.0),
    s("Vehicle speed", 0x0D, Some("km/h"), 0.1),
    s("Coolant temperature", 0x05, Some("C"), 0.1),
    s("Intake air temperature", 0x0F, Some("C"), 0.1),
    s("Throttle position", 0x11, None, 0.1),
    s("Engine load", 0x04, None, 0.1),
    s("Manifold pressure", 0x0B, None, 0.1),
    s("Air flow", 0x10, None, 0.01),
    s("Timing advance", 0x0E, None, 0.1),
    s("Module voltage", 0x42, None, 0.001),
    s("Barometric pressure", 0x33, None, 0.1),
    s("Fuel level", 0x2F, None, 0.1),
    s("Short-term fuel trim, bank 1", 0x06, None, 0.1),
    s("Long-term fuel trim, bank 1", 0x07, None, 0.1),
    s("Oil temperature", 0x5C, Some("C"), 0.1),
    s("Accelerator pedal position", 0x49, None, 0.1),
];

/// The PIDs asked for.
pub fn pids() -> Vec<u8> {
    SIGNALS.iter().map(|x| x.pid).collect()
}

/// A frame: header, ID (little-endian) and 8 payload bytes.
pub fn frame(id: u32, data: [u8; 8]) -> [u8; 16] {
    let mut f = [0u8; 16];
    f[..4].copy_from_slice(&HEADER);
    f[4..8].copy_from_slice(&id.to_le_bytes());
    f[8..].copy_from_slice(&data);
    f
}

/// A value packed as RealDash reads it: 16-bit signed, little-endian, clamped.
pub fn pack(value: f64, scale: f64) -> [u8; 2] {
    let raw = (value / scale)
        .round()
        .clamp(i16::MIN as f64, i16::MAX as f64) as i16;
    raw.to_le_bytes()
}

/// The latest value of each signal, as the frames carry them.
#[derive(Clone, Debug, Default)]
pub struct Packer {
    values: [Option<f64>; SIGNALS.len()],
    /// The PIDs the vehicle offers among `SIGNALS` (worked out on the first poll); None until then.
    asked: Option<Vec<u8>>,
}

impl Packer {
    /// Takes the values `get` gives for each PID; one it has none for keeps its last.
    pub fn update(&mut self, get: &dyn Fn(u8) -> Option<f64>) {
        for (v, sig) in self.values.iter_mut().zip(SIGNALS.iter()) {
            if let Some(x) = get(sig.pid).filter(|x| x.is_finite()) {
                *v = Some(x);
            }
        }
    }

    /// The frames to send: `SIGNALS.len() / 4` of them, less any frame none of whose values has been answered yet (a
    /// value in a frame that is not answered yet is 0).
    pub fn frames(&self) -> Vec<[u8; 16]> {
        (0..SIGNALS.len() / 4)
            .filter(|n| self.values[n * 4..n * 4 + 4].iter().any(Option::is_some))
            .map(|n| {
                let mut data = [0u8; 8];
                for k in 0..4 {
                    let i = n * 4 + k;
                    let p = pack(self.values[i].unwrap_or(0.0), SIGNALS[i].scale);
                    data[k * 2..k * 2 + 2].copy_from_slice(&p);
                }
                frame(BASE_ID + n as u32, data)
            })
            .collect()
    }
}

/// Asks the vehicle for every signal it offers once (service 01 reads only) and updates `p`. Which of the PIDs it offers
/// is read once, from the PID 00/20/40 bit maps, on the first call; if that cannot be read, every PID is asked.
pub fn poll(link: &mut dyn Link, p: &mut Packer) -> Result<(), String> {
    if p.asked.is_none() {
        let offered: Vec<u8> = if link.obd_on_uds() {
            vec![]
        } else {
            j1979::supported(link)
                .map(|m| m.into_iter().flat_map(|(_, _, v)| v).collect())
                .unwrap_or_default()
        };
        let mine: Vec<u8> = pids().into_iter().filter(|x| offered.contains(x)).collect();
        p.asked = Some(if mine.is_empty() { pids() } else { mine });
    }
    let asked = p.asked.clone().unwrap_or_default();
    let mut all = vec![];
    for chunk in asked.chunks(j1979::PIDS_PER_REQUEST) {
        all.extend(
            if link.obd_on_uds() {
                crate::j1979_2::read_many(link, chunk)
            } else {
                j1979::read_many(link, chunk)
            }
            .map_err(|e| e.to_string())?,
        );
    }
    p.update(&|pid| {
        all.iter()
            .find(|(q, _)| *q == pid)
            .and_then(|(_, r)| r.iter().find(|x| x.from == "7E8").or(r.first()))
            .map(|x| x.value)
    });
    Ok(())
}

/// How long RealDash waits for a frame before it shows its values as offline, milliseconds.
pub const FRAME_TIMEOUT_MS: u32 = 3000;

/// The channel description file RealDash loads (`RealDashCAN` version 2), little-endian signed 16-bit values. Checked
/// against RealDash's published description-file specification: `signed`, `readOnly` (nothing is written back to the
/// vehicle) and `timeout` are documented `frame` attributes; `targetId="37"` is the engine speed input, and `C` and
/// `km/h` are unit names its conversions know. A value never answered is 0 in its frame, and a frame with no answer yet
/// is not sent (see `Packer::frames`).
pub fn xml() -> String {
    let mut s = String::from(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<RealDashCAN version=\"2\">\n  <frames>\n",
    );
    for n in 0..SIGNALS.len() / 4 {
        s.push_str(&format!(
            "    <frame id=\"{}\" signed=\"true\" readOnly=\"true\" timeout=\"{FRAME_TIMEOUT_MS}\">\n",
            BASE_ID + n as u32
        ));
        for k in 0..4 {
            let sig = &SIGNALS[n * 4 + k];
            let conv = if sig.scale == 1.0 {
                String::new()
            } else {
                format!(" conversion=\"V*{}\"", sig.scale)
            };
            let who = if sig.pid == 0x0C {
                "targetId=\"37\"".to_string()
            } else {
                format!("name=\"{}\"", sig.name)
            };
            let units = sig
                .units
                .map(|u| format!(" units=\"{u}\""))
                .unwrap_or_default();
            s.push_str(&format!(
                "      <value {who}{units} offset=\"{}\" length=\"2\"{conv}></value>\n",
                k * 2
            ));
        }
        s.push_str("    </frame>\n");
    }
    s.push_str("  </frames>\n</RealDashCAN>\n");
    s
}

/// The address to serve on from what I typed: "" is 127.0.0.1 and the default port; "ADDR" or "ADDR:PORT" with an IP
/// address (a host name is not looked up); ":PORT" keeps 127.0.0.1. Anything else is an error.
pub fn parse_bind(s: &str) -> Result<SocketAddr, String> {
    let s = s.trim();
    if s.is_empty() {
        return Ok(SocketAddr::from(([127, 0, 0, 1], DEFAULT_PORT)));
    }
    if let Ok(a) = s.parse::<SocketAddr>() {
        return Ok(a);
    }
    if let Some(port) = s.strip_prefix(':') {
        let port = port
            .parse::<u16>()
            .map_err(|_| format!("{s}: not a port"))?;
        return Ok(SocketAddr::from(([127, 0, 0, 1], port)));
    }
    if let Ok(ip) = s.trim_matches(['[', ']']).parse::<std::net::IpAddr>() {
        return Ok(SocketAddr::new(ip, DEFAULT_PORT));
    }
    Err(format!(
        "{s}: --bind needs an IP address (127.0.0.1, the default, or one I name), with a port after a colon if wanted"
    ))
}

/// The most dashboards served at once; a connection past it is closed at once.
pub const MAX_CLIENTS: usize = 8;
/// Frames waiting for one dashboard before it is dropped as too slow.
const QUEUE: usize = 256;

struct Client {
    tx: SyncSender<Vec<u8>>,
    sock: TcpStream,
    alive: Arc<AtomicBool>,
}

impl Client {
    fn close(&self) {
        self.alive.store(false, Ordering::Relaxed);
        let _ = self.sock.shutdown(std::net::Shutdown::Both);
    }
}

/// The TCP server: dashboards that connect get every frame sent.
pub struct Server {
    clients: Arc<Mutex<Vec<Client>>>,
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
}

impl Server {
    pub fn start(addr: SocketAddr) -> Result<Server, String> {
        let listener = TcpListener::bind(addr).map_err(|e| format!("{addr}: {e}"))?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        let clients: Arc<Mutex<Vec<Client>>> = Arc::default();
        let stop = Arc::new(AtomicBool::new(false));
        let (c, st) = (clients.clone(), stop.clone());
        std::thread::spawn(move || {
            while !st.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((conn, _)) => Self::adopt(&c, conn),
                    Err(_) => std::thread::sleep(std::time::Duration::from_millis(20)),
                }
            }
        });
        Ok(Server {
            clients,
            addr,
            stop,
        })
    }

    /// Takes a new connection: refused (closed) past `MAX_CLIENTS`, else one writer thread and one reader thread for it.
    fn adopt(clients: &Arc<Mutex<Vec<Client>>>, conn: TcpStream) {
        let Ok(mut g) = clients.lock() else { return };
        g.retain(|c| c.alive.load(Ordering::Relaxed));
        if g.len() >= MAX_CLIENTS {
            let _ = conn.shutdown(std::net::Shutdown::Both);
            return;
        }
        let _ = conn.set_nonblocking(false);
        let _ = conn.set_nodelay(true);
        let _ = conn.set_write_timeout(Some(std::time::Duration::from_secs(1)));
        let (Ok(mut rd), Ok(mut wr), Ok(sock)) =
            (conn.try_clone(), conn.try_clone(), conn.try_clone())
        else {
            return;
        };
        let alive = Arc::new(AtomicBool::new(true));
        let (tx, rx) = sync_channel::<Vec<u8>>(QUEUE);
        let a = alive.clone();
        let w_sock = sock.try_clone();
        std::thread::spawn(move || {
            while let Ok(bytes) = rx.recv() {
                if wr.write_all(&bytes).is_err() {
                    a.store(false, Ordering::Relaxed);
                    if let Ok(s) = &w_sock {
                        let _ = s.shutdown(std::net::Shutdown::Both);
                    }
                    break;
                }
            }
        });
        // what a dashboard sends is read and dropped: it never goes anywhere
        let a = alive.clone();
        std::thread::spawn(move || {
            let mut sink = [0u8; 512];
            while matches!(rd.read(&mut sink), Ok(n) if n > 0) {}
            a.store(false, Ordering::Relaxed);
        });
        g.push(Client { tx, sock, alive });
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn clients(&self) -> usize {
        self.clients
            .lock()
            .map(|g| g.iter().filter(|c| c.alive.load(Ordering::Relaxed)).count())
            .unwrap_or(0)
    }

    /// Queues bytes for every dashboard and returns at once; one that has gone, or has stopped reading so its queue is
    /// full, is dropped.
    pub fn send(&self, bytes: &[u8]) {
        if let Ok(mut g) = self.clients.lock() {
            g.retain(|c| {
                let ok = c.alive.load(Ordering::Relaxed)
                    && match c.tx.try_send(bytes.to_vec()) {
                        Ok(()) => true,
                        Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => false,
                    };
                if !ok {
                    c.close();
                }
                ok
            });
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Ok(mut g) = self.clients.lock() {
            for c in g.drain(..) {
                c.close();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_the_0x44_layout() {
        let f = frame(3200, [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(&f[..4], &[0x44, 0x33, 0x22, 0x11]);
        assert_eq!(u32::from_le_bytes(f[4..8].try_into().unwrap()), 3200);
        assert_eq!(&f[8..], &[1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(f.len(), 16);
    }

    #[test]
    fn values_pack_signed_little_endian_and_clamp() {
        assert_eq!(pack(2500.0, 1.0), 2500i16.to_le_bytes());
        assert_eq!(pack(-12.3, 0.1), (-123i16).to_le_bytes());
        assert_eq!(pack(1e9, 1.0), i16::MAX.to_le_bytes());
        let mut p = Packer::default();
        p.update(&|pid| (pid == 0x0C).then_some(3000.0));
        p.update(&|pid| (pid == 0x0D).then_some(88.8));
        // a value not answered keeps its last
        p.update(&|_| None);
        let f = p.frames();
        // frames none of whose values was ever answered are not sent
        assert_eq!(f.len(), 1);
        assert_eq!(&f[0][8..10], &3000i16.to_le_bytes());
        assert_eq!(&f[0][10..12], &888i16.to_le_bytes());
        // a value in a sent frame not answered yet is 0
        assert_eq!(&f[0][12..], &[0u8; 4]);
        assert!(Packer::default().frames().is_empty());
    }

    #[test]
    fn the_channel_file_matches_the_checked_golden_file_and_only_documented_attributes() {
        let x = xml();
        assert_eq!(x, include_str!("realdash_channels.xml"));
        let doc = roxmltree::Document::parse(&x).unwrap();
        let frame_attrs = ["id", "signed", "readOnly", "timeout"];
        let value_attrs = [
            "targetId",
            "name",
            "units",
            "offset",
            "length",
            "conversion",
        ];
        let mut values = 0;
        for n in doc.descendants().filter(|n| n.is_element()) {
            let (allowed, kind): (&[&str], _) = match n.tag_name().name() {
                "frame" => (&frame_attrs, "frame"),
                "value" => (&value_attrs, "value"),
                _ => continue,
            };
            for a in n.attributes() {
                assert!(allowed.contains(&a.name()), "{kind} attribute {}", a.name());
            }
            if kind == "value" {
                values += 1;
                // a value is bound by a RealDash input (targetId) or a name, never both or neither
                assert!(n.has_attribute("targetId") != n.has_attribute("name"));
                assert!(matches!(
                    n.attribute("units"),
                    None | Some("C") | Some("km/h")
                ));
                assert_eq!(n.attribute("length"), Some("2"));
            }
        }
        assert_eq!(values, SIGNALS.len());
        // offsets within a frame are 0, 2, 4, 6 and the ids run from the base
        let ids: Vec<&str> = doc
            .descendants()
            .filter(|n| n.has_tag_name("frame"))
            .filter_map(|n| n.attribute("id"))
            .collect();
        assert_eq!(ids, ["3200", "3201", "3202", "3203"]);
    }

    #[test]
    fn at_most_max_clients_are_served_and_the_rest_are_closed() {
        let server = Server::start("127.0.0.1:0".parse().unwrap()).unwrap();
        let conns: Vec<TcpStream> = (0..MAX_CLIENTS + 4)
            .map(|_| TcpStream::connect(server.local_addr()).unwrap())
            .collect();
        for _ in 0..200 {
            if server.clients() == MAX_CLIENTS {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
        assert_eq!(server.clients(), MAX_CLIENTS);
        // the ones past the cap see the connection closed
        let mut closed = 0;
        for mut c in conns {
            c.set_read_timeout(Some(std::time::Duration::from_millis(300)))
                .unwrap();
            let mut b = [0u8; 1];
            if matches!(c.read(&mut b), Ok(0)) {
                closed += 1;
            }
        }
        assert_eq!(closed, 4);
    }

    #[test]
    fn a_dashboard_that_stops_reading_is_dropped_and_never_holds_up_the_others() {
        let server = Server::start("127.0.0.1:0".parse().unwrap()).unwrap();
        let _stalled = TcpStream::connect(server.local_addr()).unwrap();
        let mut good = TcpStream::connect(server.local_addr()).unwrap();
        good.set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        for _ in 0..200 {
            if server.clients() == 2 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(server.clients(), 2);
        let reader = std::thread::spawn(move || {
            let mut total = 0usize;
            let mut buf = [0u8; 65536];
            while total < 4_000_000 {
                match good.read(&mut buf) {
                    Ok(n) if n > 0 => total += n,
                    _ => break,
                }
            }
            (total, good)
        });
        let big = [7u8; 16 * 1024];
        let t0 = std::time::Instant::now();
        for _ in 0..244 {
            server.send(&big);
        }
        // sending only queues: it does not wait for any dashboard
        assert!(t0.elapsed() < std::time::Duration::from_millis(500));
        // the good dashboard stays connected until the check: it is handed back, not dropped with its thread
        let (total, _good) = reader.join().unwrap();
        assert!(total > 1_000_000, "{total}");
        assert_eq!(server.clients(), 1);
    }

    #[test]
    fn only_the_pids_the_vehicle_offers_are_asked_once_known() {
        use crate::elm::Elm;
        use crate::sim::recording::Recorder;
        use crate::sim::SimCar;
        let (rec, sent) = Recorder::new(SimCar::new());
        let mut elm = Elm::connect(Box::new(rec)).unwrap();
        let mut p = Packer::default();
        poll(&mut elm, &mut p).unwrap();
        let asked = p.asked.clone().unwrap();
        assert!(!asked.is_empty() && asked.len() <= SIGNALS.len());
        // later polls send no PID 00/20/40 support request, and none for a PID not offered
        sent.lock().unwrap().clear();
        poll(&mut elm, &mut p).unwrap();
        let reqs: Vec<String> = sent
            .lock()
            .unwrap()
            .iter()
            .map(|l| l.trim_end_matches('\r').to_string())
            .filter(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_hexdigit()))
            .collect();
        assert!(!reqs.is_empty());
        for r in &reqs {
            assert!(r.starts_with("01"), "{r}");
            for pair in r.as_bytes()[2..].chunks(2) {
                let pid = u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap();
                assert!(asked.contains(&pid), "asked for {pid:02X}, not offered");
            }
        }
    }

    #[test]
    fn the_signals_are_real_pids_and_the_description_matches_the_frames() {
        for sig in &SIGNALS {
            assert!(j1979::pid(sig.pid).is_some(), "{}", sig.name);
        }
        let x = xml();
        assert!(x.contains("<RealDashCAN version=\"2\">"));
        assert!(x.contains("frame id=\"3203\""));
        assert!(x.contains("targetId=\"37\" offset=\"0\" length=\"2\""));
        assert!(x.contains(
            "name=\"Vehicle speed\" units=\"km/h\" offset=\"2\" length=\"2\" conversion=\"V*0.1\""
        ));
        assert_eq!(x.matches("<value ").count(), SIGNALS.len());
    }

    #[test]
    fn the_address_is_loopback_unless_i_name_another() {
        assert_eq!(parse_bind("").unwrap().to_string(), "127.0.0.1:35000");
        assert_eq!(parse_bind(":4000").unwrap().to_string(), "127.0.0.1:4000");
        assert_eq!(parse_bind("127.0.0.1:1234").unwrap().port(), 1234);
        assert_eq!(
            parse_bind("192.0.2.7").unwrap().to_string(),
            "192.0.2.7:35000"
        );
        assert_eq!(parse_bind("0.0.0.0:9").unwrap().to_string(), "0.0.0.0:9");
        assert!(parse_bind("dashboard.local").is_err());
        assert!(parse_bind(":port").is_err());
    }

    #[test]
    fn a_simulated_drive_reaches_a_dashboard_and_only_reads_go_to_the_vehicle() {
        use crate::elm::Elm;
        use crate::sim::recording::Recorder;
        use crate::sim::SimCar;
        let (rec, sent) = Recorder::new(SimCar::new());
        let mut elm = Elm::connect(Box::new(rec)).unwrap();
        sent.lock().unwrap().clear();
        let server = Server::start("127.0.0.1:0".parse().unwrap()).unwrap();
        let mut dash = TcpStream::connect(server.local_addr()).unwrap();
        dash.set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .unwrap();
        for _ in 0..200 {
            if server.clients() == 1 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(server.clients(), 1);
        // the dashboard writes a frame back, as RealDash can: it goes nowhere
        dash.write_all(&frame(BASE_ID, [9; 8])).unwrap();
        let mut p = Packer::default();
        poll(&mut elm, &mut p).unwrap();
        for f in p.frames() {
            server.send(&f);
        }
        let frames = p.frames();
        assert!(!frames.is_empty());
        let mut got = vec![0u8; 16 * frames.len()];
        dash.read_exact(&mut got).unwrap();
        for (n, f) in got.chunks(16).enumerate() {
            assert_eq!(&f[..4], &HEADER);
            assert_eq!(
                u32::from_le_bytes(f[4..8].try_into().unwrap()),
                BASE_ID + n as u32
            );
        }
        // engine speed in the frame is what the simulated vehicle answers to 01 0C
        let rpm = j1979::read(&mut elm, 0x0C).unwrap()[0].value;
        let packed = i16::from_le_bytes([got[8], got[9]]) as f64;
        assert!(
            packed > 0.0 && (packed - rpm).abs() < 50.0,
            "{packed} vs {rpm}"
        );
        // the vehicle was sent reads only, none because of the network traffic
        let requests: Vec<String> = sent
            .lock()
            .unwrap()
            .iter()
            .map(|l| l.trim_end_matches('\r').to_string())
            .filter(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_hexdigit()))
            .collect();
        assert!(!requests.is_empty());
        assert!(requests.iter().all(|r| r.starts_with("01")), "{requests:?}");
        // nothing the network did (a client's writes, the sends) put anything on the link
        let after_send = sent.lock().unwrap().len();
        server.send(&[0u8; 16]);
        dash.write_all(&frame(BASE_ID + 1, [0xFF; 8])).unwrap();
        dash.write_all(b"ATZ\r010C\r").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert_eq!(sent.lock().unwrap().len(), after_send);
        // and no AT command was ever sent while polling
        assert!(sent
            .lock()
            .unwrap()
            .iter()
            .all(|l| !l.trim_start().to_ascii_uppercase().starts_with("AT")));
    }
}
