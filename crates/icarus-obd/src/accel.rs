//! Measured acceleration (ICA-301): a phone's accelerometer followed over the network while a drive is recorded, every
//! sample kept in a file of its own beside the drive's (`Acceleration/<drive>-accel.csv`), on the drive's clock.
//!
//! The source is phyphox (RWTH Aachen, free, iPhone and Android) with its remote access switched on: its documented
//! interface gives the running experiment's inputs (`/config`) and the samples newer than a time (`/get`). `phyphox` finds
//! the phone on the USB tether (as `gps`'s `phone` does), `phyphox:HOST[:PORT]` names it, `sim` stands in. Icarus only
//! reads: it never starts, stops or clears a measurement (play is pressed on the phone).
//!
//! - **With gravity, in m/s²**: only phyphox's `accelerometer` input is taken, which reads the earth's acceleration at rest,
//!   so a resting check says whether the sensor is right (`Rest`). The gravity-free one is refused with what to open.
//! - **The axes are the phone's** (x to its right edge, y to its top, z out of the screen), and how it was mounted is what I
//!   say (`Mount`); a file made without says that it was not said.
//! - **Time**: samples carry the phone's clock. Over the first `SETTLE` polls the smallest delay between a sample's time and
//!   its arrival puts it on this computer's; the network's own delay stays in it (some hundredths of a second).
//! - **Missing is said, never a zero**: a sample with a value missing is left out, a sensor that gives none leaves no file,
//!   and the drive's `# accel:` line and the end say so.

use crate::gps;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The folder beside the drives their acceleration files go in (the drive lists do not look in folders).
pub const FOLDER: &str = "Acceleration";
/// The columns after the time.
pub const COLUMNS: [&str; 3] = [
    "Acceleration x [m/s²]",
    "Acceleration y [m/s²]",
    "Acceleration z [m/s²]",
];
/// The earth's acceleration, m/s².
pub const G: f64 = 9.81;
/// How far from it a resting sensor may read (a phone's is good to a few hundredths; a loose one is not at rest).
pub const G_WITHIN: f64 = 0.3;
/// Polls before the phone's clock is taken as known.
const SETTLE: usize = 8;
const POLL: Duration = Duration::from_millis(200);
const LIMIT: Duration = Duration::from_secs(3);
/// The most one answer may hold.
const MAX_ANSWER: u64 = 4 << 20;

/// One sample: the source's own time in seconds, and x, y, z in m/s².
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sample {
    pub t: f64,
    pub xyz: [f64; 3],
}

/// How the phone sits in the vehicle: which way each of its axes points.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mount([Way; 3]);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    Forward,
    Back,
    Left,
    Right,
    Up,
    Down,
}

impl Way {
    const ALL: [(Way, &'static str); 6] = [
        (Way::Forward, "forward"),
        (Way::Back, "back"),
        (Way::Left, "left"),
        (Way::Right, "right"),
        (Way::Up, "up"),
        (Way::Down, "down"),
    ];
    fn name(self) -> &'static str {
        Way::ALL.iter().find(|w| w.0 == self).map_or("", |w| w.1)
    }
    /// Along (forward, left, up).
    fn vector(self) -> [i32; 3] {
        match self {
            Way::Forward => [1, 0, 0],
            Way::Back => [-1, 0, 0],
            Way::Left => [0, 1, 0],
            Way::Right => [0, -1, 0],
            Way::Up => [0, 0, 1],
            Way::Down => [0, 0, -1],
        }
    }
}

impl Mount {
    /// `x=right,y=forward,z=up`: each axis once, three directions that make a phone (right-handed, no two along one line).
    pub fn parse(s: &str) -> Result<Mount, String> {
        const TAKES: &str = "the mounting is each of the phone's axes and where it points in the vehicle, as \
                             x=right,y=forward,z=up (x: its right edge, y: its top, z: out of the screen; forward, back, \
                             left, right, up or down)";
        let mut ways = [None; 3];
        for part in s.split(',') {
            let (axis, way) = part.split_once('=').ok_or(TAKES)?;
            let i = match axis.trim().to_lowercase().as_str() {
                "x" => 0,
                "y" => 1,
                "z" => 2,
                _ => return Err(TAKES.into()),
            };
            let way = way.trim().to_lowercase();
            let w = Way::ALL.iter().find(|w| w.1 == way).ok_or(TAKES)?.0;
            if ways[i].replace(w).is_some() {
                return Err(TAKES.into());
            }
        }
        let [Some(x), Some(y), Some(z)] = ways else {
            return Err(TAKES.into());
        };
        let (a, b) = (x.vector(), y.vector());
        let cross = [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ];
        if cross != z.vector() {
            return Err(format!(
                "no phone sits as x={}, y={}, z={}: {TAKES}",
                x.name(),
                y.name(),
                z.name()
            ));
        }
        Ok(Mount([x, y, z]))
    }

