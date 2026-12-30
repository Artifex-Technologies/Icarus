//! A whole read of an engine computer's flash by reading requests alone (ICA-283): UDS ReadMemoryByAddress (23, ISO
//! 14229-1) in the extended session, block by block, read twice and kept in the backup vault (`backup`).
//!
//! **The simulated bench ECM only, for now**: `allowed` refuses every link that reaches a real module, before anything is
//! sent. A spare ECM on the bench comes next, a vehicle only after that and with my own yes.
//!
//! - Only `check`'s requests go out: `10 03`, `10 01`, tester present, and `23 15 01` with a four-byte offset and a length
//!   (the address is five bytes, the first naming the flash) that lies inside the image. No programming session, no
//!   security access, nothing that writes. The voltage and the engine speed are OBD-II's own reads (service 01).
//! - Only the engine computer (7E0) and its transmission side (7E1).
//! - Parked with the engine off and the battery inside `preflight::between_blocks`'s limits, checked before the first
//!   block and every `CHECK_EVERY` blocks after it; a value that cannot be read stops it too.
//! - A refusal stops it. A lost answer is asked again `RETRIES` times, then stops it. An answer to 23 does not name its
//!   address, so before a block is asked again the module must answer a tester present: a late answer is taken off the
//!   line by then, and is not mistaken for the next block's.
//! - The two reads use blocks of different lengths (`BLOCKS`), so one put together from shifted answers does not match the
//!   other. Reads that differ, or a flash of one repeated byte (what a protected one can read as), are not kept.
//! - The module goes back to its default session (10 01) however it ended, a panic included (`sessionread::Open`).
//! - Never offered through `icarus mcp`.

use crate::backup::{Identity, Part};
use crate::elm::ObdError;
use crate::link::{Link, StandIn};
use crate::preflight::Reading;
use crate::sessionread::{control, Open};
use std::path::Path;
use std::time::Duration;

/// The block lengths of the first and the second read.
pub const BLOCKS: [usize; 2] = [250, 248];
/// How often the battery and the engine speed are looked at, in blocks.
pub const CHECK_EVERY: usize = 64;
/// How often a block whose answer was lost is asked again.
pub const RETRIES: usize = 2;
/// The largest image asked for: an engine computer's flash is a few MiB, and the address has four bytes.
pub const MAX_SIZE: u32 = 16 << 20;
/// What the vault names as the tool of these reads.
pub const TOOL: &str = "icarus";

/// The two modules this reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Module {
    Engine,
    Transmission,
}

impl Module {
    pub fn parse(s: &str) -> Result<Module, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "engine" => Ok(Module::Engine),
            "transmission" => Ok(Module::Transmission),
            _ => Err(format!(
                "{s:?} is not a module this reads: engine or transmission"
            )),
        }
    }
    pub fn tx(self) -> u32 {
        match self {
            Module::Engine => 0x7E0,
            Module::Transmission => 0x7E1,
        }
    }
    pub fn rx(self) -> u32 {
        self.tx() + 8
    }
    pub fn label(self) -> &'static str {
        match self {
            Module::Engine => "the engine computer (7E0)",
            Module::Transmission => "the transmission side (7E1)",
        }
    }
    /// The part of a backup its flash is.
    pub fn part(self) -> Part {
        match self {
            Module::Engine => Part::Main,
            Module::Transmission => Part::Sub,
        }
    }
}

/// What to read: a module's flash from offset 0, `size` bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub module: Module,
    pub size: u32,
}

impl Plan {
    pub fn new(module: Module, size: u32) -> Result<Plan, String> {
        if size == 0 || size > MAX_SIZE {
            return Err(format!(
                "a flash of {size} bytes: it must be 1 to {MAX_SIZE}"
            ));
        }
        Ok(Plan { module, size })
    }

    fn request(offset: u32, len: u8) -> Vec<u8> {
        let o = offset.to_be_bytes();
        vec![0x23, 0x15, 0x01, o[0], o[1], o[2], o[3], len]
    }

