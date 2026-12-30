//! A capture played back (ICA-127): `--adapter replay:FILE` answers Icarus's requests from what a real vehicle said in a
//! capture, so decoders, the window and the commands can be tried on a vehicle's own answers with no vehicle there.
//!
//! **The file.** Any capture Icarus reads (`icarus_core::moddata::capture::read`): a phone's Bluetooth log, a bus log,
//! or an adapter conversation written down as text (`capture::elm::transcript`, what `--record FILE` writes). It is named
//! on the command line and nowhere else: nothing looks for one in the home or the repository, and there is no default.
//! `load` reads at most `MAX_BYTES` of a regular file, and masks every VIN and every module serial number as it loads
//! (`capture::mask_vins`, `capture::mask_serials`), whatever the file held: a replay never shows one. The vehicle's VIN
//! therefore reads as seventeen asterisks, which Icarus already takes for a blank VIN (`benchmake::blank`): the vehicle
//! is not known from it, so a module-data set is named with `--set`, and a make with `--make` where a command takes one.
//!
//! **The answers.** `ReplayCar` stands where an ELM327 does (a `Port`, as the simulated vehicle is), so the link above it
//! is the ordinary `Elm` with everything that holds on an adapter: the Read-Only switch's check before a request goes
//! out, the allow-lists, the key-module fence. A request is matched by the module it goes to (the request ID and the
//! extended address byte) and its bytes; each match is answered from the capture in recorded order, starting over when
//! the recording runs out. The answers shown are those the adapter's filter lets through (the answer ID, or the wide
//! filter of a sweep's probe), long ones as ISO-TP frames, "response pending" (7F xx 78) as often as it was recorded,
//! refusals (7F) as refusals. Anything the capture does not hold is `NO DATA`. Only CAN is replayed (11-bit or 29-bit,
//! whichever the capture's first request used); K-line and J1850 requests in a capture are left out. Nothing sleeps:
//! answers come at once.
//!
//! **A replay is not a vehicle, and nothing is written to one.** A request that would change a vehicle
//! (`lock::changes_vehicle`) is never answered with success, even when the capture holds another tool's write and the
//! module's "done": only a recorded refusal comes back, otherwise `NO DATA`, so Icarus never tells me a change happened.
//! And nothing about a replay is kept as a fact about a real vehicle. The link says what it is (`Link::stand_in`), and
//! `j1979::vin` gives `MASKED_VIN` for a replayed link whether or not the capture holds a VIN, so every store keyed by
//! the VIN sees one that names no vehicle (`garage::storable`): no garage folder, no record of what its modules
//! answered, no calibration or code history, no fuel line, no name, tires or Read-Only entry; reports go where reports
//! without a vehicle go, logs that need a folder go to Icarus's state folder (`garage::logs_dir`), and a drive recorded
//! on one says so in its header (`# stand-in:`), which keeps it out of every vehicle's recordings.
//!
//! **Recording.** `Recorder` wraps any link and keeps every request with its answers on a `Tape`; `Tape::save` writes
//! them as a transcript `load` reads back, with the VIN and the serial numbers Icarus knows masked
//! (`capture::mask_vins`, `capture::mask_serials`: 09 02, 22 F190, 1A 90, 22 F18C, 1A 89, and any run of 17 VIN
//! characters). That is not everything that tells a vehicle apart: an odometer, an as-built block, a maker's own serial
//! identifier or a VIN split across identifiers stays as the module sent it, so a recording is private until I have
//! looked through it. It is written readable by me alone, never inside a git repository, and never over a file unless
//! asked (`Destination`). Adapter commands in the file only say where each request went: nothing the adapter said about
//! itself (its serial number, the battery voltage) is in it.

use crate::elm::{Answer, ObdError, Protocol};
use crate::link::{Bus, Link, Reach};
use crate::port::Port;
use icarus_core::moddata::capture::answer_ext;
use icarus_core::moddata::capture::{self, Exchange, Reply};
use icarus_core::moddata::Ids;
use std::collections::{HashMap, VecDeque};
use std::io::{self, Read as _};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The most that is read from one capture (as `icarus import` reads): a phone's Bluetooth log holds everything the
/// phone said over Bluetooth, of which the adapter's conversation is a small part.
pub const MAX_BYTES: u64 = 256 << 20;

/// The most of a capture in text (a bus log, a transcript) that is replayed: text is read into far more memory than
/// its own size (a frame or a command a line), and 32 MiB of it is already hours of a session.
pub const MAX_TEXT_BYTES: u64 = 32 << 20;

/// The most requests one replay holds, whatever the file's form.
pub const MAX_EXCHANGES: usize = 1_000_000;

/// The VIN every replay gives: seventeen asterisks, as `capture::mask_vins` leaves one. `j1979::vin` gives it for a
/// replayed link whether or not the capture holds the VIN's request, so a replay is known by its link, not by what
/// its file happens to hold.
pub const MASKED_VIN: &str = "*****************";

/// What the replayed adapter says it is (`ATI`, `ATZ`): shown wherever the adapter is named, so a report or a recording
/// made on a replay says so itself.
pub const ADAPTER: &str = "ELM327 v1.5 (Icarus replay)";

/// Whether a VIN as read holds a masked character: a replay's (`capture::mask_vins` writes `*`, which no VIN holds).
/// Nothing is kept for such a VIN as a vehicle's.
pub fn vin_is_masked(vin: &str) -> bool {
    vin.contains('*')
}

/// A capture ready to replay: its CAN exchanges, masked.
#[derive(Clone, Debug)]
pub struct Capture {
    /// The file's format in words.
    pub format: String,
    /// 29-bit CAN IDs (else 11-bit).
    pub can29: bool,
    pub exchanges: Vec<Exchange>,
    /// What was masked and what was left out, in counts and words (no content).
    pub notes: Vec<String>,
}

/// The ID every module hears.
fn functional(can29: bool) -> u32 {
    if can29 {
        0x18DB_33F1
    } else {
        0x7DF
    }
}

/// A capture's bytes made ready: read by whichever reader knows the form, masked, and cut down to the requests on the
/// CAN ID width its first one used. Text longer than `MAX_TEXT_BYTES`, and a capture of more than `MAX_EXCHANGES`
/// requests, is refused.
pub fn read(bytes: &[u8]) -> Result<Capture, String> {
    read_within(bytes, MAX_TEXT_BYTES, MAX_EXCHANGES)
}

/// `read`, within limits a test makes small.
fn read_within(bytes: &[u8], most_text: u64, most_exchanges: usize) -> Result<Capture, String> {
    if !capture::btlog::looks_binary(bytes) && bytes.len() as u64 > most_text {
        return Err(format!(
            "{} bytes of text is more than Icarus replays from one capture ({most_text}): cut it into shorter sessions",
            bytes.len()
        ));
    }
    let mut r = capture::read(bytes)?;
    if r.exchanges.len() > most_exchanges {
        return Err(format!(
            "{} requests is more than one replay holds ({most_exchanges}): cut it into shorter sessions",
            r.exchanges.len()
        ));
    }
    let vins = capture::mask_vins(&mut r.exchanges);
    let serials = capture::mask_serials(&mut r.exchanges);
    let all = r.exchanges.len();
    let Some(ids) = r.exchanges.iter().map(|e| e.ids).find(|i| *i != Ids::Kline) else {
        return Err(format!(
            "it holds no request to a module on CAN ({all} request(s) in all), so there is nothing to replay"
        ));
    };
    r.exchanges.retain(|e| e.ids == ids);
    let mut notes = r.notes;
    if vins > 0 {
        notes.push(format!("{vins} answer(s) or request(s) with a VIN: masked"));
    }
    if serials > 0 {
        notes.push(format!("{serials} with a module's serial number: masked"));
    }
    if r.exchanges.len() < all {
        notes.push(format!(
            "{} request(s) left out: not on {} CAN IDs (K-line, J1850 or the other ID width)",
            all - r.exchanges.len(),
            if ids == Ids::Can29 {
                "29-bit"
            } else {
                "11-bit"
            }
        ));
    }
    Ok(Capture {
        format: r.format,
        can29: ids == Ids::Can29,
        exchanges: r.exchanges,
        notes,
    })
}

/// Loads the capture at `path`, the file named and no other: a regular file of at most `MAX_BYTES`, in one of the forms
/// `capture::read` knows. A refusal says why; whoever names the adapter names the file.
pub fn load(path: &Path) -> Result<Capture, String> {
    let bytes = file_bytes(path, MAX_BYTES)?;
    read(&bytes).map_err(|why| {
        format!(
            "not a capture Icarus replays (a Bluetooth log, a bus log or an ELM327 transcript): {why}"
        )
    })
}

/// The bytes of the file at `path` to play back, at most `most` of them: a regular file (not a folder, a device or a
/// pipe, which have no end to read to), refused whole when it is longer. Never more than `most` is read, whatever the
/// file's size says.
pub(crate) fn file_bytes(path: &Path, most: u64) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("not a file (what is played back is a file I name)".into());
    }
    let too_long = || format!("longer than Icarus reads to play back ({most} bytes)");
    if meta.len() > most {
        return Err(too_long());
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(most + 1).read_to_end(&mut bytes))
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > most {
        return Err(too_long());
    }
    Ok(bytes)
}

