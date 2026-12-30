//! GPS: the NMEA 0183 sentences every GPS receiver speaks (a USB receiver such as a u-blox stick, `/dev/ttyACM0`; a
//! Bluetooth one, `bt:...`; a phone app that shares its GPS over the network, `tcp:HOST:PORT`, or over the USB tether,
//! `phone[:PORT]`; or `sim`), read for three things: the speedometer check (GPS speed against the vehicle's own, at a
//! steady speed), diagnosing a receiver or antenna (satellites seen and used, each one's signal strength, the fix and its
//! precision), and positions, elevation and GPS speed in recordings (`Follower`). Positions stay on this computer:
//! nothing here sends anything to a source (a phone's stream is only read) or sends a position anywhere, and only a
//! recording, or a CSV named by hand, writes them to a file.
//!
//! `phone` finds the phone itself (ICA-234): USB tethering makes the phone this computer's gateway on a USB network
//! interface, so the gateway's address is read from the routing table (`/proc/net/route`, through `tether_in`, which a
//! test gives routing-table text written for it), taken only on an interface whose driver is a tether's
//! (`TETHER_DRIVERS`, read from sysfs by `net_driver_in`; never a router's default route), and the phone's NMEA stream is
//! read from it over TCP on `PHONE_PORT` unless another port is named.
//!
//! `listen[:PORT]` turns that around (ICA-242, `listen.rs`): for a phone app that only connects out or sends datagrams,
//! Icarus waits on this laptop's own address on the iPhone's USB tether, over TCP and UDP on the same port at once, lets
//! in only the phone itself, and reads it the same way.
//!
//! Written for Icarus from the published sentence layouts; Knio/pynmea2 (MIT) was the reference for which fields each
//! sentence has. Every sentence's checksum is checked; one that does not add up is dropped, never half-read. Talker IDs
//! (GP GPS, GL GLONASS, GA Galileo, GB/BD BeiDou, GQ QZSS, GN combined) are all read.

mod listen;
pub use listen::{
    here_in, iface_v4, listen_port, listen_said, listen_tether_in, nmea_line, still_on_iface,
    tether_here, Here, Listener, Lookup, Missing as ListenMissing, Proto as ListenProto,
    State as ListenState, StillThere, IDLE, LISTEN_DRIVERS, LISTEN_PORT, MAX_DATAGRAM, MAX_LINE,
    REPLACE_AFTER, RETRY,
};

use crate::port::{Port, Target};
use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::path::Path;
use std::time::{Duration, Instant};

/// One satellite as GSV reports it.
#[derive(Clone, Debug, PartialEq)]
pub struct Sat {
    /// "GPS", "GLONASS", "Galileo", "BeiDou", "QZSS".
    pub system: &'static str,
    pub prn: u16,
    pub elevation: Option<u8>,
    pub azimuth: Option<u16>,
    /// Signal to noise, dB-Hz: under ~25 is weak, 30-45 is normal under open sky; None: seen in the almanac, not received.
    pub snr: Option<u8>,
}

/// What the receiver says now, built up from its sentences.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fix {
    /// RMC's status: A (valid) or V (no fix).
    pub valid: bool,
    /// GGA's quality: 0 none, 1 GPS, 2 differential, 4/5 RTK, 6 dead reckoning.
    pub quality: Option<u8>,
    /// GSA's mode: 1 none, 2 2D, 3 3D.
    pub mode: Option<u8>,
    pub lat: Option<f64>,
    pub lon: Option<f64>,
    pub altitude_m: Option<f64>,
    /// Over the ground, km/h (RMC's knots converted, or VTG's km/h).
    pub speed_kmh: Option<f64>,
    pub course: Option<f64>,
    /// "hhmmss" UTC and "ddmmyy", as the receiver gives them.
    pub time_utc: Option<String>,
    pub date: Option<String>,
    pub used: Option<u8>,
    pub hdop: Option<f64>,
    pub pdop: Option<f64>,
    pub vdop: Option<f64>,
    /// Satellites in view, by (system, PRN).
    pub sats: BTreeMap<(&'static str, u16), Sat>,
    /// Sentences read, and dropped (bad checksum or unreadable).
    pub sentences: u64,
    pub dropped: u64,
}

fn system_of(talker: &str) -> &'static str {
    match talker {
        "GL" => "GLONASS",
        "GA" => "Galileo",
        "GB" | "BD" => "BeiDou",
        "GQ" => "QZSS",
        "GI" => "NavIC",
        _ => "GPS",
    }
}

/// The fields of one sentence (`$GPRMC,...*hh`), after its checksum is checked: (talker, type, fields).
pub fn split(line: &str) -> Result<(String, String, Vec<String>), String> {
    let line = line.trim();
    let body = line
        .strip_prefix('$')
        .or_else(|| line.strip_prefix('!'))
        .ok_or("not an NMEA sentence")?;
    let (data, sum) = body.rsplit_once('*').ok_or("no checksum")?;
    // exactly two hex digits: from_str_radix alone would take a sign ("+5"), and a trim a space ("* 5")
    if sum.len() != 2 || !sum.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("bad checksum digits".into());
    }
    let want = u8::from_str_radix(sum, 16).map_err(|_| "bad checksum digits")?;
    let got = data.bytes().fold(0u8, |a, b| a ^ b);
    if got != want {
        return Err(format!("checksum {got:02X}, sentence says {want:02X}"));
    }
    let mut f = data.split(',');
    let head = f.next().unwrap_or("");
    if head.len() < 5 || !head.is_ascii() {
        return Err("no sentence type".into());
    }
    let (talker, kind) = if let Some(own) = head.strip_prefix('P') {
        ("P".to_string(), own.to_string()) // a maker's own sentence
    } else {
        (head[..2].to_string(), head[2..].to_string())
    };
    Ok((talker, kind, f.map(str::to_string).collect()))
}

/// ddmm.mmmm (or dddmm.mmmm) and a hemisphere as degrees.
fn coord(v: &str, hemi: &str) -> Option<f64> {
    let x: f64 = v.parse().ok()?;
    let deg = (x / 100.0).trunc();
    let d = deg + (x - deg * 100.0) / 60.0;
    match hemi {
        "N" | "E" => Some(d),
        "S" | "W" => Some(-d),
        _ => None,
    }
}