    /// The only requests that go to the module: the extended session and the way back, tester present, and a read of
    /// memory that lies inside the image.
    pub fn check(&self, data: &[u8]) -> Result<(), String> {
        let inside = match *data {
            [0x10, 0x03] | [0x10, 0x01] | [0x3E, 0x00] => true,
            [0x23, 0x15, 0x01, a, b, c, d, len] => {
                let end = u64::from(u32::from_be_bytes([a, b, c, d])) + u64::from(len);
                len > 0 && usize::from(len) <= BLOCKS[0] && end <= u64::from(self.size)
            }
            _ => false,
        };
        inside
            .then_some(())
            .ok_or_else(|| format!("refused: {data:02X?} is not a request the memory read sends"))
    }
}

/// How far a read is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    /// The first (1) or the second (2) read.
    pub pass: usize,
    pub done: u32,
    pub size: u32,
}

/// Two whole reads that are the same.
#[derive(Clone, Debug)]
pub struct Got {
    pub image: [Vec<u8>; 2],
    pub identity: Identity,
    /// How many blocks had to be asked again.
    pub asked_again: usize,
}

/// Whether this link may be read from at all: the simulated vehicle, outside a guest or read-only session.
pub fn allowed(link: &mut dyn Link) -> Result<(), String> {
    if link.stand_in() != Some(StandIn::Sim) {
        return Err(
            "Icarus reads a whole flash from the simulated engine computer only for now (--adapter sim:bench:obdlink,\
             memory=1536): it has not been tried on a real one, so nothing was sent"
                .into(),
        );
    }
    if crate::guest::on() {
        crate::audit::guest_refused();
        return Err("guest session: no memory is read from a guest's vehicle".into());
    }
    crate::lock::writes_allowed(link)
}

/// Every answer to a one-value OBD-II read, its two header bytes checked and taken off.
fn values(link: &mut dyn Link, pid: u8, len: usize) -> Result<Vec<Vec<u8>>, String> {
    let answers = link.request(&[0x01, pid]).map_err(|e| e.to_string())?;
    let got: Vec<Vec<u8>> = answers
        .iter()
        .filter(|a| a.data.len() >= 2 + len && a.data[..2] == [0x41, pid])
        .map(|a| a.data[2..2 + len].to_vec())
        .collect();
    if got.is_empty() {
        return Err("no answer".into());
    }
    Ok(got)
}

/// The battery now: at the OBD port, or the engine computer's own supply (PID 42) through an interface that cannot measure
/// it (SocketCAN).
fn volts(link: &mut dyn Link) -> Reading<f64> {
    if let Some(v) = link.voltage() {
        return Reading::Got(v);
    }
    match values(link, 0x42, 2) {
        Ok(v) => Reading::Got(f64::from(u16::from_be_bytes([v[0][0], v[0][1]])) / 1000.0),
        Err(e) => Reading::unread(&e),
    }
}

/// Whether reading may go on: the engine off, the vehicle standing, the battery inside its limits.
fn still_safe(link: &mut dyn Link) -> Result<(), String> {
    for (pid, len, what, moving) in [
        (0x0C, 2, "engine speed", "the engine is running"),
        (0x0D, 1, "vehicle speed", "the vehicle is moving"),
    ] {
        let got = values(link, pid, len).map_err(|e| format!("the {what} cannot be read ({e})"))?;
        if got.iter().flatten().any(|b| *b != 0) {
            return Err(moving.into());
        }
    }
    crate::preflight::between_blocks(&volts(link))
}