/// Which exchanges answer one request, and which of them is next.
struct Turn {
    exchanges: Vec<usize>,
    next: usize,
}

/// A replayed vehicle behind a replayed ELM327 (`--adapter replay:FILE`).
pub struct ReplayCar {
    exchanges: Vec<Exchange>,
    /// By the module asked (request ID, extended address) and the request's bytes.
    turns: HashMap<(u32, Option<u8>, Vec<u8>), Turn>,
    can29: bool,
    input: Vec<u8>,
    output: VecDeque<u8>,
    echo: bool,
    headers: bool,
    spaces: bool,
    /// CAN auto-formatting (ATCAF): off, a request's first byte is ISO-TP's length byte.
    caf: bool,
    /// Where requests go (ATSH, with ATCP's priority byte on 29-bit CAN).
    header: u32,
    priority: u32,
    /// Only answers from this ID are shown (ATCRA).
    cra: Option<u32>,
    /// The receive filter and mask (ATCF, ATCM): with a mask, only answers whose ID matches the filter in its bits.
    cf: u32,
    cm: u32,
    /// The extended address byte in front of each frame (ATCEA).
    cea: Option<u8>,
    /// What is being replayed, for whoever connects (`about`).
    about: String,
}

impl ReplayCar {
    pub fn new(capture: Capture) -> ReplayCar {
        let about = format!(
            "a replay, not a vehicle ({}){}",
            capture.format,
            capture
                .notes
                .iter()
                .map(|n| format!("; {n}"))
                .collect::<String>()
        );
        let mut turns: HashMap<(u32, Option<u8>, Vec<u8>), Turn> = HashMap::new();
        for (i, e) in capture.exchanges.iter().enumerate() {
            let tx = e.tx.unwrap_or(functional(capture.can29));
            turns
                .entry((tx, e.ext, e.request.clone()))
                .or_insert(Turn {
                    exchanges: Vec::new(),
                    next: 0,
                })
                .exchanges
                .push(i);
        }
        ReplayCar {
            exchanges: capture.exchanges,
            turns,
            can29: capture.can29,
            input: Vec::new(),
            output: VecDeque::new(),
            echo: true,
            headers: false,
            spaces: true,
            caf: true,
            header: functional(capture.can29),
            priority: 0x18,
            cra: None,
            cf: 0,
            cm: 0,
            cea: None,
            about,
        }
    }

    /// What is being replayed, in words and counts (never content): which kind of file, how many requests, what was
    /// masked and what was left out. Said when it is connected to.
    pub fn about(&self) -> &str {
        &self.about
    }

    /// The capture at `path`, loaded (`load`) and ready to answer.
    pub fn open(path: &Path) -> Result<ReplayCar, String> {
        load(path).map(ReplayCar::new)
    }

    /// The ELM327 protocol number of the capture's CAN: 6 (11-bit, 500 kbit/s) or 7 (29-bit). The bit rate is not in a
    /// capture and changes nothing here.
    pub fn protocol_number(&self) -> u8 {
        if self.can29 {
            7
        } else {
            6
        }
    }

    fn hex(&self, b: &[u8]) -> String {
        b.iter()
            .map(|x| format!("{x:02X}"))
            .collect::<Vec<_>>()
            .join(if self.spaces { " " } else { "" })
    }

    /// One message as the adapter prints it: with headers, its ISO-TP frames, each after the sender's ID (and the
    /// extended address byte when one is set); without, the bytes, a long message in the adapter's own layout.
    fn lines(&self, from: u32, payload: &[u8]) -> Vec<String> {
        if payload.is_empty() || payload.len() > 0xFFF {
            return Vec::new();
        }
        let sep = if self.spaces { " " } else { "" };
        if !self.headers {
            if payload.len() <= 7 {
                return vec![self.hex(payload)];
            }
            let mut out = vec![format!("{:03X}", payload.len())];
            out.push(format!("0:{sep}{}", self.hex(&payload[..6])));
            for (i, chunk) in payload[6..].chunks(7).enumerate() {
                out.push(format!("{:X}:{sep}{}", (i + 1) & 0x0F, self.hex(chunk)));
            }
            return out;
        }
        let header = if from <= 0x7FF {
            format!("{from:03X}")
        } else {
            self.hex(&from.to_be_bytes())
        };
        frames(answer_ext(self.header, self.cea), payload)
            .iter()
            .map(|f| format!("{header}{sep}{}", self.hex(f)))
            .collect()
    }

    /// What the capture answers `req`, sent where the adapter points now.
    fn answer(&mut self, req: &[u8]) -> Vec<String> {
        let no_data = || vec!["NO DATA".to_string()];
        let Some(turn) = self.turns.get_mut(&(self.header, self.cea, req.to_vec())) else {
            return no_data();
        };
        let (now, after) = (
            turn.exchanges[turn.next],
            (turn.next + 1) % turn.exchanges.len(),
        );
        let e = &self.exchanges[now];
        // an answer that does not name its sender (a capture without headers) came from the ID the adapter listened to,
        // else the module's usual answer ID, else the engine computer's (a request to every module)
        let sender =
            e.rx.or_else(|| capture::usual_rx(e.ids, self.header, e.ext))
                .unwrap_or(if self.can29 { 0x18DA_F110 } else { 0x7E8 });
        let sid = req.first().copied().unwrap_or(0);
        let mut said: Vec<(u32, Vec<u8>)> = (0..e.pending)
            .map(|_| (sender, vec![0x7F, sid, 0x78]))
            .collect();
        said.extend(
            e.replies
                .iter()
                .map(|r| (r.from.unwrap_or(sender), r.data.clone())),
        );
        let recorded = !said.is_empty();
        if crate::lock::changes_vehicle(req) {
            // nothing is written to a replay: a recorded "done" (or "still working") is never said again, only a "no"
            said.retain(|(_, d)| d.len() >= 3 && d[0] == 0x7F && d[2] != 0x78);
        }
        match (self.cra, self.cm) {
            (Some(only), _) => said.retain(|(from, _)| *from == only),
            (None, 0) => {}
            (None, m) => said.retain(|(from, _)| from & m == self.cf & m),
        }
        let lines: Vec<String> = said
            .iter()
            .flat_map(|(from, d)| self.lines(*from, d))
            .collect();
        // an answer the adapter's filter hid (or a write's "done", never said) was not given: it is still the next
        if lines.is_empty() && recorded {
            return no_data();
        }
        if let Some(turn) = self.turns.get_mut(&(self.header, self.cea, req.to_vec())) {
            turn.next = after;
        }
        if lines.is_empty() {
            return no_data();
        }
        lines
    }

    fn say(&mut self, lines: &[String]) {
        for l in lines {
            self.output.extend(l.as_bytes());
            self.output.push_back(b'\r');
        }
        self.output.extend(b"\r>");
    }

    fn reset(&mut self) {
        (self.echo, self.headers, self.spaces, self.caf) = (true, false, true, true);
        (self.header, self.priority) = (functional(self.can29), 0x18);
        (self.cra, self.cf, self.cm, self.cea) = (None, 0, 0, None);
    }