fn num<T: std::str::FromStr>(f: &[String], i: usize) -> Option<T> {
    f.get(i).and_then(|s| s.trim().parse().ok())
}

impl Fix {
    /// Reads one sentence into the fix; Err when it was dropped.
    pub fn feed(&mut self, line: &str) -> Result<(), String> {
        let (talker, kind, f) = match split(line) {
            Ok(x) => x,
            Err(e) => {
                self.dropped += 1;
                return Err(e);
            }
        };
        self.sentences += 1;
        match kind.as_str() {
            "RMC" => {
                self.time_utc = f
                    .first()
                    .filter(|t| !t.is_empty())
                    .map(|t| t[..t.len().min(6)].to_string());
                self.valid = f.get(1).map(String::as_str) == Some("A");
                if self.valid {
                    self.lat = coord(f.get(2).map_or("", |s| s), f.get(3).map_or("", |s| s));
                    self.lon = coord(f.get(4).map_or("", |s| s), f.get(5).map_or("", |s| s));
                    // a negative speed or course is the phone's "not known" (-1), never a reading (ICA-250)
                    self.speed_kmh = num::<f64>(&f, 6).filter(|k| *k >= 0.0).map(|k| k * 1.852);
                    self.course = num::<f64>(&f, 7).filter(|c| *c >= 0.0);
                }
                self.date = f.get(8).filter(|d| d.len() == 6).cloned();
            }
            "VTG" => {
                // the km/h field is the one before "K"
                if let Some(i) = f.iter().position(|x| x == "K") {
                    if let Some(v) = i.checked_sub(1).and_then(|j| num::<f64>(&f, j)) {
                        if self.valid {
                            self.speed_kmh = (v >= 0.0).then_some(v);
                        }
                    }
                }
            }
            "GGA" => {
                self.quality = num(&f, 5);
                self.used = num(&f, 6);
                self.hdop = num(&f, 7);
                if self.quality.is_some_and(|q| q > 0) {
                    self.lat =
                        coord(f.get(1).map_or("", |s| s), f.get(2).map_or("", |s| s)).or(self.lat);
                    self.lon =
                        coord(f.get(3).map_or("", |s| s), f.get(4).map_or("", |s| s)).or(self.lon);
                    self.altitude_m = num(&f, 8);
                }
            }
            "GSA" => {
                self.mode = num(&f, 1);
                self.pdop = num(&f, 14);
                self.hdop = num(&f, 15).or(self.hdop);
                self.vdop = f
                    .get(16)
                    .and_then(|v| v.split('*').next())
                    .and_then(|v| v.trim().parse().ok());
            }
            "GSV" => {
                let system = system_of(&talker);
                if num::<u8>(&f, 1) == Some(1) {
                    // the first of a group: that system's list starts over
                    self.sats.retain(|(s, _), _| *s != system);
                }
                // groups of four; NMEA 4.10 adds a signal ID at the end, which is no satellite
                for c in f.get(3..).unwrap_or(&[]).chunks(4).filter(|c| c.len() == 4) {
                    let Some(prn) = c.first().and_then(|p| p.trim().parse::<u16>().ok()) else {
                        continue;
                    };
                    let field = |i: usize| c.get(i).map(|s| s.trim()).filter(|s| !s.is_empty());
                    self.sats.insert(
                        (system, prn),
                        Sat {
                            system,
                            prn,
                            elevation: field(1).and_then(|s| s.parse().ok()),
                            azimuth: field(2).and_then(|s| s.parse().ok()),
                            snr: field(3).and_then(|s| s.parse().ok()),
                        },
                    );
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Satellites with a signal, and the strongest one's dB-Hz.
    pub fn heard(&self) -> (usize, Option<u8>) {
        let snrs: Vec<u8> = self
            .sats
            .values()
            .filter_map(|s| s.snr)
            .filter(|s| *s > 0)
            .collect();
        (snrs.len(), snrs.iter().max().copied())
    }

    /// "3D fix, 9 satellites used, HDOP 0.9" or "no fix".
    pub fn summary(&self) -> String {
        if !self.valid && !self.quality.is_some_and(|q| q > 0) {
            return "no fix".into();
        }
        let kind = match self.mode {
            Some(3) => "3D fix",
            Some(2) => "2D fix (height unknown)",
            _ => "fix",
        };
        let mut s = kind.to_string();
        if let Some(u) = self.used {
            s += &format!(", {u} satellites used");
        }
        if let Some(h) = self.hdop {
            s += &format!(", HDOP {h:.1}");
        }
        s
    }

    /// What the readings say about the receiver and its antenna, in words, after `seconds` of listening.
    pub fn diagnose(&self, seconds: f64) -> Vec<String> {
        let mut out = Vec::new();
        if self.sentences == 0 {
            out.push(if self.dropped > 0 {
                "Only garbled sentences: the baud rate is probably wrong (most receivers use 9600; some 4800 or 115200: \
                 add @9600 to the device)."
                    .into()
            } else {
                "No NMEA sentences at all: wrong device, the receiver is not powered, or it speaks a binary protocol \
                 only (switch it to NMEA)."
                    .into()
            });
            return out;
        }
        if self.dropped * 10 > self.sentences {
            out.push(format!(
                "{} of {} sentences had bad checksums: a loose connection, interference on the cable, or a wrong baud rate.",
                self.dropped,
                self.sentences + self.dropped
            ));
        }
        let (heard, best) = self.heard();
        let fixed = self.valid || self.quality.is_some_and(|q| q > 0);
        match (fixed, heard, best) {
            (false, 0, _) if seconds >= 60.0 => out.push(
                "No satellite heard in a minute: the antenna is disconnected or broken, its cable is damaged, or it has \
                 no view of the sky (a metal roof, a metallized windshield, a garage)."
                    .into(),
            ),
            (false, 0, _) => out.push(
                "No satellite heard yet: a receiver starting cold can take up to a minute; keep listening (--seconds 90)."
                    .into(),
            ),
            (false, _, Some(b)) if b < 25 => out.push(format!(
                "{heard} satellites heard but all weak (best {b} dB-Hz): an antenna problem (cable, connector, a passive \
                 antenna where an active one belongs) or a poor view of the sky."
            )),
            (false, _, _) => out.push(format!(
                "{heard} satellites heard with usable signals, no fix yet: still acquiring (give it a minute), or too few \
                 above the horizon here."
            )),
            (true, _, _) => {
                if self.mode == Some(2) {
                    out.push("A 2D fix only: too few satellites for height; open sky helps.".into());
                }
                match self.hdop {
                    Some(h) if h > 5.0 => out.push(format!(
                        "HDOP {h:.1}: poor geometry or reception, positions may be off by tens of meters."
                    )),
                    Some(h) if h > 2.0 => out.push(format!("HDOP {h:.1}: fair; speeds are fine, positions a little loose.")),
                    Some(_) => out.push("Good fix: positions and speed can be trusted.".into()),
                    None => {}
                }
                if let Some(b) = best.filter(|b| *b < 30) {
                    out.push(format!(
                        "The strongest signal is only {b} dB-Hz (30-45 is normal under open sky): check the antenna \
                         and its cable."
                    ));
                }
            }
        }
        out
    }
}

/// A source of NMEA lines: a receiver, a network stream, or the simulated one.
pub enum Source {
    Port(Box<dyn Port>, Vec<u8>),
    Sim(SimGps),
    /// Waiting for the phone to connect or send in, over TCP and UDP (`listen[:PORT]`, ICA-242).
    Listen(Box<Listener>),
}

impl Source {
    /// `sim`, `/dev/ttyACM0[@baud]` (9600 unless given), `bt:AA:BB:CC:DD:EE:FF[#channel]`, `tcp:host:port`,
    /// `phone[:port]` (a phone on the USB tether: `open_said`) or `listen[:port]` (the phone connects to this laptop on
    /// the USB tether).
    pub fn open(spec: &str) -> Result<Source, String> {
        Self::open_said(spec).map(|(s, _)| s)
    }

    /// `open`, and the source in words: the spec as given, or for `phone` which interface and address it was found at
    /// ("phone on the tether (usb0, a USB tether interface; 192.0.2.1:10110)").
    pub fn open_said(spec: &str) -> Result<(Source, String), String> {
        let spec = spec.trim();
        if spec == "sim" {
            return Ok((Source::Sim(SimGps::new()), spec.to_string()));
        }
        if let Some(port) = listen_port(spec) {
            // ICA-242: opens even with no tether yet: it says it waits, and looks again on its schedule
            let mut l = Listener::new(port?, Box::new(tether_here), Box::new(still_on_iface));
            l.tick();
            let said = listen_said(&l.state());
            return Ok((Source::Listen(Box::new(l)), said));
        }
        if let Some(port) = phone_port(spec) {
            let port = port?;
            let route = std::fs::read_to_string("/proc/net/route")
                .map_err(|e| format!("the routing table could not be read ({e})"))?;
            let class_net = Path::new("/sys/class/net");
            let t = tether_in(&route, &|i| net_driver_in(class_net, i))?;
            return open_phone(&t, port, PHONE_LIMIT).map(|s| (s, t.said(port)));
        }
        if let Some(hostport) = spec.strip_prefix("tcp:") {
            return open_tcp(hostport, PHONE_LIMIT).map(|s| (s, spec.to_string()));
        }
        let port = spec.starts_with('/') || crate::port::com_port(spec).is_some();
        let full = if port && !spec.contains('@') {
            format!("{spec}@9600")
        } else {
            spec.to_string()
        };
        let t = Target::parse(&full).map_err(|e| e.replace("adapter", "GPS source"))?;
        let p = t.open().map_err(|e| format!("{full}: {e}"))?;
        Ok((Source::Port(p, Vec::new()), spec.to_string()))
    }

    /// Where a listening source is (waiting, connected and from where), in words; None for any other source.
    pub fn status(&self) -> Option<String> {
        match self {
            Source::Listen(l) => Some(listen_said(&l.state())),
            _ => None,
        }
    }

    /// A listening source's state, shared, so it can be followed from another thread; None for any other source.
    pub fn listening(&self) -> Option<std::sync::Arc<std::sync::Mutex<ListenState>>> {
        match self {
            Source::Listen(l) => Some(l.state_handle()),
            _ => None,
        }
    }

    /// The next complete line, waiting up to `timeout`.
    pub fn line(&mut self, timeout: Duration) -> Result<Option<String>, String> {
        match self {
            Source::Listen(l) => Ok(l.line(timeout)),
            Source::Sim(s) => {
                // one set of sentences a second, as a receiver sends them
                let gap = Duration::from_millis(1000 / s.cycle.len() as u64);
                if timeout < gap {
                    std::thread::sleep(timeout);
                    return Ok(None);
                }
                std::thread::sleep(gap);
                Ok(Some(s.next_line()))
            }
            Source::Port(p, buf) => {
                let until = Instant::now() + timeout;
                loop {
                    if let Some(i) = buf.iter().position(|b| *b == b'\n') {
                        let l: Vec<u8> = buf.drain(..=i).collect();
                        return Ok(Some(String::from_utf8_lossy(&l).trim().to_string()));
                    }
                    if buf.len() > 4096 {
                        buf.clear(); // no line ending in 4 KB: not NMEA
                    }
                    let left = until.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return Ok(None);
                    }
                    let mut b = [0u8; 512];
                    let n = p.recv(&mut b, left).map_err(|e| e.to_string())?;
                    buf.extend_from_slice(&b[..n]);
                }
            }
        }
    }
}

/// The port a phone's GPS stream is read from when none is named (`phone`): 10110, the port IANA lists for NMEA 0183
/// navigational data. A phone app that shares on another port is named with it (`phone:PORT`).
pub const PHONE_PORT: u16 = 10110;

/// How long the phone has to take the connection.
pub const PHONE_LIMIT: Duration = Duration::from_secs(5);

/// The port of a `phone` or `phone:PORT` source (None: not a phone source).
pub fn phone_port(spec: &str) -> Option<Result<u16, String>> {
    let spec = spec.trim();
    if spec == "phone" {
        return Some(Ok(PHONE_PORT));
    }
    let p = spec.strip_prefix("phone:")?;
    Some(
        p.parse::<u16>()
            .ok()
            .filter(|p| *p > 0)
            .ok_or_else(|| format!("phone:{p}: the port is a number from 1 to 65535")),
    )
}

/// Where a tethered phone was found: this computer's interface toward it, the interface's driver, and the phone's
/// address there (the gateway).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tether {
    pub iface: String,
    pub driver: String,
    pub gateway: Ipv4Addr,
}

impl Tether {
    /// "phone on the tether (usb0, driver rndis_host; 192.0.2.1:10110)".
    pub fn said(&self, port: u16) -> String {
        format!(
            "phone on the tether ({}, driver {}; {}:{port})",
            self.iface, self.driver, self.gateway
        )
    }
}

/// The drivers Linux gives a phone's USB tether: an iPhone's (`ipheth`), and the ones Android phones use (RNDIS, and
/// the USB communications classes NCM and ECM). A USB Ethernet adapter or a dock may use the last two as well, so a
/// tether is also asked to have a gateway, and the phone source says which interface it took.
pub const TETHER_DRIVERS: [&str; 4] = ["ipheth", "rndis_host", "cdc_ncm", "cdc_ether"];

/// The driver of network interface `iface`, from sysfs (`class_net` is `/sys/class/net`; a test gives a tree of its
/// own): the name its `device/driver` link leads to.
pub fn net_driver_in(class_net: &Path, iface: &str) -> Option<String> {
    if iface.is_empty() || iface.contains('/') || iface.starts_with('.') {
        return None;
    }
    let to = std::fs::read_link(class_net.join(iface).join("device/driver")).ok()?;
    Some(to.file_name()?.to_string_lossy().into_owned())
}

/// The tethered phone from the routing table's text (`/proc/net/route`) and each interface's driver (`driver`): the
/// gateway of an interface whose driver is a tether's (`TETHER_DRIVERS`), its default route first, then the lowest
/// metric. Never another interface's gateway (a router, a public Wi-Fi): with no tether, why in words.
pub fn tether_in(route: &str, driver: &dyn Fn(&str) -> Option<String>) -> Result<Tether, String> {
    // (default route first, metric, the tether)
    let mut best: Option<((bool, u32), Tether)> = None;
    for line in route.lines().skip(1) {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 7 {
            continue;
        }
        let (Ok(dest), Ok(gw), Ok(flags), Ok(metric)) = (
            u32::from_str_radix(f[1], 16),
            u32::from_str_radix(f[2], 16),
            u32::from_str_radix(f[3], 16),
            f[6].parse::<u32>(),
        ) else {
            continue;
        };
        // RTF_UP and RTF_GATEWAY; the kernel writes an address as the number its four bytes make in this machine's order
        if flags & 0x3 != 0x3 || gw == 0 {
            continue;
        }
        let Some(d) = driver(f[0]).filter(|d| TETHER_DRIVERS.contains(&d.as_str())) else {
            continue;
        };
        let key = (dest != 0, metric);
        let t = Tether {
            iface: f[0].to_string(),
            driver: d,
            gateway: Ipv4Addr::from(gw.to_ne_bytes()),
        };
        if best.as_ref().is_none_or(|b| key < b.0) {
            best = Some((key, t));
        }
    }
    best.map(|b| b.1).ok_or_else(|| {
        "not tethered: no USB tether interface (an iPhone's or an Android phone's) has a gateway in the routing table \
         (turn USB tethering on in the phone's settings, with its cable plugged in)"
            .to_string()
    })
}

/// A GPS shared over the network at `hostport` (`tcp:HOST:PORT`), connected to within `limit`, with words of its own
/// when nothing answers (an adapter's speak of its Wi-Fi network).
fn open_tcp(hostport: &str, limit: Duration) -> Result<Source, String> {
    use std::net::ToSocketAddrs;
    let addrs: Vec<std::net::SocketAddr> = hostport
        .to_socket_addrs()
        .map_err(|e| format!("tcp:{hostport}: {e}"))?
        .collect();
    let mut last = None;
    for a in &addrs {
        match std::net::TcpStream::connect_timeout(a, limit) {
            Ok(s) => {
                return Ok(Source::Port(
                    Box::new(crate::port::TcpPort::new(s)),
                    Vec::new(),
                ))
            }
            Err(e) => last = Some(e),
        }
    }
    let why = last.map_or("it names no address".to_string(), |e| e.to_string());
    Err(format!(
        "could not reach the GPS at {hostport} ({why}): is the device sharing its GPS reachable from this computer, \
         with its sharing on and on that port?"
    ))
}

/// The phone's GPS stream at `t`'s gateway on `port`, connected to within `limit`. When nothing answers, why in plain
/// words: no GPS-sharing app running on the phone, the app on another port, or the phone not tethered.
pub fn open_phone(t: &Tether, port: u16, limit: Duration) -> Result<Source, String> {
    let at = std::net::SocketAddr::from((t.gateway, port));
    match std::net::TcpStream::connect_timeout(&at, limit) {
        Ok(s) => Ok(Source::Port(
            Box::new(crate::port::TcpPort::new(s)),
            Vec::new(),
        )),
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => Err(format!(
            "the phone at {at} (on {}) answered, but nothing takes connections on port {port}: no app sharing its \
             GPS is running on the phone, or the app shares on another port (phone:PORT)",
            t.iface
        )),
        Err(e) => Err(format!(
            "nothing answered at {at} (on {}) within {} s ({e}): the phone may not be tethered over USB, or no app \
             sharing its GPS is running on it",
            t.iface,
            limit.as_secs()
        )),
    }
}

/// Listens for `seconds` and returns what the receiver said.
pub fn listen(src: &mut Source, seconds: f64) -> Result<Fix, String> {
    let mut fix = Fix::default();
    let until = Instant::now() + Duration::from_secs_f64(seconds);
    while Instant::now() < until {
        match src.line(until.saturating_duration_since(Instant::now()))? {
            Some(l) if !l.is_empty() => {
                let _ = fix.feed(&l);
            }
            _ => {}
        }
    }
    Ok(fix)
}

/// The GPS columns a recording gets when it is made with a GPS (`Follower`): latitude and longitude in degrees, speed,
/// and elevation (the height above mean sea level a GGA sentence gives, in meters as every value in the file is metric).
pub const COLUMNS: [&str; 4] = [
    "GPS latitude [°]",
    "GPS longitude [°]",
    "GPS speed [km/h]",
    "GPS elevation [m]",
];

/// The column of an elevation ESTIMATED from the vehicle's barometric pressure (PID 33, ICA-243): its own column, never
/// the GPS elevation's and never a replacement for it.
pub const BARO_ELEVATION_COLUMN: &str = "Elevation from barometric pressure (estimated) [m]";

/// Elevation in meters from an absolute pressure in kPa, by the standard atmosphere: h = 44330 x (1 - (P/101.325)^0.1903).
/// An estimate only: the weather moves the pressure by a few hundred feet either way. None for a pressure that is not
/// a reading (zero, negative, not a number).
pub fn elevation_from_pressure_m(kpa: f64) -> Option<f64> {
    (kpa.is_finite() && kpa > 0.0).then(|| 44330.0 * (1.0 - (kpa / 101.325).powf(0.1903)))
}

/// A GPS cell as a file holds it: `COLUMNS[i]`'s value with its decimals (six for a coordinate, a tenth of a meter for
/// elevation, two for speed).
pub fn cell_text(i: usize, v: f64) -> String {
    match i {
        0 | 1 => format!("{v:.6}"),
        3 => format!("{v:.1}"),
        _ => format!("{v:.2}"),
    }
}

/// A receiver followed in the background while a drive is recorded: the latest fix, kept by a thread that opens the
/// source itself and reads it until the follower is dropped. A fix older than three seconds counts as none, so a lost
/// receiver leaves empty cells, not a stale position.
pub struct Follower {
    latest: std::sync::Arc<std::sync::Mutex<(Fix, Option<Instant>)>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// The source in words (`Source::open_said`), as it opened.
    pub said: String,
    /// A listening source's state as it is now (ICA-242).
    listening: Option<std::sync::Arc<std::sync::Mutex<ListenState>>>,
}

impl Follower {
    /// Opens `spec` (as `Source::open`) on a thread of its own; an error opening it comes back here.
    pub fn start(spec: &str) -> Result<Follower, String> {
        let open = spec.to_string();
        Self::start_with(spec, move || Source::open_said(&open))
    }

    /// Follows the source `open` gives, opened on the follower's own thread (`spec` names it when it does not open in
    /// time).
    pub fn start_with(
        spec: &str,
        open: impl FnOnce() -> Result<(Source, String), String> + Send + 'static,
    ) -> Result<Follower, String> {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex};
        let latest = Arc::new(Mutex::new((Fix::default(), None)));
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel();
        let (l, s) = (latest.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            let mut src = match open() {
                Ok((src, said)) => {
                    let _ = tx.send(Ok((said, src.listening())));
                    src
                }
                Err(e) => {
                    let _ = tx.send(Err(e));
                    return;
                }
            };
            let mut fix = Fix::default();
            while !s.load(Ordering::Relaxed) {
                match src.line(Duration::from_millis(500)) {
                    Ok(Some(line)) => {
                        if fix.feed(&line).is_ok() {
                            if let Ok(mut g) = l.lock() {
                                *g = (fix.clone(), Some(Instant::now()));
                            }
                        }
                    }
                    Ok(None) => {}
                    Err(_) => break,
                }
            }
        });
        match rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok((said, listening))) => Ok(Follower {
                latest,
                stop,
                thread: Some(thread),
                said,
                listening,
            }),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(format!("{spec}: the GPS source did not open in time")),
        }
    }

    /// The source in words now: `said`, or for a listening source where it is now (waiting, or connected and from
    /// where).
    pub fn said_now(&self) -> String {
        match &self.listening {
            Some(st) => match st.lock() {
                Ok(g) => listen_said(&g),
                Err(e) => listen_said(&e.into_inner()),
            },
            None => self.said.clone(),
        }
    }

    /// For a listening source, whether the phone is there now (connected over TCP, or sending over UDP); None for any
    /// other source.
    pub fn listen_connected(&self) -> Option<bool> {
        self.listening.as_ref().map(|st| match st.lock() {
            Ok(g) => g.connected(),
            Err(e) => e.into_inner().connected(),
        })
    }

    /// The cells for `COLUMNS` now: latitude, longitude, speed and elevation when there is a fresh, valid fix.
    pub fn cells(&self) -> [Option<f64>; 4] {
        let Ok(g) = self.latest.lock() else {
            return [None; 4];
        };
        let (fix, at) = &*g;
        let fresh = at.is_some_and(|t| t.elapsed() < Duration::from_secs(3));
        if !fresh || !(fix.valid || fix.quality.is_some_and(|q| q > 0)) {
            return [None; 4];
        }
        [fix.lat, fix.lon, fix.speed_kmh, fix.altitude_m]
    }

    /// Whether there is a fresh, valid fix now.
    pub fn fixed(&self) -> bool {
        self.cells()[0].is_some()
    }

    /// Waits up to `wait` for a fix (a receiver sends one a second): whether there is one.
    pub fn fix_within(&self, wait: Duration) -> bool {
        let until = Instant::now() + wait;
        loop {
            if self.fixed() {
                return true;
            }
            if Instant::now() >= until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for Follower {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Adds the checksum to a sentence body (`GPRMC,...` -> `$GPRMC,...*hh`).
pub fn sentence(body: &str) -> String {
    format!("${body}*{:02X}", body.bytes().fold(0u8, |a, b| a ^ b))
}

/// A receiver with a good fix, at the made-up point 0° 0° (no real place), at a steady 75.6 km/h. (The simulated vehicle
/// stands still, so `icarus gps speed` on the two shows the missing-speed-signal case.)
pub struct SimGps {
    cycle: Vec<String>,
    i: usize,
}

impl Default for SimGps {
    fn default() -> Self {
        Self::new()
    }
}

impl SimGps {
    pub fn new() -> SimGps {
        let knots = 75.6 / 1.852;
        SimGps {
            cycle: vec![
                sentence(&format!(
                    "GPRMC,120000.00,A,0000.0000,N,00000.0000,E,{knots:.3},90.0,010126,,,A"
                )),
                sentence("GPVTG,90.0,T,,M,40.821,N,75.6,K,A"),
                sentence("GPGGA,120000.00,0000.0000,N,00000.0000,E,1,09,0.9,10.0,M,0.0,M,,"),
                sentence("GNGSA,A,3,02,05,07,12,15,18,24,25,29,,,,1.6,0.9,1.3"),
                sentence("GPGSV,3,1,10,02,45,060,42,05,30,120,38,07,62,200,44,12,15,300,31"),
                sentence("GPGSV,3,2,10,15,55,010,40,18,20,240,35,24,70,150,45,25,35,330,39"),
                sentence("GPGSV,3,3,10,29,10,090,28,31,05,180,"),
            ],
            i: 0,
        }
    }

    fn next_line(&mut self) -> String {
        let l = self.cycle[self.i % self.cycle.len()].clone();
        self.i += 1;
        l
    }
}

/// Speed from GPS against the vehicle's own (PID 0D), both in km/h: how far the vehicle's reading is off, in percent
/// (negative: it reads low, as bigger tires make it). None below 5 km/h, and when the vehicle says it stands still while
/// GPS has it moving (`speed_sensor_dead`): that is a fault, not a percentage.
pub fn speed_error(vehicle_kmh: f64, gps_kmh: f64) -> Option<f64> {
    (gps_kmh > 5.0 && !speed_sensor_dead(vehicle_kmh, gps_kmh))
        .then_some((vehicle_kmh - gps_kmh) / gps_kmh * 100.0)
}

/// The vehicle reports standing still while GPS has it moving at a walking pace or more: its speed signal is missing.
pub fn speed_sensor_dead(vehicle_kmh: f64, gps_kmh: f64) -> bool {
    vehicle_kmh < 1.0 && gps_kmh > 10.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_negative_speed_or_course_is_unknown_not_a_reading() {
        // the phone's "speed not known" is -1 m/s (RMC knots -1.94, VTG km/h -3.6): ICA-250
        let mut fx = Fix::default();
        fx.feed(&sentence(
            "GPRMC,120000,A,0000.000,N,00000.000,E,-1.94,-1.0,010126,,",
        ))
        .unwrap();
        assert!(fx.valid);
        assert_eq!((fx.speed_kmh, fx.course), (None, None));
        fx.feed(&sentence(
            "GPRMC,120001,A,0000.000,N,00000.000,E,10.0,90.0,010126,,",
        ))
        .unwrap();
        assert!((fx.speed_kmh.unwrap() - 18.52).abs() < 0.01);
        fx.feed(&sentence("GPVTG,,T,,M,-1.94,N,-3.6,K,A")).unwrap();
        assert_eq!(fx.speed_kmh, None, "VTG's -3.6 clears it too");
        fx.feed(&sentence("GPVTG,,T,,M,0.0,N,0.0,K,A")).unwrap();
        assert_eq!(fx.speed_kmh, Some(0.0), "standing still is a reading");
    }

    #[test]
    fn elevation_from_barometric_pressure() {
        let m = |k| elevation_from_pressure_m(k).unwrap();
        assert!(m(101.325).abs() < 0.01, "sea level");
        // the exact formula's values, so a wrong exponent cannot pass
        assert!((m(84.3) - 1524.97).abs() < 0.05, "{}", m(84.3));
        assert!((m(76.7) - 2287.70).abs() < 0.05, "{}", m(76.7));
        assert!((m(84.3) / 0.3048 - 5000.0).abs() < 15.0);
        assert_eq!(elevation_from_pressure_m(0.0), None);
        assert_eq!(elevation_from_pressure_m(f64::NAN), None);
    }

    #[test]
    fn checksums_and_fields() {
        let s = sentence("GPRMC,123519,A,4807.038,N,01131.000,E,022.4,084.4,230394,003.1,W");
        let (t, k, f) = split(&s).unwrap();
        assert_eq!((t.as_str(), k.as_str(), f.len()), ("GP", "RMC", 11));
        let bad = s.replace("022.4", "023.4");
        assert!(split(&bad).unwrap_err().contains("checksum"));
        assert!(split("GPRMC,1,2").is_err(), "no $");
        assert!(split("$GPRMC,1,2").is_err(), "no checksum");
        // ICA-242 review: exactly two hex digits ("$A*41" adds up), never a sign or a space
        assert!(split("$AAAAA*41").is_ok());
        for bad in [
            "$AAAAA*+41",
            "$AAAAA* 41",
            "$AAAAA*+1",
            "$AAAAA* 1",
            "$AAAAA*041",
        ] {
            assert!(split(bad).unwrap_err().contains("checksum"), "{bad}");
        }
    }

    #[test]
    fn a_fix_from_its_sentences() {
        let mut fx = Fix::default();
        for l in SimGps::new().cycle {
            fx.feed(&l).unwrap();
        }
        assert!(fx.valid);
        assert_eq!((fx.quality, fx.mode, fx.used), (Some(1), Some(3), Some(9)));
        assert!((fx.speed_kmh.unwrap() - 75.6).abs() < 0.01);
        assert_eq!((fx.lat, fx.lon), (Some(0.0), Some(0.0)));
        assert_eq!(fx.hdop, Some(0.9));
        assert_eq!(fx.vdop, Some(1.3));
        assert_eq!(fx.sats.len(), 10);
        assert_eq!(
            fx.heard(),
            (9, Some(45)),
            "one satellite in view with no signal"
        );
        assert_eq!(fx.summary(), "3D fix, 9 satellites used, HDOP 0.9");
        assert_eq!(
            fx.diagnose(10.0),
            ["Good fix: positions and speed can be trusted."]
        );
    }

    #[test]
    fn coordinates() {
        assert!((coord("4807.038", "N").unwrap() - 48.1173).abs() < 1e-4);
        assert!((coord("01131.000", "W").unwrap() + 11.516_666).abs() < 1e-5);
        assert_eq!(coord("", "N"), None);
        assert_eq!(coord("4807.038", ""), None);
    }

    #[test]
    fn diagnosing_a_receiver() {
        let mut none = Fix::default();
        assert!(none.diagnose(5.0)[0].contains("No NMEA sentences"));
        none.dropped = 20;
        assert!(none.diagnose(5.0)[0].contains("baud rate"));
        // sentences, no fix, nothing heard: early, then after a minute the antenna
        let mut cold = Fix::default();
        cold.feed(&sentence("GPRMC,,V,,,,,,,,,,N")).unwrap();
        assert!(cold.diagnose(10.0)[0].contains("up to a minute"));
        assert!(cold.diagnose(90.0)[0].contains("antenna is disconnected"));
        // weak signals only
        cold.feed(&sentence(
            "GPGSV,1,1,03,02,45,060,18,05,30,120,21,07,62,200,15",
        ))
        .unwrap();
        assert!(cold.diagnose(90.0)[0].contains("all weak (best 21"));
        // a GLONASS group replaces only GLONASS satellites
        cold.feed(&sentence("GLGSV,1,1,01,70,40,100,33")).unwrap();
        cold.feed(&sentence("GLGSV,1,1,01,71,40,100,34")).unwrap();
        assert_eq!(cold.sats.len(), 4);
        assert!(
            cold.sats.contains_key(&("GLONASS", 71)) && !cold.sats.contains_key(&("GLONASS", 70))
        );
    }

    #[test]
    fn the_speedometer_against_gps() {
        let e = speed_error(72.0, 75.6).unwrap();
        assert!((e + 4.76).abs() < 0.01, "{e}");
        assert_eq!(speed_error(0.0, 2.0), None, "standing still says nothing");
        assert_eq!(speed_error(0.0, 75.6), None);
        assert!(speed_sensor_dead(0.0, 75.6) && !speed_sensor_dead(70.0, 75.6));
    }

    #[test]
    fn following_a_receiver_while_recording() {
        let f = Follower::start("sim").unwrap();
        assert!(f.fix_within(Duration::from_secs(30)));
        // the elevation comes in the GGA sentence, after the RMC that gave the fix
        let end = Instant::now() + Duration::from_secs(30);
        while f.cells()[3].is_none() {
            assert!(Instant::now() < end, "no elevation");
            std::thread::sleep(Duration::from_millis(50));
        }
        let cells = f.cells();
        assert_eq!(cells[..2], [Some(0.0), Some(0.0)]);
        assert!((cells[2].unwrap() - 75.6).abs() < 0.01);
        // ICA-234: elevation with the position, from GGA
        assert_eq!(cells[3], Some(10.0));
        assert_eq!(f.said, "sim");
        drop(f);
        assert!(Follower::start("nonsense").is_err());
        assert_eq!(
            [cell_text(0, 1.5), cell_text(2, 75.6), cell_text(3, 1234.56)],
            ["1.500000", "75.60", "1234.6"]
        );
    }

    /// ICA-242 review: a follower on a listening source lives through the phone coming, going and coming back: Waiting,
    /// Connected with a fix, Waiting again (no fix: the cells empty), then Connected with a fix again, on one thread.
    #[test]
    fn a_follower_lives_through_the_phone_coming_and_going() {
        use super::listen::tests::{bound, sent_to_peer, sim_set};
        use std::io::Write;
        let (l, at) = bound(Ipv4Addr::LOCALHOST);
        let f = Follower::start_with("listen", move || {
            let said = listen_said(&l.state());
            Ok((Source::Listen(Box::new(l)), said))
        })
        .unwrap();
        assert_eq!(f.listen_connected(), Some(false));
        assert!(
            f.said_now().contains("waiting for the phone"),
            "{}",
            f.said_now()
        );
        let end = Instant::now() + Duration::from_secs(60);
        for round in 0..2 {
            let mut phone = std::net::TcpStream::connect(at).unwrap();
            // a set of sentences a second, until the follower has a fix with elevation (GGA comes after the RMC that
            // gives the fix)
            while f.cells()[3].is_none() {
                assert!(Instant::now() < end, "round {round}: no fix");
                phone.write_all(sim_set().as_bytes()).unwrap();
                f.fix_within(Duration::from_millis(500));
            }
            assert_eq!(f.listen_connected(), Some(true));
            assert!(
                f.said_now()
                    .contains("connected (TCP): the phone at 127.0.0.1"),
                "{}",
                f.said_now()
            );
            assert_eq!(f.cells()[3], Some(10.0));
            // the phone goes: the follower waits again, and its fix goes stale
            phone.shutdown(std::net::Shutdown::Write).unwrap();
            assert_eq!(sent_to_peer(phone), 0, "nothing sent to the phone");
            while f.listen_connected() != Some(false) || f.fixed() {
                assert!(Instant::now() < end, "round {round}: still connected");
                std::thread::sleep(Duration::from_millis(100));
            }
            assert!(
                f.said_now().contains("waiting for the phone"),
                "{}",
                f.said_now()
            );
            assert_eq!(f.cells(), [None; 4]);
        }
    }

    /// A routing table's text as /proc/net/route writes it, for the made-up routes given as (interface, destination,
    /// gateway, metric): each address the number its bytes make in this machine's order, as the kernel writes it.
    fn route(rows: &[(&str, [u8; 4], [u8; 4], u32)]) -> String {
        let mut t = String::from(
            "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\n",
        );
        for (iface, dest, gw, metric) in rows {
            let hex = |a: &[u8; 4]| format!("{:08X}", u32::from_ne_bytes(*a));
            t.push_str(&format!(
                "{iface}\t{}\t{}\t0003\t0\t0\t{metric}\t00000000\t0\t0\t0\n",
                hex(dest),
                hex(gw)
            ));
        }
        t
    }

    /// ICA-234: the phone on the tether is the gateway of an interface whose driver is a tether's, before Wi-Fi's default
    /// route; a USB Ethernet adapter on another driver, or only a router's default route, is no phone ("not tethered");
    /// a route without a gateway is none. Made-up addresses from the documentation ranges, made-up drivers.
    #[test]
    fn the_tethered_phone_is_found_in_the_routing_table() {
        let drivers = |i: &str| {
            match i {
                "usb0" | "enp0s20f0u1" => Some("rndis_host"),
                "eth1" => Some("ipheth"),
                "enx001122334455" => Some("r8152"),
                "wlan0" => Some("iwlwifi"),
                _ => None,
            }
            .map(str::to_string)
        };
        let wifi = ("wlan0", [0, 0, 0, 0], [198, 51, 100, 1], 600);
        let tether = ("usb0", [0, 0, 0, 0], [192, 0, 2, 1], 100);
        let t = tether_in(&route(&[wifi, tether]), &drivers).unwrap();
        assert_eq!(
            t,
            Tether {
                iface: "usb0".into(),
                driver: "rndis_host".into(),
                gateway: Ipv4Addr::new(192, 0, 2, 1),
            }
        );
        assert_eq!(
            t.said(PHONE_PORT),
            "phone on the tether (usb0, driver rndis_host; 192.0.2.1:10110)"
        );
        // any name, told by its driver, with a worse metric than Wi-Fi: still the tether
        let by_path = ("enp0s20f0u1", [0, 0, 0, 0], [192, 0, 2, 129], 900);
        assert_eq!(
            tether_in(&route(&[wifi, by_path]), &drivers).unwrap().iface,
            "enp0s20f0u1"
        );
        let iphone = ("eth1", [0, 0, 0, 0], [192, 0, 2, 9], 100);
        assert_eq!(
            tether_in(&route(&[iphone]), &drivers).unwrap().driver,
            "ipheth"
        );
        // a router's default route, or a USB Ethernet adapter's, is no phone
        let dongle = ("enx001122334455", [0, 0, 0, 0], [198, 51, 100, 7], 100);
        for rows in [vec![wifi], vec![dongle], vec![wifi, dongle]] {
            assert!(tether_in(&route(&rows), &drivers)
                .unwrap_err()
                .starts_with("not tethered"));
        }
        // a route without a gateway (the tether's own network) is no gateway
        let local = ("usb0", [192, 0, 2, 0], [0, 0, 0, 0], 100);
        assert!(tether_in(&route(&[local]), &drivers)
            .unwrap_err()
            .starts_with("not tethered"));
        assert_eq!(phone_port("phone"), Some(Ok(PHONE_PORT)));
        assert_eq!(phone_port("phone:50000"), Some(Ok(50000)));
        assert!(phone_port("phone:x").unwrap().is_err());
        assert_eq!(phone_port("/dev/ttyACM0"), None);
    }

    /// ICA-234: an interface's driver read from a made-up sysfs tree in the temporary folder (its `device/driver` link).
    #[cfg(unix)]
    #[test]
    fn a_network_interface_is_known_by_its_driver() {
        let root = crate::TestDir::new("gps-net");
        let class_net = root.join("class/net");
        std::fs::create_dir_all(class_net.join("usb0/device")).unwrap();
        std::fs::create_dir_all(root.join("bus/usb/drivers/rndis_host")).unwrap();
        std::os::unix::fs::symlink(
            root.join("bus/usb/drivers/rndis_host"),
            class_net.join("usb0/device/driver"),
        )
        .unwrap();
        std::fs::create_dir_all(class_net.join("lo")).unwrap();
        assert_eq!(
            net_driver_in(&class_net, "usb0").as_deref(),
            Some("rndis_host")
        );
        assert_eq!(
            net_driver_in(&class_net, "lo"),
            None,
            "no device: no driver"
        );
        assert_eq!(net_driver_in(&class_net, "../usb0"), None);
    }

    /// ICA-234: the phone's stream read over TCP (a stand-in on this computer's loopback, sending made-up sentences at
    /// 0° 0°): a fix comes, nothing is sent to it; and nothing listening is said in plain words.
    #[test]
    fn a_phone_on_the_tether_is_read_over_tcp() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let phone = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            // one set of sentences, sent whole before Icarus reads any (it closes the connection once it has a fix)
            let set: String = SimGps::new()
                .cycle
                .iter()
                .map(|l| format!("{l}\r\n"))
                .collect();
            s.write_all(set.as_bytes()).unwrap();
            // nothing comes from Icarus: the read ends when Icarus closes the connection
            s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
            let mut b = [0u8; 64];
            s.read(&mut b).unwrap_or(0)
        });
        let here = Tether {
            iface: "lo".into(),
            driver: "made-up".into(),
            gateway: Ipv4Addr::LOCALHOST,
        };
        let mut src = open_phone(&here, port, PHONE_LIMIT).unwrap();
        let mut fx = Fix::default();
        while !(fx.valid && fx.altitude_m.is_some()) {
            if let Some(l) = src.line(Duration::from_secs(30)).unwrap() {
                let _ = fx.feed(&l);
            }
        }
        assert_eq!(
            (fx.lat, fx.lon, fx.altitude_m),
            (Some(0.0), Some(0.0), Some(10.0))
        );
        drop(src);
        assert_eq!(phone.join().unwrap(), 0, "Icarus sent the phone nothing");
        // a port nothing takes connections on: 0, which nothing can listen on (a freed port could be another test's by now)
        // (Windows calls port 0 no address at all)
        let e = open_phone(&here, 0, PHONE_LIMIT).err().unwrap();
        assert!(
            cfg!(windows)
                || e.contains("nothing takes connections on port")
                    && e.contains("no app sharing its GPS is running on the phone"),
            "{e}"
        );
        // a GPS shared at tcp:HOST:PORT that does not answer is said as a GPS, not as an adapter (ICA-234 review)
        let e = Source::open("tcp:127.0.0.1:0").err().unwrap();
        assert!(
            e.starts_with("could not reach the GPS at 127.0.0.1:0") && !e.contains("adapter"),
            "{e}"
        );
    }

    #[test]
    fn the_simulated_receiver_through_a_source() {
        let mut src = Source::open("sim").unwrap();
        let fx = listen(&mut src, 1.2).unwrap();
        assert!(
            fx.valid && (7..=9).contains(&fx.sentences),
            "one set a second: {fx:?}"
        );
        assert!(Source::open("nonsense").is_err());
    }
}