/// The calibration IDs, their verification numbers and the VIN, as the vault keeps them.
fn identity(link: &mut dyn Link) -> Result<Identity, String> {
    let e = |e: ObdError| e.to_string();
    let ids = crate::j1979::calibration_ids(link).map_err(e)?;
    let cvns = crate::j1979::cvns(link).map_err(e)?;
    let id = |from: &str| ids.iter().find(|m| m.0 == from).and_then(|m| m.2.first());
    let cvn = |from: &str| cvns.iter().find(|m| m.0 == from).and_then(|m| m.1.first());
    Ok(Identity {
        main_calibration_id: id("7E8").cloned(),
        main_cvn: cvn("7E8").cloned(),
        sub_calibration_id: id("7E9").cloned(),
        sub_cvn: cvn("7E9").cloned(),
        vin: crate::j1979::vin(link).map_err(e)?,
        ..Default::default()
    })
}

/// One block. Counts in `again` how often it had to be asked again.
fn block(
    link: &mut dyn Link,
    plan: &Plan,
    offset: u32,
    len: usize,
    nap: fn(Duration),
    again: &mut usize,
) -> Result<Vec<u8>, String> {
    let req = Plan::request(offset, len as u8);
    plan.check(&req)?;
    let (tx, rx) = (plan.module.tx(), plan.module.rx());
    let (mut lost, mut busy) = (0, 0);
    loop {
        let why = match link.request_to(tx, rx, &req) {
            Ok(answers) => match answers.last() {
                None => "no answer".to_string(),
                Some(a) => match a.refusal() {
                    Some((0x23, 0x21 | 0x78)) if busy < 10 => {
                        busy += 1;
                        nap(Duration::from_millis(300));
                        continue;
                    }
                    Some((0x23, code)) => {
                        return Err(format!(
                            "refused at offset {offset:X} (7F 23 {code:02X}: {})",
                            crate::uds::nrc(code)
                        ))
                    }
                    _ if a.data.first() == Some(&0x63) && a.data.len() == len + 1 => {
                        return Ok(a.data[1..].to_vec())
                    }
                    _ => format!("an answer of {} bytes that is not this block", a.data.len()),
                },
            },
            Err(e @ (ObdError::NoData | ObdError::Timeout(_) | ObdError::Garbled(_))) => {
                e.to_string()
            }
            Err(e) if e.is_silence() => e.to_string(),
            Err(e) => return Err(format!("at offset {offset:X}: {e}")),
        };
        if lost == RETRIES {
            return Err(format!(
                "the answer at offset {offset:X} was lost {} times ({why})",
                lost + 1
            ));
        }
        lost += 1;
        *again += 1;
        nap(Duration::from_millis(500));
        control(link, tx, rx, &[0x3E, 0x00], nap).map_err(|c| {
            format!(
                "the answer at offset {offset:X} was lost ({why}), then tester present: {}",
                c.words()
            )
        })?;
    }
}

/// Both reads, inside the session.
fn passes(
    link: &mut dyn Link,
    plan: &Plan,
    nap: fn(Duration),
    stop: &mut dyn FnMut() -> bool,
    progress: &mut dyn FnMut(Progress),
) -> Result<([Vec<u8>; 2], usize), String> {
    let mut image = [Vec::new(), Vec::new()];
    let mut again = 0;
    for (pass, (out, size)) in image.iter_mut().zip(BLOCKS).enumerate() {
        out.reserve(plan.size as usize);
        let mut n = 0;
        while out.len() < plan.size as usize {
            if stop() {
                return Err("stopped (Ctrl+C)".into());
            }
            if n % CHECK_EVERY == 0 {
                still_safe(link)?;
                progress(Progress {
                    pass: pass + 1,
                    done: out.len() as u32,
                    size: plan.size,
                });
            }
            let len = size.min(plan.size as usize - out.len());
            out.extend(block(link, plan, out.len() as u32, len, nap, &mut again)?);
            n += 1;
        }
    }
    Ok((image, again))
}