    /// One command line: the adapter's settings a request's meaning depends on are kept, the rest of an ELM327's
    /// setup is answered `OK`, and what a replay has no answer for (the battery's voltage, an STN chip's commands,
    /// watching the bus) is `?`, as an adapter answers a command it does not know.
    fn handle(&mut self, cmd: &str) {
        let raw = cmd.trim();
        if self.echo {
            self.output.extend(raw.as_bytes());
            self.output.push_back(b'\r');
        }
        let c: String = raw
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_uppercase();
        let ok = vec!["OK".to_string()];
        let unknown = vec!["?".to_string()];
        let id = |digits: &str| {
            u32::from_str_radix(digits, 16)
                .ok()
                .filter(|_| matches!(digits.len(), 3 | 8))
        };
        let reply = match c.as_str() {
            "ATZ" | "ATWS" => {
                self.reset();
                vec![String::new(), ADAPTER.to_string()]
            }
            "ATD" => {
                self.reset();
                ok
            }
            "ATI" => vec![ADAPTER.to_string()],
            "ATDPN" => vec![format!("A{}", self.protocol_number())],
            "ATE0" | "ATE1" => {
                self.echo = c.ends_with('1');
                ok
            }
            "ATH0" | "ATH1" => {
                self.headers = c.ends_with('1');
                ok
            }
            "ATS0" | "ATS1" => {
                self.spaces = c.ends_with('1');
                ok
            }
            "ATCAF0" | "ATCAF1" => {
                self.caf = c.ends_with('1');
                ok
            }
            "ATL0" | "ATL1" | "ATCFC0" | "ATCFC1" => ok,
            "ATCRA" | "ATAR" => {
                (self.cra, self.cf, self.cm) = (None, 0, 0);
                ok
            }
            "ATCEA" => {
                self.cea = None;
                ok
            }
            _ if c.starts_with("ATCEA") => match u8::from_str_radix(&c[5..], 16) {
                Ok(a) if c.len() == 7 => {
                    self.cea = Some(a);
                    ok
                }
                _ => unknown,
            },
            _ if c.starts_with("ATCRA") => match id(&c[5..]) {
                Some(rx) => {
                    self.cra = Some(rx);
                    ok
                }
                None => unknown,
            },
            _ if c.starts_with("ATCF") => match id(&c[4..]) {
                Some(f) => {
                    self.cf = f;
                    ok
                }
                None => unknown,
            },
            _ if c.starts_with("ATCM") => match id(&c[4..]) {
                Some(m) => {
                    self.cm = m;
                    ok
                }
                None => unknown,
            },
            _ if c.starts_with("ATCP") => match u32::from_str_radix(&c[4..], 16) {
                Ok(p) if c.len() == 6 && p <= 0x1F => {
                    self.priority = p;
                    if self.can29 {
                        self.header = p << 24 | (self.header & 0xFF_FFFF);
                    }
                    ok
                }
                _ => unknown,
            },
            _ if c.starts_with("ATSH") => {
                let digits = &c[4..];
                match (u32::from_str_radix(digits, 16), digits.len(), self.can29) {
                    (Ok(h), 3, false) => {
                        self.header = h;
                        ok
                    }
                    (Ok(h), 6, true) => {
                        self.header = self.priority << 24 | h;
                        ok
                    }
                    (Ok(h), 8, true) if h <= 0x1FFF_FFFF => {
                        self.header = h;
                        ok
                    }
                    _ => unknown,
                }
            }
            _ if [
                "ATSP", "ATTP", "ATST", "ATAT", "ATTA", "ATFCSH", "ATFCSD", "ATFCSM",
            ]
            .iter()
            .any(|p| c.starts_with(p)) =>
            {
                ok
            }
            _ if c.starts_with("AT") || c.starts_with("ST") => unknown,
            _ if c.len() >= 2 && c.chars().all(|ch| ch.is_ascii_hexdigit()) => {
                // an odd digit after the bytes is how many lines to answer with (the response count)
                let count = (c.len() % 2 == 1)
                    .then(|| usize::from_str_radix(&c[c.len() - 1..], 16).unwrap_or(0))
                    .filter(|n| *n > 0);
                let req: Vec<u8> = (0..c.len() - 1)
                    .step_by(2)
                    .filter_map(|i| u8::from_str_radix(&c[i..i + 2], 16).ok())
                    .collect();
                let most = if self.cea.is_some() { 6 } else { 7 };
                let mut lines = match (self.caf, req.first().map(|b| *b as usize)) {
                    // more than one CAN frame carries: an ELM327 sends single frames only
                    (true, _) if req.len() > most => unknown,
                    (true, _) => self.answer(&req),
                    // auto-formatting off: the bytes are the frame, its first the length of the request
                    (false, Some(len @ 1..=7)) if req.len() > len => self.answer(&req[1..=len]),
                    (false, _) => vec!["NO DATA".to_string()],
                };
                if let Some(n) = count {
                    lines.truncate(n);
                }
                lines
            }
            _ => unknown,
        };
        self.say(&reply);
    }
}

/// A message's ISO-TP frames, each with the extended address byte first when there is one (one byte less of data then).
fn frames(ext: Option<u8>, payload: &[u8]) -> Vec<Vec<u8>> {
    let room = if ext.is_some() { 6 } else { 7 };
    let frame = |pci: &[u8], data: &[u8]| -> Vec<u8> {
        ext.iter().chain(pci).chain(data).copied().collect()
    };
    if payload.len() <= room {
        return vec![frame(&[payload.len() as u8], payload)];
    }
    let first = room - 1;
    let mut out = vec![frame(
        &[0x10 | (payload.len() >> 8) as u8, payload.len() as u8],
        &payload[..first],
    )];
    for (i, chunk) in payload[first..].chunks(room).enumerate() {
        out.push(frame(&[0x20 | ((i + 1) as u8 & 0x0F)], chunk));
    }
    out
}

impl Port for ReplayCar {
    fn send(&mut self, data: &[u8]) -> io::Result<()> {
        for &b in data {
            if b == b'\r' {
                let cmd = String::from_utf8_lossy(&std::mem::take(&mut self.input)).to_string();
                self.handle(&cmd);
            } else if b != b'\n' && self.input.len() < 4096 {
                self.input.push(b);
            }
        }
        Ok(())
    }

    fn recv(&mut self, buf: &mut [u8], _timeout: Duration) -> io::Result<usize> {
        let n = buf.len().min(self.output.len());
        for (slot, b) in buf.iter_mut().zip(self.output.drain(..n)) {
            *slot = b;
        }
        Ok(n)
    }

    fn stand_in(&self) -> Option<crate::link::StandIn> {
        Some(crate::link::StandIn::Replay)
    }

    /// A file reaches no vehicle and has no radio link to lose, so it counts as wired, as the simulated vehicle does:
    /// what is refused over Bluetooth is not refused here for that reason, and then finds nothing to write to.
    fn wired(&self) -> bool {
        true
    }
}

/// The most exchanges a tape keeps (a long live view asks tens of requests a second): what comes after is not kept, and
/// the file says so.
pub const TAPE_MOST: usize = 200_000;

#[derive(Default)]
struct Kept {
    exchanges: Vec<Exchange>,
    /// Requests that came after the tape was full.
    lost: usize,
}

/// What a `Recorder` kept, shared with whoever saves it when the session ends.
#[derive(Clone, Default)]
pub struct Tape(Arc<Mutex<Kept>>);

impl Tape {
    pub fn new() -> Tape {
        Tape::default()
    }

    fn kept(&self) -> std::sync::MutexGuard<'_, Kept> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn keep(&self, e: Exchange) {
        let mut k = self.kept();
        if k.exchanges.len() < TAPE_MOST {
            k.exchanges.push(e);
        } else {
            k.lost += 1;
        }
    }

    /// How many requests are on the tape.
    pub fn len(&self) -> usize {
        self.kept().exchanges.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// How many requests came after the tape was full (`TAPE_MOST`) and are not on it.
    pub fn lost(&self) -> usize {
        self.kept().lost
    }

    /// The session as a transcript `load` reads back (`capture::elm::transcript`'s form), with every VIN and module
    /// serial number masked.
    pub fn text(&self) -> String {
        let k = self.kept();
        let mut exchanges = k.exchanges.clone();
        capture::mask_vins(&mut exchanges);
        capture::mask_serials(&mut exchanges);
        let can29 = exchanges.first().is_some_and(|e| e.ids == Ids::Can29);
        let mut out = vec![
            "# Icarus session recording: an ELM327 transcript, which --adapter replay:FILE plays back.".to_string(),
            "# VINs and module serial numbers are masked (*). The adapter commands only say where each request went."
                .to_string(),
        ];
        if k.lost > 0 {
            out.push(format!(
                "# The session went on for {} more request(s) than a recording keeps ({TAPE_MOST}).",
                k.lost
            ));
        }
        let mut said = |command: String, answer: Vec<String>| {
            out.push(format!(">{command}"));
            out.extend(answer);
        };
        let ok = || vec!["OK".to_string()];
        said(format!("ATSP{}", if can29 { 7 } else { 6 }), ok());
        said("ATH1".into(), ok());
        // where the adapter points: (request ID, answer ID, extended address); not known before the first request
        let mut at: Option<(u32, Option<u32>, Option<u8>)> = None;
        for e in &exchanges {
            let tx = e.tx.unwrap_or(functional(can29));
            if at.map(|a| a.0) != Some(tx) {
                if can29 {
                    said(format!("ATCP{:02X}", (tx >> 24) & 0x1F), ok());
                    said(format!("ATSH{:06X}", tx & 0xFF_FFFF), ok());
                } else {
                    said(format!("ATSH{tx:03X}"), ok());
                }
            }
            if at.map(|a| a.1) != Some(e.rx) {
                said(
                    match e.rx {
                        Some(rx) if can29 => format!("ATCRA{rx:08X}"),
                        Some(rx) => format!("ATCRA{rx:03X}"),
                        None => "ATCRA".into(),
                    },
                    ok(),
                );
            }
            if at.map(|a| a.2) != Some(e.ext) {
                said(
                    match e.ext {
                        Some(a) => format!("ATCEA{a:02X}"),
                        None => "ATCEA".into(),
                    },
                    ok(),
                );
            }
            at = Some((tx, e.rx, e.ext));
            let hex = |b: &[u8]| capture::hex(b);
            let mut answer: Vec<String> = Vec::new();
            for r in &e.replies {
                let from = r.from.or(e.rx).unwrap_or(0);
                let header = if can29 {
                    format!("{from:08X}")
                } else {
                    format!("{from:03X}")
                };
                answer.extend(
                    frames(answer_ext(tx, e.ext), &r.data)
                        .iter()
                        .map(|f| format!("{header} {}", hex(f))),
                );
            }
            if answer.is_empty() {
                answer.push("NO DATA".into());
            }
            said(
                e.request.iter().map(|b| format!("{b:02X}")).collect(),
                answer,
            );
        }
        out.join("\n") + "\n"
    }

    /// Writes the session (`text`) to the file `to` was reserved for, whole or not at all: into the file made beside
    /// it when it was reserved, flushed to the disk, then put in place. Without `--record-replace` it is put in place
    /// only if nothing is there (a hard link, or a rename that replaces nothing, either of which fails when a file
    /// appeared since the reservation); with it, renamed over what is there. Returns how many requests were written.
    pub fn save(&self, mut to: Destination) -> Result<usize, String> {
        use std::io::Write as _;
        let shown = to.path.display().to_string();
        let mut file = to.file.take().ok_or("the recording was saved already")?;
        file.write_all(self.text().as_bytes())
            .and_then(|()| file.sync_all())
            .map_err(|e| format!("{shown}: {e}"))?;
        drop(file);
        if to.replace {
            std::fs::rename(&to.temp, &to.path).map_err(|e| format!("{shown}: {e}"))?;
        } else {
            let appeared = || {
                format!(
                    "{shown} appeared while the session ran, and a recording never replaces a file unless asked \
                     (--record-replace): the session was not written"
                )
            };
            match std::fs::hard_link(&to.temp, &to.path) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(appeared()),
                // a folder that takes no hard links: a rename that replaces nothing
                Err(_) => match rename_new(&to.temp, &to.path) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => return Err(appeared()),
                    Err(e) => return Err(format!("{shown}: {e}")),
                },
            }
        }
        // the name itself, on the disk
        if let Some(d) = to
            .path
            .parent()
            .and_then(|d| std::fs::File::open(dir_of(d)).ok())
        {
            let _ = d.sync_all();
        }
        Ok(self.len())
    }
}