    pub fn words(&self) -> String {
        let [x, y, z] = self.0;
        format!("x {}, y {}, z {}", x.name(), y.name(), z.name())
    }

    /// Whether a resting reading fits: the axis that points up reads about +g, one that points down -g.
    pub fn fits(&self, rest: [f64; 3]) -> bool {
        let up: f64 = (0..3)
            .map(|i| rest[i] * f64::from(self.0[i].vector()[2]))
            .sum();
        up > 0.7 * G
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// The sources

/// A source of samples.
pub enum Source {
    Phyphox(Phyphox),
    /// 100 samples a second, at rest with z up.
    Sim {
        from: Instant,
        given: u64,
    },
}

/// phyphox's remote access on a phone.
pub struct Phyphox {
    addr: String,
    /// The buffers of x, y, z and the time.
    buffers: [String; 4],
    session: Option<String>,
    /// The newest sample's time had so far; None: ask where it is.
    last: Option<f64>,
    empty: u32,
    measuring: bool,
}

/// GET `path` at `addr` (HTTP/1.1, one request a connection): the body of a 200.
fn http_get(addr: &str, path: &str) -> Result<String, String> {
    use std::net::ToSocketAddrs as _;
    let e = |e: std::io::Error| format!("the phone did not answer ({e})");
    let mut to = addr.to_socket_addrs().map_err(e)?;
    let to = to.next().ok_or("it names no address")?;
    let mut s = std::net::TcpStream::connect_timeout(&to, LIMIT).map_err(e)?;
    s.set_read_timeout(Some(LIMIT)).map_err(e)?;
    s.set_write_timeout(Some(LIMIT)).map_err(e)?;
    write!(
        s,
        "GET {path} HTTP/1.1\r\nHost: {addr}\r\nAccept: application/json\r\nConnection: close\r\n\r\n"
    )
    .map_err(e)?;
    let (mut got, mut buf) = (Vec::new(), [0u8; 16384]);
    let until = Instant::now() + LIMIT * 2;
    loop {
        if let Some(b) = body(&got)? {
            return Ok(String::from_utf8_lossy(&b).into_owned());
        }
        if got.len() as u64 > MAX_ANSWER || Instant::now() > until {
            return Err("an answer that does not end".into());
        }
        match s.read(&mut buf).map_err(e)? {
            0 => return ended(&got),
            n => got.extend_from_slice(&buf[..n]),
        }
    }
}

/// The body of an answer that ended with the connection, when it gave no length.
fn ended(got: &[u8]) -> Result<String, String> {
    let at = head_end(got).ok_or("not a web server's answer")?;
    let head = String::from_utf8_lossy(&got[..at]).to_lowercase();
    if head.contains("content-length:") || head.contains("transfer-encoding:") {
        return Err("the answer was cut off".into());
    }
    Ok(String::from_utf8_lossy(&got[at..]).into_owned())
}

fn head_end(got: &[u8]) -> Option<usize> {
    got.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

/// The whole body once it is all there (by its length, or its chunks); an error for any answer but 200.
fn body(got: &[u8]) -> Result<Option<Vec<u8>>, String> {
    let Some(at) = head_end(got) else {
        return Ok(None);
    };
    let head = String::from_utf8_lossy(&got[..at]).to_lowercase();
    let status = head.split_whitespace().nth(1).unwrap_or("");
    if status != "200" {
        return Err(format!("the phone answered {status:?}"));
    }
    let field = |name: &str| {
        head.lines()
            .find_map(|l| l.strip_prefix(name))
            .map(|v| v.trim().to_string())
    };
    let rest = &got[at..];
    if let Some(n) = field("content-length:").and_then(|v| v.parse::<usize>().ok()) {
        return Ok((rest.len() >= n).then(|| rest[..n].to_vec()));
    }
    if field("transfer-encoding:").is_none_or(|v| v != "chunked") {
        return Ok(None);
    }
    let (mut out, mut p) = (Vec::new(), 0);
    loop {
        let Some(eol) = rest[p..].windows(2).position(|w| w == b"\r\n") else {
            return Ok(None);
        };
        let size = String::from_utf8_lossy(&rest[p..p + eol]).into_owned();
        let size = size.split(';').next().unwrap_or("").trim();
        let n = usize::from_str_radix(size, 16).map_err(|_| "an unreadable answer")?;
        if n as u64 > MAX_ANSWER {
            return Err("an answer too long".into());
        }
        p += eol + 2;
        if n == 0 {
            return Ok(Some(out));
        }
        if rest.len() < p + n + 2 {
            return Ok(None);
        }
        out.extend_from_slice(&rest[p..p + n]);
        p += n + 2;
    }
}

/// A buffer's name as a URL has it.
fn escaped(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// The accelerometer's buffers (x, y, z, time) in a `/config` answer.
fn buffers_in(config: &str) -> Result<[String; 4], String> {
    const OPEN: &str = "open \"Acceleration with g\" in phyphox";
    let v: serde_json::Value = serde_json::from_str(config)
        .map_err(|_| "the phone's answer is not phyphox's (phyphox 1.1.6 or newer is needed)")?;
    let inputs = v["inputs"].as_array().cloned().unwrap_or_default();
    let has = |s: &str| inputs.iter().find(|i| i["source"].as_str() == Some(s));
    let Some(acc) = has("accelerometer") else {
        return Err(if has("linear_acceleration").is_some() {
            format!("the open experiment leaves gravity out, so a resting check is not possible: {OPEN}")
        } else {
            format!("the open experiment does not read the accelerometer: {OPEN}")
        });
    };
    let named = |c: &str| {
        acc["outputs"]
            .as_array()
            .into_iter()
            .flatten()
            .find_map(|o| o[c].as_str())
            .map(str::to_string)
    };
    match (named("x"), named("y"), named("z"), named("t")) {
        (Some(x), Some(y), Some(z), Some(t)) => Ok([x, y, z, t]),
        _ => Err(format!(
            "the open experiment does not keep all three axes and the time: {OPEN}"
        )),
    }
}

impl Phyphox {
    fn open(addr: String) -> Result<Phyphox, String> {
        let config = http_get(&addr, "/config").map_err(|e| {
            format!("{e}: is phyphox open on the phone, with \"Allow remote access\" on in the experiment's menu?")
        })?;
        Ok(Phyphox {
            addr,
            buffers: buffers_in(&config)?,
            session: None,
            last: None,
            empty: 0,
            measuring: false,
        })
    }

    /// The samples since the last poll, oldest first.
    fn poll(&mut self) -> Result<Vec<Sample>, String> {
        let [x, y, z, t] = self.buffers.clone().map(|b| escaped(&b));
        let ask = match self.last {
            // the newest one alone: what was measured before is not this drive's
            None => format!("/get?{t}&{x}&{y}&{z}"),
            Some(l) => format!("/get?{t}={l}&{x}={l}%7C{t}&{y}={l}%7C{t}&{z}={l}%7C{t}"),
        };
        let v: serde_json::Value = serde_json::from_str(&http_get(&self.addr, &ask)?)
            .map_err(|_| "an answer that is not phyphox's")?;
        let session = v["status"]["session"].as_str().map(str::to_string);
        if self.session.is_some() && self.session != session {
            // another experiment was opened: its buffers may have other names
            *self = Phyphox::open(self.addr.clone())?;
            return Ok(vec![]);
        }
        self.session = session;
        self.measuring = v["status"]["measuring"].as_bool().unwrap_or(false);
        let column = |i: usize| -> Vec<Option<f64>> {
            v["buffer"][self.buffers[i].as_str()]["buffer"]
                .as_array()
                .map(|a| a.iter().map(|n| n.as_f64()).collect())
                .unwrap_or_default()
        };
        let (cols, times) = ([column(0), column(1), column(2)], column(3));
        let last = self.last;
        let mut out: Vec<Sample> = Vec::new();
        // the buffers may be written to between one and the next: only as many as all four hold
        let n = cols
            .iter()
            .map(Vec::len)
            .min()
            .unwrap_or(0)
            .min(times.len());
        for i in 0..n {
            let (Some(t), Some(x), Some(y), Some(z)) =
                (times[i], cols[0][i], cols[1][i], cols[2][i])
            else {
                continue;
            };
            if last.is_none_or(|l| t > l) && out.last().is_none_or(|o| t > o.t) {
                out.push(Sample { t, xyz: [x, y, z] });
            }
        }
        match out.last() {
            Some(s) => (self.last, self.empty) = (Some(s.t), 0),
            // measuring with nothing newer for a while: the measurement was cleared and its time began again
            None if self.measuring && last.is_some() => {
                self.empty += 1;
                if self.empty >= 5 {
                    (self.last, self.empty) = (None, 0);
                }
            }
            None => {}
        }
        Ok(out)
    }
}

impl Source {
    /// `sim`, `phyphox` (the phone on the USB tether), `phyphox:PORT` or `phyphox:HOST[:PORT]`; and it in words, without an
    /// address (they go into files). With no port: 80, an iPhone's, then 8080, an Android phone's.
    pub fn open(spec: &str) -> Result<(Source, String), String> {
        let spec = spec.trim();
        if spec == "sim" {
            let from = Instant::now();
            return Ok((Source::Sim { from, given: 0 }, "simulated".into()));
        }
        let named = match spec.strip_prefix("phyphox") {
            Some("") => "",
            Some(r) if r.len() > 1 && r.starts_with(':') => &r[1..],
            _ => {
                return Err(format!(
                    "{spec:?}: an acceleration source is phyphox (the phone on the USB tether), phyphox:HOST[:PORT] or sim"
                ))
            }
        };
        let is_port = |s: &str| s.parse::<u16>().is_ok_and(|p| p > 0);
        let (host, port) = match named.rsplit_once(':') {
            Some((h, p)) if is_port(p) => (h.to_string(), Some(p.to_string())),
            Some(_) => return Err(format!("{spec}: phyphox:HOST:PORT, the port 1 to 65535")),
            None if is_port(named) => (String::new(), Some(named.to_string())),
            None => (named.to_string(), None),
        };
        let host = if host.is_empty() {
            let route = std::fs::read_to_string("/proc/net/route")
                .map_err(|e| format!("the routing table could not be read ({e})"))?;
            let net = Path::new("/sys/class/net");
            gps::tether_in(&route, &|i| gps::net_driver_in(net, i))?
                .gateway
                .to_string()
        } else {
            host
        };
        let ports = port.map_or(vec!["80".to_string(), "8080".into()], |p| vec![p]);
        let mut why = String::new();
        for p in ports {
            match Phyphox::open(format!("{host}:{p}")) {
                Ok(s) => return Ok((Source::Phyphox(s), "phyphox on a phone".into())),
                // what an answering phone says goes before what a closed port does
                Err(e) if why.is_empty() || !e.starts_with("the phone did not answer") => why = e,
                Err(_) => {}
            }
        }
        Err(why)
    }

    fn poll(&mut self) -> Result<Vec<Sample>, String> {
        match self {
            Source::Phyphox(p) => p.poll(),
            Source::Sim { from, given } => {
                let now = (from.elapsed().as_secs_f64() * 100.0) as u64;
                let out = (*given..now)
                    .map(|i| Sample {
                        t: i as f64 / 100.0,
                        xyz: [0.0, 0.0, G],
                    })
                    .collect();
                *given = now;
                Ok(out)
            }
        }
    }

    fn measuring(&self) -> bool {
        match self {
            Source::Phyphox(p) => p.measuring,
            Source::Sim { .. } => true,
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// At rest

/// What a sensor lying still read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rest {
    pub samples: usize,
    pub rate: f64,
    pub mean: [f64; 3],
    /// The length of the mean, m/s²: about 9.81.
    pub all: f64,
    /// How far single samples' lengths spread around theirs (standard deviation).
    pub spread: f64,
}

impl Rest {
    pub fn of(s: &[Sample]) -> Option<Rest> {
        let (first, last) = (s.first()?, s.last()?);
        let n = s.len() as f64;
        if s.len() < 10 || last.t <= first.t {
            return None;
        }
        let mean = [0, 1, 2].map(|i| s.iter().map(|x| x.xyz[i]).sum::<f64>() / n);
        let long = |v: [f64; 3]| v.iter().map(|x| x * x).sum::<f64>().sqrt();
        let lens: Vec<f64> = s.iter().map(|x| long(x.xyz)).collect();
        let m = lens.iter().sum::<f64>() / n;
        Some(Rest {
            samples: s.len(),
            rate: (n - 1.0) / (last.t - first.t),
            mean,
            all: long(mean),
            spread: (lens.iter().map(|l| (l - m).powi(2)).sum::<f64>() / n).sqrt(),
        })
    }

    /// Whether it is the earth's acceleration alone, held still.
    pub fn good(&self) -> bool {
        (self.all - G).abs() <= G_WITHIN && self.spread <= G_WITHIN
    }
}

/// The samples of the next `seconds`, for the resting check.
pub fn listen(src: &mut Source, seconds: f64) -> Result<Vec<Sample>, String> {
    let until = Instant::now() + Duration::from_secs_f64(seconds);
    let mut all = Vec::new();
    while Instant::now() < until {
        all.extend(src.poll()?);
        std::thread::sleep(POLL);
    }
    if all.len() < 2 && !src.measuring() {
        return Err("phyphox is open but not measuring: press play in it".into());
    }
    Ok(all)
}

// ---------------------------------------------------------------------------------------------------------------------
// Beside a drive

/// The file being written: its place, the drive's time zero, and the writer once a sample came.
struct Out {
    path: PathBuf,
    zero: Instant,
    drive: String,
    file: Option<std::io::BufWriter<std::fs::File>>,
}

#[derive(Default)]
struct Shared {
    out: Option<Out>,
    /// The current file's samples, and the last trouble, when it is not over.
    written: usize,
    trouble: Option<String>,
}

/// A source followed in the background, its samples written to the file `begin` names until `end`.
pub struct Follower {
    shared: Arc<Mutex<Shared>>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// The source in words.
    pub said: String,
    mount: Option<Mount>,
}

/// Puts the source's clock on this computer's: the smallest (arrival - sample time) of the first polls.
#[derive(Default)]
struct Clock {
    offset: Option<f64>,
    polls: usize,
    last: f64,
}

impl Clock {
    /// Notes a poll's newest sample, arrived at `now` (seconds); whether the clock is known.
    fn see(&mut self, newest: f64, now: f64) -> bool {
        if newest < self.last {
            // the source's time began again
            *self = Clock::default();
        }
        self.last = newest;
        if self.polls < SETTLE {
            self.polls += 1;
            let d = now - newest;
            self.offset = Some(self.offset.map_or(d, |o| o.min(d)));
        }
        self.polls >= SETTLE
    }
}

impl Follower {
    /// Opens `spec` and follows it; an error opening it comes back here.
    pub fn start(spec: &str, mount: Option<Mount>) -> Result<Follower, String> {
        let (src, said) = Source::open(spec)?;
        Ok(Follower::follow(src, said, mount))
    }

    fn follow(mut src: Source, said: String, mount: Option<Mount>) -> Follower {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (sh, st) = (shared.clone(), stop.clone());
        let head = (said.clone(), mount.clone());
        let thread = std::thread::spawn(move || {
            let began = Instant::now();
            let mut clock = Clock::default();
            let mut waiting: Vec<Sample> = Vec::new();
            while !st.load(Ordering::Relaxed) {
                let got = src.poll();
                let now = began.elapsed().as_secs_f64();
                let trouble = match got {
                    Ok(new) => {
                        if let Some(newest) = new.last().map(|s| s.t) {
                            if newest < clock.last {
                                waiting.clear();
                            }
                            let known = clock.see(newest, now);
                            waiting.extend(new);
                            if known {
                                let offset = clock.offset.unwrap_or(0.0);
                                let ready = std::mem::take(&mut waiting);
                                let mut g = sh.lock().unwrap_or_else(|e| e.into_inner());
                                if let Err(e) = g.write(&ready, offset, began, &head) {
                                    g.trouble = Some(e);
                                    g.out = None;
                                }
                            }
                            None
                        } else if src.measuring() {
                            None
                        } else {
                            Some("phyphox is not measuring: press play in it".to_string())
                        }
                    }
                    Err(e) => Some(e),
                };
                {
                    let mut g = sh.lock().unwrap_or_else(|e| e.into_inner());
                    if g.out.is_some() {
                        g.trouble = trouble;
                    }
                }
                std::thread::sleep(POLL);
            }
        });
        Follower {
            shared,
            stop,
            thread: Some(thread),
            said,
            mount,
        }
    }

    pub fn mount_words(&self) -> String {
        mount_words(self.mount.as_ref())
    }

    /// From now on the samples go to the file for the drive `drive` (its CSV's path), whose time zero is `zero`.
    pub fn begin(&self, drive: &Path, zero: Instant) {
        self.end();
        let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        g.written = 0;
        g.trouble = None;
        g.out = Some(Out {
            path: file_for(drive),
            zero,
            drive: drive
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_default(),
            file: None,
        });
    }

    /// Closes the file; what to say of it, when one was being written.
    pub fn end(&self) -> Option<String> {
        let mut g = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        let out = g.out.take()?;
        let why = g.trouble.take();
        let name = out.path.file_name()?.to_string_lossy().into_owned();
        let Some(mut f) = out.file else {
            return Some(format!(
                "Acceleration: none came from {}{}: this drive has none.",
                self.said,
                why.map(|w| format!(" ({w})")).unwrap_or_default()
            ));
        };
        let kept = f.flush().and_then(|_| f.get_ref().sync_all());
        Some(match kept {
            Ok(()) => format!(
                "Acceleration: {} samples in {FOLDER}/{name}{}.",
                g.written,
                why.map(|w| format!(" (at the end: {w})"))
                    .unwrap_or_default()
            ),
            Err(e) => format!("Acceleration: {FOLDER}/{name} could not be written whole ({e})."),
        })
    }
}

fn mount_words(m: Option<&Mount>) -> String {
    m.map_or("not said".into(), Mount::words)
}

/// The acceleration file of a drive's CSV.
pub fn file_for(drive: &Path) -> PathBuf {
    let stem = drive
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    drive
        .parent()
        .unwrap_or(Path::new(""))
        .join(FOLDER)
        .join(format!("{stem}-accel.csv"))
}

impl Shared {
    fn write(
        &mut self,
        samples: &[Sample],
        offset: f64,
        began: Instant,
        (said, mount): &(String, Option<Mount>),
    ) -> Result<(), String> {
        let Some(out) = self.out.as_mut() else {
            return Ok(());
        };
        let e = |e: std::io::Error| format!("the acceleration file could not be written ({e})");
        let zero = out
            .zero
            .checked_duration_since(began)
            .map_or_else(|| -(began - out.zero).as_secs_f64(), |d| d.as_secs_f64());
        let on_drive = |s: &Sample| s.t + offset - zero;
        let of_drive: Vec<&Sample> = samples.iter().filter(|s| on_drive(s) >= 0.0).collect();
        if of_drive.is_empty() {
            return Ok(());
        }
        if out.file.is_none() {
            if let Some(d) = out.path.parent() {
                std::fs::create_dir_all(d).map_err(e)?;
            }
            let f = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&out.path)
                .map_err(e)?;
            let rate = match (samples.first(), samples.last()) {
                (Some(a), Some(b)) if b.t > a.t => format!(
                    "about {:.0} samples a second",
                    (samples.len() - 1) as f64 / (b.t - a.t)
                ),
                _ => "not known".into(),
            };
            let mut w = std::io::BufWriter::new(f);
            writeln!(
                w,
                "# Icarus acceleration, measured with gravity in it (at rest about {G} m/s² in all)\n# drive: {}, time_s \
                 from its first row\n# source: {said}\n# rate: {rate}\n# axes: the phone's: x to its right edge, y to its \
                 top, z out of the screen\n# mounting in the vehicle: {}\n{}",
                out.drive,
                mount_words(mount.as_ref()),
                crate::drivelog::csv_header(&COLUMNS.map(String::from))
            )
            .map_err(e)?;
            out.file = Some(w);
        }
        let f = out.file.as_mut().expect("made above");
        for s in &of_drive {
            let [x, y, z] = s.xyz;
            writeln!(f, "{:.3},{x:.4},{y:.4},{z:.4}", on_drive(s)).map_err(e)?;
        }
        f.flush().map_err(e)?;
        self.written += of_drive.len();
        Ok(())
    }
}

impl Drop for Follower {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        self.end();
    }
}

#[cfg(test)]
mod tests;