/// Whether two reads are one good image; why not otherwise.
fn judge(image: &[Vec<u8>; 2]) -> Result<(), String> {
    let [a, b] = image;
    if a != b {
        let differing = a.iter().zip(b).filter(|(x, y)| x != y).count();
        let first = a.iter().zip(b).position(|(x, y)| x != y).unwrap_or(0);
        return Err(format!(
            "the two reads differ in {differing} byte(s), the first at offset {first:X}: neither is kept"
        ));
    }
    match a.first() {
        Some(x) if a.iter().all(|y| y == x) => Err(format!(
            "every byte reads {x:02X}: that is no program (a protected flash can read so), and it is not kept"
        )),
        _ => Ok(()),
    }
}

/// Reads `plan`'s flash twice. `Err` says why it stopped, and how the module was left when it did not go back to its
/// default session; nothing of a read that failed is given back.
pub fn read(
    link: &mut dyn Link,
    plan: &Plan,
    nap: fn(Duration),
    stop: &mut dyn FnMut() -> bool,
    progress: &mut dyn FnMut(Progress),
) -> Result<Got, String> {
    allowed(link)?;
    still_safe(link).map_err(|e| format!("not started: {e}"))?;
    let before = identity(link)?;
    let (tx, rx, label) = (plan.module.tx(), plan.module.rx(), plan.module.label());
    crate::audit::log(&format!(
        "memory read of {label}: {} bytes, twice, by reading requests only (10 03, 23)",
        plan.size
    ));
    let (done, closed) = {
        let mut open = Open::new(link, tx, rx, nap, label.to_string());
        let done = match control(&mut *open.link, tx, rx, &[0x10, 0x03], nap) {
            Err(c) => Err(format!("the extended session did not open ({})", c.words())),
            Ok(()) => passes(&mut *open.link, plan, nap, stop, progress),
        };
        (done, open.close())
    };
    let done = done.and_then(|(image, asked_again)| {
        judge(&image)?;
        Ok((image, asked_again))
    });
    crate::audit::log(&format!(
        "memory read of {label}: {}",
        done.as_ref()
            .map_or_else(|e| e.as_str(), |_| "both reads are the same")
    ));
    let (image, asked_again) = match (done, closed) {
        (Ok(d), Ok(())) => d,
        (Err(why), Ok(())) => return Err(why),
        (Ok(_), Err(warn)) => return Err(warn),
        (Err(why), Err(warn)) => return Err(format!("{why}\n{warn}")),
    };
    if identity(link)? != before {
        return Err(
            "the module names another calibration or VIN than before the read: not kept".into(),
        );
    }
    Ok(Got {
        image,
        identity: before,
        asked_again,
    })
}

/// Where `p` really is, links followed as far as it exists: a folder not made yet is told by the nearest one above it that
/// is there. An error when what is not there yet has a `..` in it, which nothing can say the end of.
fn real(p: &Path) -> std::io::Result<std::path::PathBuf> {
    let p = std::path::absolute(p)?;
    for a in p.ancestors() {
        if let Ok(there) = a.canonicalize() {
            let rest = p.strip_prefix(a).unwrap_or(Path::new(""));
            if rest
                .components()
                .any(|c| c == std::path::Component::ParentDir)
            {
                break;
            }
            return Ok(there.join(rest));
        }
    }
    Err(std::io::Error::other("no telling where it is"))
}

/// Keeps both reads in the vault at `lib` under `label`. My own vault (`backup::library`) is refused: what was read is the
/// simulated vehicle's (`allowed`), and it holds real engine computers' backups.
pub fn keep(
    lib: &Path,
    label: &str,
    plan: &Plan,
    got: &Got,
) -> Result<crate::backup::Status, String> {
    let (to, own) = (real(lib), real(&crate::backup::library()));
    match (to, own) {
        (Ok(a), Ok(b)) if !a.starts_with(&b) => {}
        _ => {
            return Err(
                "a simulated engine computer's image does not go into the vault of real backups: --vault DIR elsewhere"
                    .into(),
            )
        }
    }
    crate::backup::keep_reads(
        lib,
        label,
        TOOL,
        plan.module.part(),
        &got.image,
        &got.identity,
    )
}

#[cfg(test)]
mod tests;