/// `from` renamed to `to` only if nothing is at `to` (Linux's `renameat2` with `RENAME_NOREPLACE`).
fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt as _;
    let c = |p: &Path| {
        std::ffi::CString::new(p.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a path with a NUL in it"))
    };
    let (from, to) = (c(from)?, c(to)?);
    // SAFETY: both are NUL-terminated strings that live through the call; AT_FDCWD reads them against the current folder
    let r = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if r == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// A folder as a path that opens: a bare file name's folder is the current one.
fn dir_of(parent: &Path) -> &Path {
    if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    }
}

/// The git working tree `dir` is in, if it is in one: the nearest folder above it (or itself) that holds `.git`.
fn work_tree_of(dir: &Path) -> Option<std::path::PathBuf> {
    let dir = dir.canonicalize().ok()?;
    dir.ancestors()
        .find(|d| d.join(".git").symlink_metadata().is_ok())
        .map(Path::to_path_buf)
}

/// Where a session recording will be written (`--record FILE`), made sure of before the adapter is opened, so a
/// session is not run and then lost: `reserve` checks the file may be written and makes the file the session is
/// written into, beside it. Dropped without a save, that file is removed.
pub struct Destination {
    path: std::path::PathBuf,
    replace: bool,
    /// The file beside `path` the session is written into first.
    temp: std::path::PathBuf,
    file: Option<std::fs::File>,
}

impl Destination {
    /// Reserves `path` for a recording. Refused, in words: in a guest session (nothing of a vehicle is written); a
    /// folder; a file that is there already, unless `replace`; a folder that is not there or cannot be written; and a
    /// place inside a git repository's working tree, since a recording is a vehicle's conversation and must not be
    /// committed by accident (it is masked, not anonymous). The file made beside it has a name nobody can guess, is
    /// made only if no file of that name is there, and is readable by me alone (mode 0600), as the recording is.
    pub fn reserve(path: &Path, replace: bool) -> Result<Destination, String> {
        use std::os::unix::fs::OpenOptionsExt as _;
        crate::guest::writes("a session recording")?;
        let shown = path.display();
        if path.is_dir() {
            return Err(format!("{shown}: a folder, not a file to record into"));
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or(format!("{shown}: not a file's name to record into"))?;
        let dir = dir_of(path.parent().unwrap_or(Path::new("")));
        if !dir.is_dir() {
            return Err(format!(
                "{shown}: its folder {} is not there (a recording makes no folders)",
                dir.display()
            ));
        }
        if let Some(tree) = work_tree_of(dir) {
            return Err(format!(
                "{shown} is inside a git repository ({}): a session recording is a vehicle's conversation and stays \
                 out of repositories; name a file somewhere else",
                tree.display()
            ));
        }
        if !replace && path.symlink_metadata().is_ok() {
            return Err(format!(
                "{shown} is there already, and a recording never replaces a file unless asked (--record-replace)"
            ));
        }
        // a name of the process's own randomness (the standard library seeds each hasher's keys from the system's)
        let unguessable = || {
            use std::hash::{BuildHasher as _, Hasher as _};
            std::collections::hash_map::RandomState::new()
                .build_hasher()
                .finish()
        };
        let mut last = None;
        for _ in 0..8 {
            let temp = dir.join(format!(".{name}.{:016x}.new", unguessable()));
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&temp)
            {
                Ok(file) => {
                    return Ok(Destination {
                        path: path.to_path_buf(),
                        replace,
                        temp,
                        file: Some(file),
                    })
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => last = Some(e),
                Err(e) => {
                    return Err(format!(
                        "{shown}: its folder {} cannot be written to: {e}",
                        dir.display()
                    ))
                }
            }
        }
        Err(format!(
            "{shown}: no file could be made beside it: {}",
            last.map(|e| e.to_string()).unwrap_or_default()
        ))
    }

    /// The file the recording goes to.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Destination {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.temp);
    }
}

/// A link whose requests and answers are kept on a tape (`--record FILE`): every request that went out, to every
/// module or to one, with what came back or that nothing did. A request the link refused before sending (the Read-Only
/// switch, a request it cannot send), one it answered from the vehicle's record without sending (`Link::spared`: a read
/// the vehicle refused for good before) and an adapter's own trouble are not part of the vehicle's conversation and are
/// left out, as are requests on Ford's medium-speed CAN (a capture names one bus).
pub struct Recorder {
    link: Box<dyn Link>,
    tape: Tape,
    can29: bool,
    ext: Option<u8>,
    bus: Bus,
}

impl Recorder {
    /// `link`, recorded onto `tape`. Only a link on CAN is recorded: a transcript names modules by their CAN IDs.
    pub fn new(link: Box<dyn Link>, tape: Tape) -> Result<Recorder, String> {
        let can29 = match link.protocol() {
            Protocol::Can11At500 | Protocol::Can11At250 => false,
            Protocol::Can29At500 | Protocol::Can29At250 => true,
            p => {
                return Err(format!(
                    "--record keeps a session on CAN only; this vehicle uses {}",
                    p.describe()
                ))
            }
        };
        Ok(Recorder {
            link,
            tape,
            can29,
            ext: None,
            bus: Bus::Main,
        })
    }

    fn keep(
        &self,
        target: Option<(u32, u32)>,
        request: &[u8],
        got: &Result<Vec<Answer>, ObdError>,
    ) {
        if self.bus != Bus::Main {
            return;
        }
        let (replies, problem) = match got {
            Ok(answers) => (
                answers
                    .iter()
                    .map(|a| Reply {
                        from: u32::from_str_radix(&a.from, 16).ok(),
                        data: a.data.clone(),
                    })
                    .collect(),
                None,
            ),
            Err(ObdError::NoData) | Err(ObdError::Timeout(_)) => {
                (Vec::new(), Some("NO DATA".to_string()))
            }
            Err(_) => return,
        };
        self.tape.keep(Exchange {
            at: 0.0,
            clock: None,
            ids: if self.can29 { Ids::Can29 } else { Ids::Can11 },
            tx: target.map(|t| t.0),
            ext: target.and(self.ext),
            rx: target.map(|t| t.1),
            request: request.to_vec(),
            replies,
            problem,
            pending: 0,
            masked: false,
            serial_masked: false,
            kline: None,
        });
    }
}

impl Link for Recorder {
    fn request(&mut self, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        let r = self.link.request(data);
        self.keep(None, data, &r);
        r
    }
    fn request_counted(&mut self, data: &[u8], frames: usize) -> Result<Vec<Answer>, ObdError> {
        let r = self.link.request_counted(data, frames);
        self.keep(None, data, &r);
        r
    }
    fn take_asked_again(&mut self) -> usize {
        self.link.take_asked_again()
    }
    fn request_to(&mut self, tx: u32, rx: u32, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        let spared = self.link.spared();
        let r = self.link.request_to(tx, rx, data);
        // a read the vehicle's record spared was answered from memory: nothing went out, so nothing goes on the tape
        if self.link.spared() == spared {
            self.keep(Some((tx, rx)), data, &r);
        }
        r
    }
    fn probe(&mut self, tx: u32, rx: u32, data: &[u8]) -> Result<Vec<Answer>, ObdError> {
        let spared = self.link.spared();
        let r = self.link.probe(tx, rx, data);
        if self.link.spared() == spared {
            self.keep(Some((tx, rx)), data, &r);
        }
        r
    }
    fn protocol(&self) -> Protocol {
        self.link.protocol()
    }
    fn adapter(&self) -> String {
        self.link.adapter()
    }
    fn voltage(&mut self) -> Option<f64> {
        self.link.voltage()
    }
    fn wired(&self) -> bool {
        self.link.wired()
    }
    fn stand_in(&self) -> Option<crate::link::StandIn> {
        self.link.stand_in()
    }
    fn set_ext(&mut self, ext: Option<u8>) -> Result<(), ObdError> {
        self.link.set_ext(ext)?;
        self.ext = ext;
        Ok(())
    }
    fn reach(&self) -> Reach {
        self.link.reach()
    }
    fn set_bus(&mut self, bus: Bus) -> Result<(), ObdError> {
        self.link.set_bus(bus)?;
        self.bus = bus;
        Ok(())
    }
    fn take_dropped(&mut self) -> Vec<String> {
        self.link.take_dropped()
    }
    fn take_outcomes(&mut self) -> Vec<crate::record::Outcome> {
        self.link.take_outcomes()
    }
    fn remember(&mut self, record: &crate::record::Record) {
        self.link.remember(record)
    }
    fn forget(&mut self, tx: u32, ext: Option<u8>) {
        self.link.forget(tx, ext)
    }
    fn spared(&self) -> usize {
        self.link.spared()
    }
    fn bench_make(&self) -> Option<String> {
        self.link.bench_make()
    }
    fn keep_bench_make(&mut self, make: Option<String>) -> bool {
        self.link.keep_bench_make(make)
    }
    fn obd_on_uds(&self) -> bool {
        self.link.obd_on_uds()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::Elm;
    use crate::j1979;
    use crate::sim::SimCar;
    use crate::uds::{self, DataAnswer};

    /// A VIN for the tests: the textbook example of a check digit, no vehicle's.
    const VIN: &str = "1M8GDM9AXKP042788";

    /// A capture written by hand for these tests (an adapter transcript): every identifier and value is made up.
    /// The VIN (09 02, 22 F190) and a serial number (22 F18C) are in it unmasked, as a capture of another tool has
    /// them; so are another tool's writes (04, 2E) with the modules' "done", and one it was refused (14).
    const CAPTURE: &str = "\
# made up for the tests
>ATZ
ELM327 v1.5
>ATH1
OK
>0902
7E8 10 14 49 02 01 31 4D 38
7E8 21 47 44 4D 39 41 58 4B
7E8 22 50 30 34 32 37 38 38
>010C
7E8 04 41 0C 1F 40
7E9 04 41 0C 00 00
>010C
7E8 04 41 0C 2E E0
>04
7E8 01 44
>ATSH 7E0
OK
>ATCRA 7E8
OK
>22 12 34
7E8 10 0D 62 12 34 01 02 03
7E8 21 04 05 06 07 08 09 0A
>22 12 35
7E8 03 7F 22 78
7E8 04 62 12 35 2A
>22 12 36
7E8 03 7F 22 31
>22 F1 90
7E8 10 14 62 F1 90 31 4D 38
7E8 21 47 44 4D 39 41 58 4B
7E8 22 50 30 34 32 37 38 38
>22 F1 8C
7E8 10 0B 62 F1 8C 53 4E 31
7E8 21 32 33 34 35 36
>3E 00
7E8 02 7E 00
>ATSH 7C0
OK
>ATCRA 7C8
OK
>2E A0 01 01
7C8 03 6E A0 01
>14 FF FF FF
7C8 03 7F 14 22
>10 03
7C8 06 50 03 00 32 01 F4
>ATSH 750
OK
>ATCRA 758
OK
>ATCEA 40
OK
>21 01
758 40 10 08 61 01 11 22 33
758 40 21 44 55 66
";

    fn car(text: &str) -> ReplayCar {
        ReplayCar::new(read(text.as_bytes()).unwrap())
    }

    /// The link over a replayed capture, opened as `elm::connect_target` opens `replay:FILE`.
    fn link(text: &str) -> Elm {
        let car = car(text);
        let protocol = car.protocol_number();
        Elm::listen(Box::new(car), protocol).unwrap()
    }

    fn data(r: Result<Vec<Answer>, ObdError>) -> Vec<Vec<u8>> {
        r.unwrap().into_iter().map(|a| a.data).collect()
    }

    /// A folder of this test's own in the temporary folder.
    /// Removed when the test ends (ICA-240: a failing test's too).
    fn folder(tag: &str) -> crate::TestDir {
        crate::TestDir::new(&format!("replay-{tag}"))
    }

    /// ICA-127: a request is answered by the module it goes to and its bytes, in recorded order, starting over when the
    /// recording runs out; what the capture does not hold, another module or an answer ID it did not come from, is no
    /// answer. The replayed adapter says what it is, has no battery to measure and counts as a cable.
    #[test]
    fn a_capture_answers_by_module_and_request_in_recorded_order_and_starts_over() {
        let about = car(CAPTURE).about().to_string();
        assert!(
            about.starts_with(
                "a replay, not a vehicle (ELM327 transcript (text)); 14 request(s); 9 adapter command(s)"
            ),
            "{about}"
        );
        assert!(
            about.contains("VIN: masked") && !about.contains(VIN),
            "{about}"
        );
        let mut elm = link(CAPTURE);
        assert_eq!(elm.protocol, Protocol::Can11At500);
        let rpm = |elm: &mut Elm| {
            j1979::read(elm, 0x0C)
                .unwrap()
                .into_iter()
                .map(|r| (r.from, r.value))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            rpm(&mut elm),
            [("7E8".to_string(), 2000.0), ("7E9".to_string(), 0.0)]
        );
        assert_eq!(rpm(&mut elm), [("7E8".to_string(), 3000.0)]);
        assert_eq!(rpm(&mut elm).len(), 2, "the recording starts over");
        assert!(matches!(elm.request(&[0x01, 0x0D]), Err(ObdError::NoData)));
        let long = [0x62, 0x12, 0x34, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
        assert_eq!(
            data(elm.request_to(0x7E0, 0x7E8, &[0x22, 0x12, 0x34])),
            [long]
        );
        // the same bytes to another module, and from an answer ID the capture's answer did not come from
        assert!(matches!(
            elm.request_to(0x7E1, 0x7E9, &[0x22, 0x12, 0x34]),
            Err(ObdError::NoData)
        ));
        assert!(matches!(
            elm.request_to(0x7E0, 0x7E9, &[0x22, 0x12, 0x34]),
            Err(ObdError::NoData)
        ));
        // the module's requests were not used up by what was asked of others
        assert_eq!(
            data(elm.request_to(0x7E0, 0x7E8, &[0x22, 0x12, 0x34])),
            [long]
        );
        assert_eq!(Link::adapter(&elm), ADAPTER);
        assert_eq!(Link::voltage(&mut elm), None);
        assert!(Link::wired(&elm));
        assert!(!Link::reach(&elm).ms_can && !Link::reach(&elm).can29);
    }

    /// ICA-127: "response pending" comes back as often as it was recorded, before the answer; a refusal comes back
    /// as the refusal it was; a module behind a gateway answers under its address byte and not without it; and a
    /// sweep's probe hears the module through the wide filter.
    #[test]
    fn pending_answers_refusals_and_a_module_behind_a_gateway_come_back_as_recorded() {
        let mut elm = link(CAPTURE);
        assert_eq!(
            data(elm.request_to(0x7E0, 0x7E8, &[0x22, 0x12, 0x35])),
            [vec![0x7F, 0x22, 0x78], vec![0x62, 0x12, 0x35, 0x2A]]
        );
        // the reader above waits "response pending" out and takes the answer after it
        assert_eq!(
            uds::read_data(&mut elm, 0x7E0, 0x7E8, 0x22, 0x1235).unwrap(),
            DataAnswer::Data(vec![0x2A])
        );
        assert_eq!(
            uds::read_data(&mut elm, 0x7E0, 0x7E8, 0x22, 0x1236).unwrap(),
            DataAnswer::Refused(0x31)
        );
        elm.set_ext(Some(0x40));
        assert_eq!(
            data(elm.request_to(0x750, 0x758, &[0x21, 0x01])),
            [vec![0x61, 0x01, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66]]
        );
        elm.set_ext(Some(0x2A));
        assert!(matches!(
            elm.request_to(0x750, 0x758, &[0x21, 0x01]),
            Err(ObdError::NoData)
        ));
        elm.set_ext(None);
        assert!(matches!(
            elm.request_to(0x750, 0x758, &[0x21, 0x01]),
            Err(ObdError::NoData)
        ));
        let heard = elm.probe(0x7E0, 0x7E8, &[0x3E, 0x00]).unwrap();
        assert!(heard
            .iter()
            .any(|a| a.from == "7E8" && a.data == [0x7E, 0x00]));
        assert!(elm.no_wide().is_none(), "the wide filter was taken");
        // a module the capture never heard from is not found
        assert!(elm.probe(0x7B0, 0x7B8, &[0x3E, 0x00]).unwrap().is_empty());
    }

    /// ICA-127: the loader masks the VIN and a module's serial number whatever the file held, so a replay never
    /// shows either: the VIN reads as asterisks, which Icarus takes for a blank VIN and for no vehicle's.
    #[test]
    fn the_loader_masks_the_vin_and_a_serial_number() {
        let capture = read(CAPTURE.as_bytes()).unwrap();
        let holds = |hay: &[u8], needle: &[u8]| hay.windows(needle.len()).any(|w| w == needle);
        for e in &capture.exchanges {
            let said: Vec<u8> = e.replies.iter().flat_map(|r| r.data.clone()).collect();
            assert!(!holds(&said, VIN.as_bytes()) && !holds(&said, b"SN123456"));
            assert!(
                !holds(&said, &VIN.as_bytes()[..8]),
                "not a part of it either"
            );
        }
        assert!(capture.notes.iter().any(|n| n.contains("VIN: masked")));
        assert!(capture
            .notes
            .iter()
            .any(|n| n.contains("serial number: masked")));
        let mut elm = link(CAPTURE);
        let vin = j1979::vin(&mut elm).unwrap().unwrap();
        assert_eq!(vin, "*".repeat(17));
        assert_eq!(vin, MASKED_VIN);
        assert!(vin_is_masked(&vin) && crate::garage::no_vehicle(&vin));
        assert!(!crate::garage::storable(&vin));
        assert!(crate::benchmake::blank(&vin));
        assert!(!vin_is_masked(VIN) && !vin_is_masked(crate::sim::VIN));
        for id in [[0xF1, 0x90], [0xF1, 0x8C]] {
            let a = data(elm.request_to(0x7E0, 0x7E8, &[0x22, id[0], id[1]])).remove(0);
            assert_eq!(a[..3], [0x62, id[0], id[1]]);
            assert!(a.len() > 3 && a[3..].iter().all(|b| *b == b'*'), "{a:02X?}");
        }
    }

    /// ICA-127: nothing is written to a replay. A request that would change a vehicle is never answered with the
    /// "done" another tool got in the capture (clearing codes, a setting written, a session opened): the adapter says
    /// NO DATA, so Icarus reports no change. A recorded refusal of a write is still a refusal. Reads beside them
    /// are untouched.
    #[test]
    fn a_write_is_never_answered_as_done_whatever_the_capture_holds() {
        // at the adapter itself, under every check Icarus makes above it
        let mut car = car(CAPTURE);
        let mut say = |cmd: &str| {
            car.send(format!("{cmd}\r").as_bytes()).unwrap();
            let mut buf = [0u8; 512];
            let n = car.recv(&mut buf, Duration::ZERO).unwrap();
            String::from_utf8_lossy(&buf[..n]).replace(['\r', '>'], " ")
        };
        say("ATE0");
        say("ATH1");
        assert!(say("010C").contains("7E8 04 41 0C 1F 40"));
        assert_eq!(say("04").trim(), "NO DATA");
        say("ATSH7C0");
        assert_eq!(say("2EA00101").trim(), "NO DATA");
        assert_eq!(say("1003").trim(), "NO DATA");
        assert_eq!(say("14FFFFFF").trim(), "7C8 03 7F 14 22");
        // the same through the link, as the write paths ask
        let mut elm = link(CAPTURE);
        assert!(matches!(elm.request(&[0x04]), Err(ObdError::NoData)));
        assert!(matches!(
            elm.request_to(0x7C0, 0x7C8, &[0x2E, 0xA0, 0x01, 0x01]),
            Err(ObdError::NoData)
        ));
        assert_eq!(
            data(elm.request_to(0x7C0, 0x7C8, &[0x14, 0xFF, 0xFF, 0xFF])),
            [vec![0x7F, 0x14, 0x22]]
        );
        // and the Read-Only floor holds on a replay as on any adapter: nothing is sent at all
        crate::lock::hold_session_read_only();
        assert!(matches!(elm.request(&[0x04]), Err(ObdError::ReadOnly(_))));
    }

    /// ICA-127: a file that is not a capture is refused in words that name it, never a panic: missing, a folder,
    /// empty, binary, cut short, text of another kind, a capture with nothing on CAN, and one longer than is read
    /// (of which no more than the limit is read).
    #[test]
    fn a_file_that_is_no_capture_is_refused_in_words() {
        let dir = folder("broken");
        let refused = |name: &str, bytes: &[u8]| {
            let p = dir.join(name);
            std::fs::write(&p, bytes).unwrap();
            load(&p).err().unwrap_or_else(|| panic!("{name} loaded"))
        };
        assert!(load(&dir.join("missing.txt")).is_err());
        assert!(load(&dir).unwrap_err().contains("not a file"));
        for (name, bytes) in [
            ("empty.txt", &b""[..]),
            (
                "binary.bin",
                &[0x00, 0xFF, 0x13, 0x37, 0x80, 0x81, 0xFE][..],
            ),
            // a pcap's first bytes and nothing after them, and a PacketLogger record that says it is longer than the file
            ("cut.pcap", &[0xD4, 0xC3, 0xB2, 0xA1, 0x02, 0x00][..]),
            (
                "cut.pklg",
                &[0x00, 0x00, 0x00, 0x40, 0x00, 0x00, 0x00, 0x01, 0x02][..],
            ),
            ("notes.txt", &b"a shopping list\nnot a capture\n"[..]),
            ("drive.csv", &b"time_s,\"Engine speed [rpm]\"\n0,700\n"[..]),
            ("prompt.txt", &b">\n>\n>ATZ\n"[..]),
            ("nulls.txt", &b">0100\n\0\0\0\0\n"[..]),
        ] {
            let why = refused(name, bytes);
            assert!(why.contains("not a capture Icarus replays"), "{why}");
        }
        // only K-line requests (ATSP 3): nothing a CAN link can ask for
        let kline = refused(
            "kline.txt",
            b">ATSP3\nOK\n>ATH1\nOK\n>0100\n48 6B 10 41 00 BE 3F A8 13 6F\n",
        );
        assert!(kline.contains("no request to a module on CAN"), "{kline}");
        // a transcript cut off in the middle of an answer still loads, with the requests that are whole
        let p = dir.join("cut.txt");
        std::fs::write(&p, &CAPTURE.as_bytes()[..CAPTURE.len() / 2]).unwrap();
        assert!(!load(&p).unwrap().exchanges.is_empty());
        // the limit, tried small: a longer file is refused whole, a file of exactly the limit is read
        let long = dir.join("long.txt");
        std::fs::write(&long, CAPTURE).unwrap();
        let most = CAPTURE.len() as u64;
        assert_eq!(file_bytes(&long, most).unwrap().len() as u64, most);
        assert!(file_bytes(&long, most - 1)
            .unwrap_err()
            .contains("longer than Icarus reads"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What a session asks of a link, for the round trip: the results in order, as text.
    fn session(l: &mut dyn Link) -> Vec<String> {
        let mut out = Vec::new();
        let mut keep = |r: Result<Vec<Answer>, ObdError>| {
            out.push(match r {
                Ok(a) => format!("{a:02X?}"),
                Err(e) => format!("error: {e}"),
            })
        };
        keep(l.request(&[0x01, 0x00]));
        for _ in 0..3 {
            keep(l.request(&[0x01, 0x0C]));
        }
        keep(l.request(&[0x01, 0x0C, 0x0D, 0x05]));
        keep(l.request(&[0x09, 0x04]));
        keep(l.request(&[0x01, 0xE0]));
        // the simulated engine's own data: "response pending" the first time, then the answer
        keep(l.request_to(0x700, 0x708, &[0x22, 0x1F, 0x02]));
        keep(l.request_to(0x700, 0x708, &[0x22, 0x1F, 0x02]));
        keep(l.request_to(0x700, 0x708, &[0x22, 0xF1, 0x90]));
        keep(l.request_to(0x7B0, 0x7B8, &[0x22, 0x00, 0x01]));
        keep(l.probe(0x7E0, 0x7E8, &[0x3E, 0x00]));
        // the tire pressure module behind the gateway: a long answer under its address byte
        l.set_ext(Some(0x2A)).unwrap();
        keep(l.request_to(0x750, 0x758, &[0x22, 0x20, 0x21]));
        l.set_ext(None).unwrap();
        keep(l.request_to(0x750, 0x758, &[0x22, 0x20, 0x21]));
        out
    }

    /// A tape holds only what went out. On a second connection the vehicle's record spares the reads the module
    /// refused for good (ICA-71): the refusal comes back from memory and nothing is sent, so the recording of that
    /// session does not hold those reads as if they had been asked.
    #[test]
    fn a_read_the_record_spares_is_not_on_the_tape() {
        let read = |remembered: Option<&crate::record::Record>| {
            let tape = Tape::new();
            let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
            if let Some(record) = remembered {
                elm.remember(record);
            }
            let mut recorder = Recorder::new(Box::new(elm), tape.clone()).unwrap();
            let identity = uds::module_identity_notes(&mut recorder, 0x7E0, 0x7E8).unwrap();
            (identity, recorder.take_outcomes(), recorder.spared(), tape)
        };
        let (first, outcomes, spared, tape) = read(None);
        assert_eq!(spared, 0);
        assert_eq!(tape.len(), outcomes.len(), "every request sent, once");
        let mut record = crate::record::Record::default();
        record.add(&outcomes, "sim", "CAN", 1);
        let (second, sent, spared, again) = read(Some(&record));
        assert_eq!(second, first, "the same identity either way");
        assert!(spared > 0, "the record spared the reads refused for good");
        assert_eq!(again.len(), sent.len(), "only the requests sent");
        assert_eq!(again.len() + spared, tape.len());
        assert!(tape.text().contains(">22F189\n"), "{}", tape.text());
        assert!(!again.text().contains(">22F189\n"), "{}", again.text());
    }

    /// ICA-127: a session recorded on the simulated vehicle plays back to the same answers, request for request (a
    /// long answer, "response pending", a refusal, no answer, a module behind the gateway), and the file holds neither
    /// the VIN nor anything the adapter said of itself.
    #[test]
    fn a_recorded_session_plays_back_to_the_same_answers() {
        let tape = Tape::new();
        let sim = Elm::connect(Box::new(SimCar::new())).unwrap();
        let mut recorder = Recorder::new(Box::new(sim), tape.clone()).unwrap();
        let vin = j1979::vin(&mut recorder).unwrap().unwrap();
        assert_eq!(vin, crate::sim::VIN);
        let live = session(&mut recorder);
        assert!(live.iter().any(|l| l.contains("7F, 22, 78")), "{live:#?}");
        assert!(live.iter().any(|l| l.starts_with("error: ")), "{live:#?}");
        let text = tape.text();
        assert!(!text.contains(crate::sim::VIN) && !text.contains("12.6"));
        let vin_hex = capture::hex(&crate::sim::VIN.as_bytes()[..6]);
        assert!(!text.contains(&vin_hex), "the VIN's bytes are masked");
        assert!(text.starts_with("# Icarus session recording"));
        let mut replayed = link(&text);
        assert_eq!(j1979::vin(&mut replayed).unwrap().unwrap(), "*".repeat(17));
        let again = session(&mut replayed);
        // the engine's VIN read (22 F190) is masked in the file; everything else is the same, in the same order
        for (i, (a, b)) in live.iter().zip(&again).enumerate() {
            if a.contains("62, F1, 90") {
                assert!(b.contains("62, F1, 90, 2A, 2A"), "{b}");
            } else {
                assert_eq!(a, b, "request {i}");
            }
        }
        assert_eq!(live.len(), again.len());
        // recording a replay gives the same file again
        let second = Tape::new();
        let mut twice = Recorder::new(Box::new(link(&text)), second.clone()).unwrap();
        j1979::vin(&mut twice).unwrap();
        session(&mut twice);
        assert_eq!(second.text(), text);
    }

    /// ICA-127: where a recording goes is made sure of before the session: a folder, a missing folder, a file that is
    /// there and a place inside a git repository are refused in words, and so is everything in a guest session. The
    /// file the session is written into is beside it, named so nobody can guess it, readable by me alone, and gone
    /// if the session is never saved. The recording is written whole, readable by me alone, and loads back.
    #[test]
    fn a_recording_is_reserved_before_the_session_and_written_whole() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = folder("save");
        let tape = Tape::new();
        let mut recorder = Recorder::new(Box::new(link(CAPTURE)), tape.clone()).unwrap();
        recorder.request(&[0x01, 0x0C]).unwrap();
        recorder
            .request_to(0x7E0, 0x7E8, &[0x22, 0xF1, 0x8C])
            .unwrap();
        let file = dir.join("session.txt");
        let refused = |p: &Path, replace: bool| Destination::reserve(p, replace).err().unwrap();
        assert!(refused(&dir, true).contains("a folder"));
        let nowhere = refused(&dir.join("no/such/folder/session.txt"), false);
        assert!(nowhere.contains("is not there"), "{nowhere}");
        // inside a git repository's working tree, however deep
        let repo = dir.join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join("captures/mine")).unwrap();
        for inside in [
            repo.join("session.txt"),
            repo.join("captures/mine/session.txt"),
        ] {
            let why = refused(&inside, true);
            assert!(why.contains("inside a git repository"), "{why}");
        }
        let names = |d: &Path| -> Vec<String> {
            let mut n: Vec<String> = std::fs::read_dir(d)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .filter(|n| n != "repo")
                .collect();
            n.sort();
            n
        };
        assert!(names(&dir).is_empty(), "a refusal leaves nothing behind");
        // reserved: the file beside it is there at once, mine alone, and its name is not the same twice
        let first = Destination::reserve(&file, false).unwrap();
        assert_eq!(first.path(), file);
        let second = Destination::reserve(&file, false).unwrap();
        let beside = names(&dir);
        assert_eq!(beside.len(), 2, "{beside:?}");
        for n in &beside {
            assert!(n.starts_with(".session.txt.") && n.ends_with(".new"), "{n}");
            let mode = std::fs::metadata(dir.join(n)).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{n}");
        }
        drop(second);
        assert_eq!(names(&dir).len(), 1, "a session never saved leaves no file");
        assert_eq!(tape.save(first), Ok(2));
        assert_eq!(names(&dir), ["session.txt"]);
        let written = std::fs::read_to_string(&file).unwrap();
        assert!(written.contains(">22F18C\n7E8 10 0B 62 F1 8C 2A 2A 2A\n"));
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert_eq!(load(&file).unwrap().exchanges.len(), 2);
        // there already: refused before the session, and left as it was
        let why = refused(&file, false);
        assert!(why.contains("--record-replace"), "{why}");
        recorder.request(&[0x01, 0x0C]).unwrap();
        assert_eq!(tape.save(Destination::reserve(&file, true).unwrap()), Ok(3));
        assert_eq!(load(&file).unwrap().exchanges.len(), 3);
        assert_eq!(names(&dir), ["session.txt"]);
        // in a guest session nothing of the vehicle is written, a recording included
        crate::guest::hold();
        assert!(refused(&dir.join("guest.txt"), false).contains("guest session"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ICA-127: a file that appears where the recording goes while the session runs is not replaced: the save is
    /// refused in words, the file is as it was, and nothing is left beside it. With --record-replace it is written
    /// over, as asked.
    #[test]
    fn a_file_that_appeared_during_the_session_is_not_replaced() {
        let dir = folder("race");
        let tape = Tape::new();
        let mut recorder = Recorder::new(Box::new(link(CAPTURE)), tape.clone()).unwrap();
        recorder.request(&[0x01, 0x0C]).unwrap();
        let file = dir.join("session.txt");
        let reserved = Destination::reserve(&file, false).unwrap();
        std::fs::write(&file, "someone else's file\n").unwrap();
        let why = tape.save(reserved).unwrap_err();
        assert!(why.contains("appeared while the session ran"), "{why}");
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "someone else's file\n"
        );
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        // the rename that replaces nothing, which stands in where a folder takes no hard links
        let other = dir.join("other.txt");
        std::fs::write(&other, "x").unwrap();
        let e = rename_new(&other, &file).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists);
        rename_new(&other, &dir.join("free.txt")).unwrap();
        assert!(!other.exists() && dir.join("free.txt").exists());
        let reserved = Destination::reserve(&file, true).unwrap();
        std::fs::write(&file, "written meanwhile\n").unwrap();
        assert_eq!(tape.save(reserved), Ok(1));
        assert!(std::fs::read_to_string(&file)
            .unwrap()
            .starts_with("# Icarus session recording"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// ICA-127: what is replayed is bounded after reading too: text longer than the limit for text, and a capture of
    /// more requests than one replay holds, are refused in words (tried with small limits); a tape that ran full
    /// says how much it lost.
    #[test]
    fn a_capture_too_long_or_of_too_many_requests_is_refused() {
        let bytes = CAPTURE.as_bytes();
        let n = read(bytes).unwrap().exchanges.len();
        assert!(read_within(bytes, bytes.len() as u64, 14).is_ok());
        let long = read_within(bytes, bytes.len() as u64 - 1, 14).unwrap_err();
        assert!(
            long.contains("bytes of text is more than Icarus replays"),
            "{long}"
        );
        let many = read_within(bytes, bytes.len() as u64, 13).unwrap_err();
        assert!(
            many.contains("14 requests is more than one replay holds (13)"),
            "{many}"
        );
        assert_eq!(n, 14);
        // the limits themselves: text far below the cap for a Bluetooth log, and the cap on requests above a tape's
        const { assert!(MAX_TEXT_BYTES < MAX_BYTES && MAX_EXCHANGES >= TAPE_MOST) };
        let tape = Tape::new();
        assert_eq!(tape.lost(), 0);
        let e = read(bytes).unwrap().exchanges.remove(1);
        {
            let mut k = tape.kept();
            k.exchanges = vec![e.clone(); TAPE_MOST];
        }
        tape.keep(e.clone());
        tape.keep(e);
        assert_eq!((tape.len(), tape.lost()), (TAPE_MOST, 2));
        assert!(tape
            .text()
            .contains("# The session went on for 2 more request(s)"));
    }

    /// ICA-127: a replay is known by its link, not by what its file holds. A capture with no VIN in it at all still
    /// gives the masked VIN (so nothing kept by VIN is kept for it, and its logs do not go to the simulated vehicle's
    /// folder), and says it is a replay; the simulated vehicle says it is the simulated vehicle, through a recorder
    /// too.
    #[test]
    fn a_replay_is_known_by_its_link_with_no_vin_in_the_capture() {
        use crate::link::StandIn;
        let bare = ">ATH1\nOK\n>010C\n7E8 04 41 0C 1F 40\n>ATSH7E0\nOK\n>22F190\n7E8 03 7F 22 31\n";
        assert!(!bare.contains("0902"));
        let mut elm = link(bare);
        assert_eq!(Link::stand_in(&elm), Some(StandIn::Replay));
        assert!(matches!(elm.request(&[0x09, 0x02]), Err(ObdError::NoData)));
        let vin = j1979::vin(&mut elm).unwrap().unwrap();
        assert_eq!(vin, MASKED_VIN);
        assert!(crate::garage::no_vehicle(&vin));
        let logs = crate::garage::logs_dir(Some(&vin)).unwrap();
        assert!(logs.ends_with("icarus/replay"), "{}", logs.display());
        assert!(crate::garage::ensure(&vin).is_err());
        // a capture whose VIN answer was something else entirely still gives the mask
        let odd = ">ATH1\nOK\n>0902\n7E8 05 49 02 01 00 00\n";
        assert_eq!(j1979::vin(&mut link(odd)).unwrap().unwrap(), MASKED_VIN);
        let sim = Elm::connect(Box::new(SimCar::new())).unwrap();
        assert_eq!(Link::stand_in(&sim), Some(StandIn::Sim));
        let mut recorded = Recorder::new(Box::new(sim), Tape::new()).unwrap();
        assert_eq!(recorded.stand_in(), Some(StandIn::Sim));
        assert_eq!(
            j1979::vin(&mut recorded).unwrap().as_deref(),
            Some(crate::sim::VIN)
        );
        let replayed = Recorder::new(Box::new(link(bare)), Tape::new()).unwrap();
        assert_eq!(replayed.stand_in(), Some(StandIn::Replay));
    }

    /// ICA-127: an answer the adapter's filter hides is not used up: asked again from the right answer ID, it is
    /// still the next one, and the recording's order holds.
    #[test]
    fn an_answer_the_filter_hides_is_still_the_next_one() {
        let text = ">ATH1\nOK\n>ATSH7E0\nOK\n>ATCRA7E8\nOK\n>221234\n7E8 04 62 12 34 01\n\
                    >221234\n7E8 04 62 12 34 02\n>221235\nNO DATA\n>221235\n7E8 04 62 12 35 09\n";
        let mut elm = link(text);
        let ask = |elm: &mut Elm, rx: u32, id: u8| {
            elm.request_to(0x7E0, rx, &[0x22, 0x12, id])
                .ok()
                .map(|a| a[0].data[3])
        };
        assert_eq!(ask(&mut elm, 0x7E9, 0x34), None);
        assert_eq!(ask(&mut elm, 0x7E9, 0x34), None);
        assert_eq!(ask(&mut elm, 0x7E8, 0x34), Some(1));
        assert_eq!(ask(&mut elm, 0x7E9, 0x34), None);
        assert_eq!(ask(&mut elm, 0x7E8, 0x34), Some(2));
        assert_eq!(ask(&mut elm, 0x7E8, 0x34), Some(1));
        // a recorded silence is an answer given: the one after it comes next
        assert_eq!(ask(&mut elm, 0x7E8, 0x35), None);
        assert_eq!(ask(&mut elm, 0x7E8, 0x35), Some(9));
    }

    /// ICA-127: a replay is not a vehicle. For its masked VIN there is no garage folder, no record of what its
    /// modules answered, no calibration or code history, no fuel line and no module-data state; a report goes where
    /// reports without a vehicle go, and what needs a Logs folder goes to Icarus's state folder, apart from the
    /// simulated vehicle's.
    #[test]
    fn nothing_about_a_replay_is_kept_as_a_vehicles() {
        let vin = "*".repeat(17);
        let vin = vin.as_str();
        assert!(crate::garage::ensure(vin).is_err());
        assert!(crate::record::path(vin).is_err());
        let outcome = crate::record::Outcome {
            tx: 0x7E0,
            ext: None,
            request: vec![0x22, 0x12, 0x34],
            got: crate::record::Got::Data(5),
            sum: None,
        };
        assert_eq!(
            crate::record::merge(vin, &[outcome], ADAPTER, "CAN"),
            Ok(())
        );
        let read = crate::calibration::Reading {
            modules: vec![crate::calibration::Module {
                module: "7E8".into(),
                ids: vec!["MADE-UP-CAL".into()],
                cvns: vec!["0BADF00D".into()],
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(crate::calibration::keep(Some(vin), &read), Ok(None));
        assert_eq!(
            crate::history::record(Some(vin), &[("stored".into(), vec![])]),
            Ok(())
        );
        assert_eq!(crate::fuel::line_for(Some(vin)), None);
        assert_eq!(crate::moddata::state_path(Some(vin)), Ok(None));
        assert_eq!(crate::garage::folder_label(vin), None);
        let lib = crate::garage::library();
        assert!(!lib.join(vin).exists(), "no folder named by the mask");
        // nor an entry in my settings: no name, details, tires or Read-Only switch under the mask
        let refused = |r: Result<(), String>| assert!(r.unwrap_err().contains("replayed capture"));
        refused(crate::garage::set(vin, "2017 Made-up Truck"));
        refused(crate::garage::set_details(
            vin,
            &crate::garage::Details {
                nickname: "Old Blue".into(),
                ..Default::default()
            },
        ));
        refused(crate::garage::set_tires(
            vin,
            Some(crate::garage::TireSetting {
                stock: "265/70R17".into(),
                installed: "285/70R17".into(),
                at_transmission: false,
                stock_ratio: None,
                installed_ratio: None,
                measured: None,
            }),
        ));
        refused(crate::lock::set(vin, true));
        assert_eq!(crate::garage::get(vin), None);
        assert_eq!(crate::garage::tires(vin), None);
        assert!(!crate::lock::read_only().contains(vin));
        let logs = crate::garage::logs_dir(Some(vin)).unwrap();
        assert!(logs.ends_with("icarus/replay"), "{}", logs.display());
        assert_ne!(
            logs,
            crate::garage::logs_dir(Some(crate::sim::VIN)).unwrap()
        );
        assert!(!logs.join(crate::history::FILE).exists());
        let d = crate::report::Diagnosis {
            when: "2026-01-01 10:00".into(),
            vin: Some(vin.into()),
            ..Default::default()
        };
        let report = crate::report::default_path(&d);
        assert!(report.starts_with(
            crate::env("HOME")
                .map(std::path::PathBuf::from)
                .unwrap()
                .join("Documents/Icarus/reports")
        ));
    }

    /// ICA-127: a capture on 29-bit CAN is replayed on 29-bit IDs, a request with no header set going to every
    /// module's ID; requests on the other ID width are left out and said so. Made-up values.
    #[test]
    fn a_29_bit_capture_is_replayed_on_29_bit_ids() {
        let text = "\
>ATSP7
OK
>ATH1
OK
>010C
18 DA F1 10 04 41 0C 1F 40
>ATCP18
OK
>ATSHDA10F1
OK
>ATCRA18DAF110
OK
>221234
18DAF110 05 62 12 34 0B B8
>ATSP6
OK
>ATSH7E0
OK
>221234
7E8 05 62 12 34 00 01
";
        let capture = read(text.as_bytes()).unwrap();
        assert!(capture.can29 && capture.exchanges.len() == 2);
        assert!(capture
            .notes
            .iter()
            .any(|n| n.contains("1 request(s) left out")));
        let mut elm = link(text);
        assert_eq!(elm.protocol, Protocol::Can29At500);
        let rpm = j1979::read(&mut elm, 0x0C).unwrap();
        assert_eq!((rpm[0].from.as_str(), rpm[0].value), ("18DAF110", 2000.0));
        assert_eq!(
            data(elm.request_to(0x18DA_10F1, 0x18DA_F110, &[0x22, 0x12, 0x34])),
            [vec![0x62, 0x12, 0x34, 0x0B, 0xB8]]
        );
    }
}
