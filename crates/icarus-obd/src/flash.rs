//! The write path, simulator only (ICA-157), with the timing of ICA-152. Built only for this crate's tests or with the
//! non-default `flash-sim` feature: the installed build (the `icarus-git` recipe never turns the feature on) has no transfer
//! code, no restore gate and no simulated ECU, and nothing here is reachable from `icarus mcp`, the command or the window.
//!
//! What is here:
//!
//! - **Refusals first.** `allowed_target` takes only the simulator's own link types (`Target::Sim`, `sim:bench`,
//!   `sim:j2534`), `allowed_family` only the family string `SIM`, and `EcuLink` is sealed (only `SimLink` implements it, a test scans the crate for any other impl; `kind` is checked too): a real
//!   adapter, a capture, a DoIP entity, a family string such as a real ECU's are refused before a frame is sent. A real
//!   family is added only under ICA-22 (M9), after M8 and ICA-161.
//! - **The flow** (DESIGN's "Never brick a module"): the session floor and the Read-Only switch asked first; the vault's
//!   backup verified (ICA-156, `backup::Backup::status`); the target's whole main flash read twice and the reads compared
//!   and compared with the backup before anything is erased; every gate of `preflight` (ICA-155) over what was read;
//!   the battery read before each block (`preflight::run_blocks`); the calibration area written (never the boot loader, never
//!   the EEPROM and immobilizer region), read back and compared; the backup written back on any doubt; a
//!   dropped link or lost power leaves the ECU in boot mode, which `recover` brings back from the backup. Every step goes into
//!   the action log (`audit::log`) and `Session::log`, with no VIN in a line.
//! - **Timing** (ICA-152): the loop sends a request once, waits on "response pending" (7F xx 78) for P2* (from the module's
//!   own `50 xx` record, else 5 s) and never sends it again (service.rs's re-send after a 78 or a 21 would break a 36's
//!   block counter); a TesterPresent (3E 80) goes out while it waits, so an erase longer than S3 keeps its session.
//! - **The restore gate** (the bench research, my decision of 2026-11-27): a restore takes only the vehicle's own verified
//!   whole backup, to (a) the ECU it came from or (b) a same-part replacement for the same vehicle, unmodified, and the
//!   read-back hash is compared; see `restore_gate`. Until a real family is added a real restore is my act in a licensed
//!   outside tool, and `outside_before` and `outside_after` are the before-and-after check around it.
//!
//! The ECU it writes to (`FlashEcu`, behind `SimLink`) is a made-up one: 4 KiB of main flash with a boot loader sector, a
//! calibration area and a 64-byte EEPROM and immobilizer region (all of it invented), served by 22, 31, 34, 35, 36 and 37
//! through `simtime::TimedEcu`, so the answers come on a clock.

use crate::backup::{Backup, Part};
use crate::port::Target;
use crate::preflight::{self, Reading};
use crate::simtime::{key_for, Backend, Profile, Reply, TimedEcu};
use crate::timing::{Policy, SessionTimes};
use icarus_core::moddata::sha256_hex;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// The one family string the write path takes.
pub const FAMILY_SIM: &str = "SIM";
/// One erase sector's size, and the main flash's.
pub const SECTOR: usize = 256;
pub const MAIN_LEN: usize = 16 * SECTOR;
/// The boot loader: never erased, never written, by any write.
pub const BOOT: std::ops::Range<usize> = 0..SECTOR;
/// The calibration area, the only part a calibration write touches.
pub const CAL: std::ops::Range<usize> = 4 * SECTOR..8 * SECTOR;
/// The EEPROM and immobilizer region, in the address space from here (secret: only a whole restore writes it back).
pub const EEPROM_BASE: usize = 0x8000;
pub const EEPROM_LEN: usize = 64;
/// Data bytes in one 36.
pub const BLOCK: usize = 64;
/// What the action log gets for a write step.
pub const WRITE_LOG: &str = "flash-write";

// ---------------------------------------------------------------------------------------------------------------------
// What may be written to.

/// Whether `t` is a link type the write path takes: the simulator's own. Everything else is refused, with why.
///
/// Not called by any entry point yet: the flow takes an `&mut dyn EcuLink`, which only `SimLink` can be (sealed trait), and
/// checks `kind()` (`guard`) and the family string of the evidence base; only tests call this. The entry that opens a link from a `Target` (a CLI or window
/// path, none yet) must call it before the first frame; ICA-22 (M9) wires it in with the first real family.
pub fn allowed_target(t: &Target) -> Result<(), String> {
    use crate::port::J2534Device;
    match t {
        Target::Sim { .. } | Target::SimBench(_) | Target::J2534(J2534Device::Sim) => Ok(()),
        _ => Err(
            "the write path takes simulator links only (sim, sim:bench, sim:j2534): a real adapter, a capture or a \
             DoIP entity is refused until a real family is added (ICA-22, M9)"
                .into(),
        ),
    }
}

/// Whether `family` is one the write path takes: `SIM` alone. A real ECU family is added only under ICA-22 (M9).
pub fn allowed_family(family: &str) -> Result<(), String> {
    if family == FAMILY_SIM {
        Ok(())
    } else {
        Err(format!(
            "family {family:?} is not one the write path takes (only {FAMILY_SIM}): a real family is added under \
             ICA-22, after M8 and ICA-161"
        ))
    }
}

/// What is behind an `EcuLink`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkKind {
    Simulator,
    /// Anything that could reach a real vehicle.
    Real,
}

/// A link error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkError {
    Down(String),
}

/// Seals `EcuLink`: the supertrait lives in a private module, so only code inside `flash` (`SimLink`, and the scripted link
/// of the unit tests) can implement it. A real adapter's link type cannot, whatever its `kind()` would say.
mod sealed {
    pub trait Sealed {}
}

/// The tester's side of a diagnostic link to one ECU, with a clock (real or virtual). Sealed (see `sealed`).
pub trait EcuLink: sealed::Sealed {
    fn kind(&self) -> LinkKind;
    /// Whether it is a cable all the way (rule 5).
    fn wired(&self) -> bool;
    fn send(&mut self, request: &[u8]) -> Result<(), LinkError>;
    /// The next answer, waiting up to `timeout` on the link's clock.
    fn recv(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, LinkError>;
    /// The link's clock now.
    fn now(&self) -> Duration;
    /// Takes the link up again after a drop or lost power.
    fn reconnect(&mut self) -> Result<(), LinkError>;
}

/// What goes wrong.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FlashError {
    /// Refused before anything was sent or erased.
    Refused(String),
    /// The link dropped or the power went: the ECU may be in boot mode (`recover`).
    Link(String),
    /// No answer within P2* after a pending (or P2 at first).
    TimedOut { service: u8 },
    /// 7F service code.
    Negative { service: u8, code: u8 },
    /// Read back differently, or the module's answer was not what was asked.
    Mismatch(String),
    /// Stopped at a block boundary (the battery), with the ECU in boot mode if an erase had gone.
    Stopped(String),
}

impl std::fmt::Display for FlashError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FlashError::Refused(w) => write!(f, "refused: {w}"),
            FlashError::Link(w) => write!(f, "link lost: {w}"),
            FlashError::TimedOut { service } => {
                write!(f, "no answer to service {service:02X} in time")
            }
            FlashError::Negative { service, code } => write!(
                f,
                "service {service:02X} refused: {} ({code:02X})",
                crate::uds::nrc(*code)
            ),
            FlashError::Mismatch(w) => write!(f, "mismatch: {w}"),
            FlashError::Stopped(w) => write!(f, "stopped: {w}"),
        }
    }
}

impl From<LinkError> for FlashError {
    fn from(e: LinkError) -> Self {
        let LinkError::Down(w) = e;
        FlashError::Link(w)
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// The made-up ECU.

/// Where a write or an erase landed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Space {
    Main,
    Eeprom,
}

/// One write or erase the ECU did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Touch {
    pub space: Space,
    pub start: usize,
    pub end: usize,
    pub erase: bool,
}

/// The sum the calibration area ends with (four bytes, little-endian) over everything before it.
fn sum32(b: &[u8]) -> u32 {
    b.iter().fold(0u32, |a, x| {
        a.wrapping_mul(31).wrapping_add(u32::from(*x) + 1)
    })
}

/// Whether a main flash image's calibration area is sound (its trailer is the sum of the rest): rule 3's check, and what
/// tells the simulated ECU's boot loader whether it has a program to run.
pub fn cal_ok(main: &[u8]) -> bool {
    main.len() >= CAL.end && {
        let cal = &main[CAL.clone()];
        let (body, tail) = cal.split_at(cal.len() - 4);
        tail == sum32(body).to_le_bytes()
    }
}

/// A calibration area: the label number the image is for, the main and sub calibration IDs and CVNs, made-up map bytes
/// from `seed`, and the trailer. Everything is invented.
pub fn sim_cal(
    part: &str,
    main_id: &str,
    main_cvn: [u8; 4],
    sub_id: &str,
    sub_cvn: [u8; 4],
    seed: u8,
) -> Vec<u8> {
    let mut c: Vec<u8> = (0..CAL.len())
        .map(|i| (i as u8).wrapping_mul(seed | 1).wrapping_add(seed) & 0x7F)
        .collect();
    let put = |c: &mut Vec<u8>, at: usize, text: &[u8], width: usize| {
        for i in 0..width {
            c[at + i] = text.get(i).copied().unwrap_or(b' ');
        }
    };
    put(&mut c, 0, part.as_bytes(), 11);
    put(&mut c, 11, main_id.as_bytes(), 16);
    c[27..31].copy_from_slice(&main_cvn);
    put(&mut c, 64, sub_id.as_bytes(), 16);
    c[80..84].copy_from_slice(&sub_cvn);
    // the calibration ID of the stock calibration this one was made from: a tuned calibration has a new ID of its own,
    // and is still an image made for this module (rule 2)
    put(&mut c, 96, main_id.as_bytes(), 16);
    reseal(&mut c);
    c
}

/// Sets the stock calibration ID an image was made from (and fixes its checksum).
pub fn made_from(mut cal: Vec<u8>, base_id: &str) -> Vec<u8> {
    for i in 0..16 {
        cal[96 + i] = base_id.as_bytes().get(i).copied().unwrap_or(b' ');
    }
    reseal(&mut cal);
    cal
}

fn reseal(c: &mut [u8]) {
    let n = c.len() - 4;
    let s = sum32(&c[..n]).to_le_bytes();
    c[n..].copy_from_slice(&s);
}

/// A main flash image: a made-up boot loader, made-up program bytes, `cal` in the calibration area.
pub fn sim_main(cal: &[u8], seed: u8) -> Vec<u8> {
    let mut m: Vec<u8> = (0..MAIN_LEN)
        .map(|i| (i as u8).wrapping_mul(seed | 1).wrapping_add(0x30))
        .collect();
    m[CAL.clone()].copy_from_slice(cal);
    m
}

/// A made-up EEPROM and immobilizer region: the VIN (made up), then bytes standing in for what is secret.
pub fn sim_eeprom(vin: &str, seed: u8) -> Vec<u8> {
    let mut e: Vec<u8> = (0..EEPROM_LEN)
        .map(|i| (i as u8).wrapping_mul(seed | 1) ^ 0xA5)
        .collect();
    e[..17].copy_from_slice(&vin.as_bytes()[..17]);
    e
}

/// The simulated ECU's memory and what it does with 22, 31, 34, 35, 36 and 37.
pub struct FlashEcu {
    pub main: Vec<u8>,
    pub eeprom: Vec<u8>,
    /// The label number and the MCU's marking: hardware, not in the image.
    pub hw_part: String,
    pub mcu: String,
    /// Every erase and write that landed.
    pub touched: Vec<Touch>,
    pub erase_per_sector: Duration,
    pub block_time: Duration,
    /// The n-th data block written (counted over the ECU's life, from 0) is stored with a bit flipped: a write that
    /// reads back wrong.
    pub corrupt_block: Option<usize>,
    /// The n-th upload started (from 0) gives its first byte flipped: a read that does not repeat.
    pub read_noise: Option<usize>,
    blocks_written: usize,
    uploads: usize,
    xfer: Option<Xfer>,
}

#[derive(Clone, Debug)]
struct Xfer {
    up: bool,
    addr: usize,
    len: usize,
    done: usize,
    next: u8,
}

impl FlashEcu {
    pub fn new(main: Vec<u8>, eeprom: Vec<u8>, hw_part: &str, mcu: &str) -> FlashEcu {
        FlashEcu {
            main,
            eeprom,
            hw_part: hw_part.into(),
            mcu: mcu.into(),
            touched: Vec::new(),
            erase_per_sector: Duration::from_millis(20),
            block_time: Duration::from_millis(5),
            corrupt_block: None,
            read_noise: None,
            blocks_written: 0,
            uploads: 0,
            xfer: None,
        }
    }

    /// In boot mode: no program to run, so no identity (the calibration area is not sound).
    pub fn boot_mode(&self) -> bool {
        !cal_ok(&self.main)
    }

    fn field(&self, at: usize, n: usize) -> String {
        String::from_utf8_lossy(&self.main[CAL.start + at..CAL.start + at + n])
            .trim()
            .to_string()
    }

    /// What it reports (None in boot mode).
    pub fn identity(&self) -> Option<EcuIdentity> {
        if self.boot_mode() {
            return None;
        }
        let hex = |at: usize| {
            self.main[CAL.start + at..CAL.start + at + 4]
                .iter()
                .map(|b| format!("{b:02X}"))
                .collect::<String>()
        };
        Some(EcuIdentity {
            vin: String::from_utf8_lossy(&self.eeprom[..17]).to_string(),
            part: self.hw_part.clone(),
            mcu: self.mcu.clone(),
            main_cal_id: self.field(11, 16),
            main_cvn: hex(27),
            sub_cal_id: self.field(64, 16),
            sub_cvn: hex(80),
        })
    }

    fn region(addr: usize, len: usize) -> Option<(Space, usize, usize)> {
        if addr >= EEPROM_BASE {
            let s = addr - EEPROM_BASE;
            (len > 0 && s + len <= EEPROM_LEN).then_some((Space::Eeprom, s, s + len))
        } else {
            (len > 0 && addr + len <= MAIN_LEN).then_some((Space::Main, addr, addr + len))
        }
    }

    fn apply(&mut self, data: &[u8]) {
        let Some(x) = self.xfer.clone() else { return };
        let Some((space, s, _)) = Self::region(x.addr, x.len) else {
            return;
        };
        let mut d = data.to_vec();
        if self.corrupt_block == Some(self.blocks_written) {
            if let Some(b) = d.first_mut() {
                *b ^= 0x01;
            }
        }
        self.blocks_written += 1;
        let mem = match space {
            Space::Main => &mut self.main,
            Space::Eeprom => &mut self.eeprom,
        };
        let at = s + x.done;
        for (i, b) in d.iter().enumerate() {
            // flash only clears bits: what was not erased first ANDs
            mem[at + i] &= *b;
        }
        self.touched.push(Touch {
            space,
            start: at,
            end: at + d.len(),
            erase: false,
        });
        if let Some(x) = self.xfer.as_mut() {
            x.done += data.len();
        }
    }

    /// Power lost halfway through a block: half of it landed, and the transfer is gone.
    pub fn half_block(&mut self, data: &[u8]) {
        self.apply(&data[..data.len() / 2]);
        self.xfer = None;
    }

    fn did(&self, hi: u8, lo: u8) -> Reply {
        if self.boot_mode() {
            return Reply::refuse(0x22, 0x31);
        }
        let Some(id) = self.identity() else {
            return Reply::refuse(0x22, 0x31);
        };
        let bytes = |s: &str| s.as_bytes().to_vec();
        let hexb = |h: &str| {
            (0..h.len() / 2)
                .map(|i| u8::from_str_radix(&h[2 * i..2 * i + 2], 16).unwrap_or(0))
                .collect::<Vec<u8>>()
        };
        let data = match (hi, lo) {
            (0xF1, 0x90) => bytes(&id.vin),
            (0xF1, 0x87) => bytes(&id.part),
            (0xF1, 0xA0) => bytes(&id.main_cal_id),
            (0xF1, 0xA1) => hexb(&id.main_cvn),
            (0xF1, 0xA2) => bytes(&id.sub_cal_id),
            (0xF1, 0xA3) => hexb(&id.sub_cvn),
            (0xF1, 0xA4) => bytes(&id.mcu),
            _ => return Reply::refuse(0x22, 0x31),
        };
        Reply::now([&[0x62, hi, lo][..], &data].concat())
    }
}

impl Backend for FlashEcu {
    fn needs_session(&self, sid: u8) -> bool {
        sid != 0x22
    }

    fn session_dropped(&mut self) {
        self.xfer = None;
    }

    fn handle(&mut self, req: &[u8]) -> Reply {
        let addr_len = |r: &[u8], at: usize| {
            (
                usize::from(u16::from_be_bytes([r[at], r[at + 1]])),
                usize::from(u16::from_be_bytes([r[at + 2], r[at + 3]])),
            )
        };
        match req[0] {
            0x22 if req.len() == 3 => self.did(req[1], req[2]),
            0x31 if req.len() == 8 && req[1] == 1 && req[2] == 0xFF && req[3] == 0 => {
                let (addr, len) = addr_len(req, 4);
                let Some((space, s, e)) = Self::region(addr, len) else {
                    return Reply::refuse(0x31, 0x31);
                };
                if space == Space::Main && s < BOOT.end {
                    return Reply::refuse(0x31, 0x31);
                }
                match space {
                    Space::Main => self.main[s..e].fill(0xFF),
                    Space::Eeprom => self.eeprom[s..e].fill(0xFF),
                }
                self.touched.push(Touch {
                    space,
                    start: s,
                    end: e,
                    erase: true,
                });
                Reply::after(
                    vec![0x71, 0x01, 0xFF, 0x00],
                    self.erase_per_sector * len.div_ceil(SECTOR) as u32,
                )
            }
            0x31 if req.len() == 4 && req[1] == 1 && req[2] == 0xFF && req[3] == 2 => {
                if cal_ok(&self.main) {
                    Reply::now(vec![0x71, 0x01, 0xFF, 0x02])
                } else {
                    Reply::refuse(0x31, 0x72)
                }
            }
            0x34 | 0x35 if req.len() == 7 && req[1] == 0 && req[2] == 0x22 => {
                let (addr, len) = addr_len(req, 3);
                let up = req[0] == 0x35;
                let Some((space, s, _)) = Self::region(addr, len) else {
                    return Reply::refuse(req[0], 0x31);
                };
                if !up && space == Space::Main && s < BOOT.end {
                    return Reply::refuse(0x34, 0x31);
                }
                if up {
                    self.uploads += 1;
                }
                self.xfer = Some(Xfer {
                    up,
                    addr,
                    len,
                    done: 0,
                    next: 1,
                });
                let max = (BLOCK + 2) as u16;
                Reply::now(vec![req[0] + 0x40, 0x20, (max >> 8) as u8, max as u8])
            }
            0x36 if req.len() >= 2 => {
                let Some(x) = self.xfer.clone() else {
                    return Reply::refuse(0x36, 0x24);
                };
                if req[1] != x.next {
                    return Reply::refuse(0x36, 0x73);
                }
                let left = x.len - x.done;
                if x.up {
                    let n = left.min(BLOCK);
                    let (space, s, _) = Self::region(x.addr, x.len).unwrap();
                    let mut d = match space {
                        Space::Main => self.main[s + x.done..s + x.done + n].to_vec(),
                        Space::Eeprom => self.eeprom[s + x.done..s + x.done + n].to_vec(),
                    };
                    if self.read_noise == Some(self.uploads - 1) && x.done == 0 {
                        d[0] ^= 0x01;
                    }
                    let xf = self.xfer.as_mut().unwrap();
                    xf.done += n;
                    xf.next = xf.next.wrapping_add(1);
                    return Reply::now([&[0x76, req[1]][..], &d].concat());
                }
                let data = &req[2..];
                if data.is_empty() || data.len() > BLOCK || data.len() > left {
                    return Reply::refuse(0x36, 0x31);
                }
                self.apply(data);
                let xf = self.xfer.as_mut().unwrap();
                xf.next = xf.next.wrapping_add(1);
                Reply::after(vec![0x76, req[1]], self.block_time)
            }
            0x37 if req.len() == 1 => match self.xfer.take() {
                Some(x) if x.done == x.len => Reply::now(vec![0x77]),
                _ => Reply::refuse(0x37, 0x24),
            },
            sid => Reply::refuse(sid, 0x11),
        }
    }
}

/// What goes wrong in a `SimLink`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    None,
    /// The link drops when the n-th block (from 0) is about to go.
    LinkDrop {
        at_block: usize,
    },
    /// Power is lost halfway through the n-th block: half of it lands.
    PowerLoss {
        at_block: usize,
    },
}

struct Shared(Arc<Mutex<FlashEcu>>);

impl Backend for Shared {
    fn needs_session(&self, sid: u8) -> bool {
        self.0.lock().unwrap().needs_session(sid)
    }
    fn session_dropped(&mut self) {
        self.0.lock().unwrap().session_dropped()
    }
    fn handle(&mut self, request: &[u8]) -> Reply {
        self.0.lock().unwrap().handle(request)
    }
}

/// The link to a `FlashEcu` on a virtual clock: it never sleeps, and `recv` advances the clock.
pub struct SimLink {
    ecu: Arc<Mutex<FlashEcu>>,
    timed: TimedEcu,
    now: Duration,
    down: bool,
    power_off: bool,
    kind: LinkKind,
    pub fault: Fault,
    blocks_sent: usize,
    /// Every request sent, in order.
    pub sent: Vec<Vec<u8>>,
}

impl SimLink {
    pub fn new(ecu: FlashEcu, profile: Profile) -> SimLink {
        let ecu = Arc::new(Mutex::new(ecu));
        SimLink {
            timed: TimedEcu::with_backend(profile, Box::new(Shared(ecu.clone()))),
            ecu,
            now: Duration::ZERO,
            down: false,
            power_off: false,
            kind: LinkKind::Simulator,
            fault: Fault::None,
            blocks_sent: 0,
            sent: Vec::new(),
        }
    }

    /// The ECU, to look at.
    pub fn ecu(&self) -> MutexGuard<'_, FlashEcu> {
        self.ecu.lock().unwrap()
    }

    /// The module's clocked side (what it received, how often S3 dropped the session).
    pub fn timed(&self) -> &TimedEcu {
        &self.timed
    }

    /// Power back on (after a `PowerLoss`).
    pub fn restore_power(&mut self) {
        self.power_off = false;
    }

    /// Says what the link is (a test makes one claim to be a real adapter's).
    pub fn pretend(&mut self, kind: LinkKind) {
        self.kind = kind;
    }
}

impl sealed::Sealed for SimLink {}

impl EcuLink for SimLink {
    fn kind(&self) -> LinkKind {
        self.kind
    }
    fn wired(&self) -> bool {
        true
    }
    fn send(&mut self, req: &[u8]) -> Result<(), LinkError> {
        if self.down {
            return Err(LinkError::Down("the link is down".into()));
        }
        if req.first() == Some(&0x36) && req.len() > 2 {
            let n = self.blocks_sent;
            self.blocks_sent += 1;
            match self.fault {
                Fault::LinkDrop { at_block } if at_block == n => {
                    self.down = true;
                    return Err(LinkError::Down("the cable came out".into()));
                }
                Fault::PowerLoss { at_block } if at_block == n => {
                    self.ecu.lock().unwrap().half_block(&req[2..]);
                    self.down = true;
                    self.power_off = true;
                    return Err(LinkError::Down("the bench supply died".into()));
                }
                _ => {}
            }
        }
        self.sent.push(req.to_vec());
        self.timed.handle(self.now, req);
        Ok(())
    }
    fn recv(&mut self, timeout: Duration) -> Result<Option<Vec<u8>>, LinkError> {
        if self.down {
            return Err(LinkError::Down("the link is down".into()));
        }
        let until = self.now + timeout;
        match self.timed.poll(until) {
            Some(r) => {
                self.now = self.now.max(r.at);
                Ok(Some(r.data))
            }
            None => {
                self.now = until;
                Ok(None)
            }
        }
    }
    fn now(&self) -> Duration {
        self.now
    }
    fn reconnect(&mut self) -> Result<(), LinkError> {
        if self.power_off {
            return Err(LinkError::Down("no power at the ECU".into()));
        }
        self.down = false;
        self.fault = Fault::None;
        self.timed.reset(self.now);
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// Identity and the restore gate.

/// What an ECU reports about itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EcuIdentity {
    pub vin: String,
    pub part: String,
    pub mcu: String,
    pub main_cal_id: String,
    pub main_cvn: String,
    pub sub_cal_id: String,
    pub sub_cvn: String,
}

/// The whole image a restore sends: the main flash and the EEPROM and immobilizer region, as the vault keeps them.
#[derive(Clone, PartialEq, Eq)]
pub struct Image {
    pub main: Vec<u8>,
    pub eeprom: Vec<u8>,
}

impl std::fmt::Debug for Image {
    // the secret part is never shown, not even in a debug print
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Image {{ main: {} bytes, eeprom: kept }}",
            self.main.len()
        )
    }
}

impl Image {
    /// The vehicle's own verified backup, as kept: refused unless both parts are verified now.
    pub fn from_vault(b: &Backup) -> Result<Image, String> {
        Ok(Image {
            main: b.restore_bytes(Part::Main)?,
            eeprom: b.restore_bytes(Part::Eeprom)?,
        })
    }
}

/// Whether `image` has the ECU's geometry: the main flash exactly `MAIN_LEN` bytes and the EEPROM and immobilizer region
/// exactly `EEPROM_LEN`. A backup of another size is refused before any frame is sent or anything erased.
pub fn image_geometry(image: &Image) -> Result<(), String> {
    if image.main.len() != MAIN_LEN || image.eeprom.len() != EEPROM_LEN {
        return Err(format!(
            "the backup's parts are {} and {} bytes, the ECU's are {MAIN_LEN} and {EEPROM_LEN}: a backup of another size \
             is not restored",
            image.main.len(),
            image.eeprom.len()
        ));
    }
    Ok(())
}

/// How a restore reaches its ECU.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// (a): the ECU the backup came from.
    SameEcu,
    /// (b): a same-part replacement for the same vehicle.
    SamePartReplacement,
    /// The one bench-only exception (my answer to the rehearsal question): one spare's whole backup onto another.
    BenchRehearsal,
}

/// My answers, given by hand.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Answers {
    /// The garage vehicle I name for a restore onto a vehicle (its VIN).
    pub garage_vin: Option<String>,
    /// A calibration ID or CVN changed by a recorded write is shown, and I confirm it.
    pub cvn_change: bool,
    /// An ECU in boot mode reports no identity: I confirm it is the one the identity recorded earlier belongs to.
    pub boot_identity: bool,
}

/// What the gate knows.
pub struct Facts<'a> {
    pub backup: &'a Backup,
    pub image: &'a Image,
    /// What the target reports; None in boot mode.
    pub target: Option<&'a EcuIdentity>,
    /// What this session recorded before an interrupted write.
    pub pre_identity: Option<&'a EcuIdentity>,
    /// ICA-194's bench label of the target (None for a vehicle's ECU).
    pub target_label: Option<&'a str>,
    pub garage_vins: &'a [String],
    /// Whether bench identity reads and MCU markings (ICA-197, ICA-193) have confirmed the family. Not yet.
    pub family_confirmed: bool,
    /// Whether a bench rehearsal showed a same-part ECM takes another's whole image. Not yet: (b) is unproven.
    pub rehearsal_proven: bool,
    /// My yes to the rehearsal question.
    pub rehearsal_yes: bool,
    /// Whether the target (a spare) has its own verified backup, to give back afterwards.
    pub target_backup_verified: bool,
    /// The action log's lines.
    pub log: &'a [String],
}

/// The gate's answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Go {
        route: Route,
        notes: Vec<String>,
    },
    /// Shown, and waiting for my confirmation.
    NeedsConfirmation(Vec<String>),
    Refused(String),
}

/// A VIN as compared: upper case, no spaces (a bench donor's VIN has an I and is no garage vehicle's, so the garage's own
/// check of a well-formed VIN is not used here).
fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .to_uppercase()
}

/// Whether a kept value (if any) equals what the ECU reports, ignoring case and outer spaces.
fn same_opt_text(kept: &Option<String>, have: &str) -> bool {
    kept.as_deref()
        .is_some_and(|k| k.trim().eq_ignore_ascii_case(have.trim()))
}

/// A calibration ID as a token of an action-log line: no spaces.
fn log_text(s: &str) -> String {
    s.trim().replace(char::is_whitespace, "_")
}

fn same_text(a: &str, b: &str) -> bool {
    !a.trim().is_empty() && a.trim().eq_ignore_ascii_case(b.trim())
}

/// Whether two label numbers are the same hardware: the same number while the family is unconfirmed; once confirmed, a
/// number on ICA-195's family list (one family) with the same MCU marking.
pub fn same_hardware(
    a_part: &str,
    a_mcu: &str,
    b_part: &str,
    b_mcu: &str,
    family_confirmed: bool,
) -> bool {
    use crate::ecuswap::{families, normal_part};
    let (pa, pb) = (normal_part(a_part), normal_part(b_part));
    if pa == pb && !pa.is_empty() {
        return !family_confirmed || same_text(a_mcu, b_mcu);
    }
    family_confirmed
        && same_text(a_mcu, b_mcu)
        && families().iter().any(|f| {
            f.parts.iter().any(|p| normal_part(p) == pa)
                && f.parts.iter().any(|p| normal_part(p) == pb)
        })
}

/// The restore gate: whether this backup's image may go to this ECU, and by which route. Pure: nothing is sent.
pub fn restore_gate(f: &Facts, a: &Answers) -> Verdict {
    use Verdict::{NeedsConfirmation, Refused};
    let st = f.backup.status();
    if !st.verified {
        return Refused(format!(
            "the backup is not verified ({}): a restore takes the vehicle's own verified whole backup only",
            st.why.unwrap_or_default()
        ));
    }
    if let Err(w) = image_geometry(f.image) {
        return Refused(w);
    }
    for (part, bytes) in [(Part::Main, &f.image.main), (Part::Eeprom, &f.image.eeprom)] {
        match f.backup.stored_sha(part) {
            None => return Refused(format!("the backup keeps no {}: only a whole backup is restored", part.name())),
            Some(h) if h != sha256_hex(bytes) => {
                return Refused(format!(
                    "the image is not the backup's {} unmodified (the hash to send is not the one stored): an edited \
                     image is refused",
                    part.name()
                ))
            }
            Some(_) => {}
        }
    }
    let b = &f.backup.manifest.identity;
    let (Some(b_vin), Some(b_mcu), Some(b_part)) = (&b.vin, &b.mcu_marking, &b.part_number) else {
        return Refused(
            "the backup's identity record lacks the VIN, the MCU marking or the part number".into(),
        );
    };
    // who the target is
    let mut notes = Vec::new();
    let t = match (f.target, f.pre_identity) {
        (Some(t), _) => t,
        (None, Some(p)) => {
            if !a.boot_identity {
                return NeedsConfirmation(vec![
                    "the ECU is in boot mode and reports no identity: it is matched by the identity recorded before the \
                     interrupted write in this session, and that needs my confirmation"
                        .into(),
                ]);
            }
            notes.push("matched in boot mode by the identity recorded before the interrupted write, confirmed".into());
            p
        }
        (None, None) => {
            return Refused(
                "the ECU reports no identity and none was recorded before: it cannot be matched"
                    .into(),
            )
        }
    };
    let garage = |vin: &str| f.garage_vins.iter().any(|g| norm(g) == norm(vin));
    // bench labels first: a donor bench backup never goes onto the truck, and one bench label's never onto another's
    // (but for the rehearsal exception)
    let mut rehearsal = false;
    match (f.target_label, b.bench_label.as_deref()) {
        (Some(x), Some(y)) if x == y => {}
        (Some(_), Some(_)) => {
            let same = same_hardware(b_part, b_mcu, &t.part, &t.mcu, f.family_confirmed);
            if f.rehearsal_yes
                && same
                && !garage(b_vin)
                && !garage(&t.vin)
                && f.target_backup_verified
            {
                rehearsal = true;
            } else {
                return Refused(
                    "another bench label's backup: a backup goes back to the ECU it came from (the bench-only rehearsal \
                     exception needs my yes, the same hardware, no garage VIN and the target's own verified backup)"
                        .into(),
                );
            }
        }
        (None, Some(_)) => {
            return Refused("a donor bench backup onto a vehicle's ECU: refused".into());
        }
        (Some(_), None) => {
            return Refused("a vehicle's backup onto a bench-labeled ECU: refused".into());
        }
        (None, None) => {}
    }
    let identical = same_text(&t.vin, b_vin)
        && same_text(&t.mcu, b_mcu)
        && same_text(
            &crate::ecuswap::normal_part(&t.part),
            &crate::ecuswap::normal_part(b_part),
        );
    let same_opt = |have: &str, kept: &Option<String>| same_opt_text(kept, have);
    let cal_same = same_opt(&t.main_cal_id, &b.main_calibration_id)
        && same_opt(&t.main_cvn, &b.main_cvn)
        && same_opt(&t.sub_cal_id, &b.sub_calibration_id)
        && same_opt(&t.sub_cvn, &b.sub_cvn);
    if rehearsal {
        return Verdict::Go {
            route: Route::BenchRehearsal,
            notes: vec![
                "bench-only rehearsal exception: each spare gets its own backup back afterwards"
                    .into(),
            ],
        };
    }
    if identical {
        // (a), the ECU it came from
        if !cal_same {
            // a recorded write explains the change only when it ended on all four values the ECU reports now
            let want = [
                format!("cal={}", log_text(&t.main_cal_id)),
                format!("cvn={}", t.main_cvn.to_ascii_lowercase()),
                format!("sub={}", log_text(&t.sub_cal_id)),
                format!("sub_cvn={}", t.sub_cvn.to_ascii_lowercase()),
            ];
            let recorded = f.log.iter().any(|l| {
                let l = l.to_ascii_lowercase();
                l.contains(WRITE_LOG)
                    && l.contains("result=ok")
                    && want.iter().all(|w| {
                        l.split_whitespace()
                            .any(|tok| tok == w.to_ascii_lowercase())
                    })
            });
            if !recorded {
                return Refused(
                    "the ECU's calibration ID or CVN differs from the backup's and no recorded write explains it".into(),
                );
            }
            if !a.cvn_change {
                return NeedsConfirmation(vec![format!(
                    "the calibration IDs or CVNs changed by a recorded write: the backup has main {} / {}, sub {} / {}; the ECU \
                     reports main {} / {}, sub {} / {}; confirm to restore the backup over it",
                    b.main_calibration_id.as_deref().unwrap_or("?"),
                    b.main_cvn.as_deref().unwrap_or("?"),
                    b.sub_calibration_id.as_deref().unwrap_or("?"),
                    b.sub_cvn.as_deref().unwrap_or("?"),
                    t.main_cal_id,
                    t.main_cvn,
                    t.sub_cal_id,
                    t.sub_cvn
                )]);
            }
            notes.push("calibration ID or CVN changed by a recorded write: confirmed".into());
        }
        if f.target_label.is_none() {
            // a vehicle: the garage vehicle is named and confirmed
            if !garage(b_vin) {
                return Refused("the backup's VIN is no garage vehicle's".into());
            }
            if a.garage_vin.as_deref().map(norm) != Some(norm(b_vin)) {
                return NeedsConfirmation(vec![format!(
                    "name the garage vehicle ({}) this restore is for and confirm",
                    crate::vin::masked(b_vin)
                )]);
            }
            notes.push("garage vehicle named and confirmed".into());
        } else {
            notes.push(
                "matched by its own identity and bench label; no garage vehicle needed".into(),
            );
        }
        return Verdict::Go {
            route: Route::SameEcu,
            notes,
        };
    }
    // not the same ECU: only (b), a same-part replacement for the garage vehicle, is left
    if !same_hardware(b_part, b_mcu, &t.part, &t.mcu, f.family_confirmed) {
        return Refused(format!(
            "hardware mismatch: the backup is for {b_part} ({b_mcu}), the ECU is {} ({})",
            t.part, t.mcu
        ));
    }
    if f.target_label.is_some() {
        return Refused(
            "a bench ECU takes only its own backup (the VIN or the MCU marking differs)".into(),
        );
    }
    if !garage(b_vin) {
        return Refused("another vehicle's backup: its VIN is no garage vehicle's".into());
    }
    if garage(&t.vin) && !same_text(&t.vin, b_vin) {
        return Refused(
            "the target is another garage vehicle's ECU: another vehicle's backup is refused"
                .into(),
        );
    }
    if !f.rehearsal_proven {
        return Refused(
            "(b) is unproven: a same-part replacement taking another ECU's whole image has not been shown on the bench \
             (T-SB-0134-16); Toyota's route is the VIN write and ECU communication ID registration"
                .into(),
        );
    }
    if a.garage_vin.as_deref().map(norm) != Some(norm(b_vin)) {
        return NeedsConfirmation(vec![format!(
            "name the garage vehicle ({}) this replacement is for and confirm",
            crate::vin::masked(b_vin)
        )]);
    }
    notes.push("same-part replacement for the named garage vehicle, confirmed".into());
    Verdict::Go {
        route: Route::SamePartReplacement,
        notes,
    }
}

// ---------------------------------------------------------------------------------------------------------------------
// The outside tool's restore (until a real family is added, my act): a before-and-after check.

/// Before: whether the target and the backup fit, the vault's hashes of the files the tool will write, and the plan. The
/// secret part's hash is not shown.
pub fn outside_before(f: &Facts, a: &Answers) -> Result<Vec<String>, String> {
    match restore_gate(f, a) {
        Verdict::Refused(w) => Err(w),
        Verdict::NeedsConfirmation(w) => {
            Err(format!("needs my confirmation first: {}", w.join("; ")))
        }
        Verdict::Go { route, notes } => {
            let mut v = vec![format!("route: {route:?}")];
            v.extend(notes);
            v.push(format!(
                "files the tool will write: main {} ({} bytes), eeprom (kept, hash not shown)",
                f.backup.stored_sha(Part::Main).unwrap_or_default(),
                f.image.main.len()
            ));
            v.push("plan: write the whole image unmodified in the tool; read the main flash back; then read the identity over OBD".into());
            Ok(v)
        }
    }
}

/// What `outside_after` found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AfterReport {
    pub ok: bool,
    pub lines: Vec<String>,
}

/// After: the identity read over OBD against the backup's record, and the tool's read-back hashes against the vault's. A
/// read-back that differs is a failed restore.
pub fn outside_after(
    backup: &Backup,
    identity: Option<&EcuIdentity>,
    readback: &[(Part, String)],
) -> AfterReport {
    let mut ok = true;
    let mut lines = Vec::new();
    for part in [Part::Main, Part::Eeprom] {
        let want = backup.stored_sha(part);
        let got = readback.iter().find(|r| r.0 == part).map(|r| r.1.clone());
        match (want, got) {
            (Some(w), Some(g)) if w.eq_ignore_ascii_case(&g) => {
                lines.push(format!("{}: read-back equals the vault's", part.name()))
            }
            (Some(_), Some(_)) => {
                ok = false;
                lines.push(format!(
                    "{}: FAILED, the tool's read-back hash differs from the vault's",
                    part.name()
                ));
            }
            _ => {
                ok = false;
                lines.push(format!(
                    "{}: FAILED, no read-back hash to compare",
                    part.name()
                ));
            }
        }
    }
    let b = &backup.manifest.identity;
    let is = |kept: &Option<String>, have: &str| same_opt_text(kept, have);
    match identity {
        Some(t)
            if is(&b.vin, &t.vin)
                && is(&b.main_calibration_id, &t.main_cal_id)
                && is(&b.main_cvn, &t.main_cvn)
                && is(&b.sub_calibration_id, &t.sub_cal_id)
                && is(&b.sub_cvn, &t.sub_cvn)
                && is(&b.mcu_marking, &t.mcu)
                && b.part_number.as_deref().is_some_and(|p| {
                    crate::ecuswap::normal_part(p) == crate::ecuswap::normal_part(&t.part)
                }) =>
        {
            lines.push("identity over OBD matches the backup's record".into())
        }
        Some(_) => {
            ok = false;
            lines.push("identity over OBD differs from the backup's record".into());
        }
        None => {
            ok = false;
            lines.push("the ECU reports no identity over OBD".into());
        }
    }
    AfterReport { ok, lines }
}

// ---------------------------------------------------------------------------------------------------------------------
// The session and the loop.

/// What gathers the preflight evidence that is not read from the ECU.
pub struct EvidenceBase {
    pub subject: preflight::Subject,
    pub vehicle: preflight::VehicleEvidence,
    pub power: preflight::PowerEvidence,
    pub link: preflight::LinkEvidence,
    pub bench: preflight::BenchEvidence,
}

/// A bench base that passes every gate: made-up readings (steady 13.5 V, a charged computer on mains, nothing else on the
/// bus, Read-Only off), the bench session recognized with my confirmation.
pub fn sim_base(vin: &str, part: &str) -> EvidenceBase {
    use preflight::*;
    let samples = (0..6)
        .map(|i| VoltSample {
            at_ms: i * 1000,
            volts: 13.5,
        })
        .collect();
    EvidenceBase {
        subject: Subject::Bench(BenchSession {
            presence: VEHICLE_ADDRESSES.iter().map(|a| (*a, false)).collect(),
            confirmed: true,
            vin: Reading::Got(Some(vin.into())),
            garage_vins: vec![],
        }),
        vehicle: VehicleEvidence {
            parked: Reading::Got(true),
            speed_kph: Reading::Got(0.0),
            engine_rpm: Reading::Got(0.0),
            ignition_on: Reading::Got(true),
        },
        power: PowerEvidence {
            window: Reading::Got(samples),
            laptop: Reading::Got(LaptopPower {
                percent: 90,
                on_ac: true,
            }),
            guard_held: Reading::Got(true),
        },
        link: LinkEvidence {
            wired: Reading::Got(true),
            mx_plus_unpaired: Reading::Got(true),
            no_splitter_device: Reading::Got(true),
            no_wiflash: Reading::Got(true),
            foreign_requests: Reading::Got(0),
            read_only: Reading::Got(ReadOnlyState {
                session_floor: false,
                vehicle_switch: false,
            }),
        },
        bench: BenchEvidence {
            part_number: part.into(),
            family: FAMILY_SIM.into(),
            runs: vec![],
            flag_set_by_hand: false,
        },
    }
}

/// What the write steps touch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    /// The calibration area only.
    Calibration,
    /// A whole restore: the main flash past the boot loader, and the EEPROM and immobilizer region unchanged.
    Whole,
}

impl Scope {
    /// Whether a write or erase of `len` bytes at `addr` is inside the scope. The boot loader is never inside.
    pub fn allows(self, addr: usize, len: usize) -> bool {
        let Some(end) = addr.checked_add(len) else {
            return false;
        };
        match self {
            Scope::Calibration => addr >= CAL.start && end <= CAL.end,
            Scope::Whole => {
                (addr >= BOOT.end && end <= MAIN_LEN)
                    || (addr >= EEPROM_BASE && end <= EEPROM_BASE + EEPROM_LEN)
            }
        }
    }
}

/// What a flow ended with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Written, read back and equal (the main flash's SHA-256).
    Written {
        main_sha: String,
    },
    /// The write did not hold; the backup was written back and read back equal.
    RolledBack {
        why: String,
    },
    Restored {
        route: Route,
        main_sha: String,
    },
    /// Boot mode left: the stock image written, the ECU reporting the backup's identity again.
    Recovered,
    /// The ECU is running already.
    NothingToRecover,
    NeedsConfirmation(Vec<String>),
}

/// One flash session: the evidence base, the clock's policy and what was recorded.
pub struct Session {
    pub base: EvidenceBase,
    pub volts: Box<dyn FnMut() -> Reading<f64>>,
    pub policy: Policy,
    /// How often a tester present goes out while waiting.
    pub tp_every: Duration,
    /// Whether a way back to stock has been tested for this part number (ICA-155's gate; a rehearsal on the bench shows it).
    pub way_back_tested: bool,
    /// The target's own name in the log (its bench label): never a VIN.
    pub who: String,
    pub log: Vec<String>,
    pub pre_identity: Option<EcuIdentity>,
    /// Whose identity `pre_identity` is (`who`, when the flow recorded it).
    pre_for: Option<String>,
    times: Option<SessionTimes>,
    /// The hash of each region written, with its address, in order: what was sent.
    pub sent: Vec<(usize, String)>,
}

impl Session {
    pub fn new(base: EvidenceBase, who: &str, volts: Box<dyn FnMut() -> Reading<f64>>) -> Session {
        Session {
            base,
            volts,
            policy: Policy::default(),
            tp_every: Duration::from_secs(2),
            way_back_tested: false,
            who: who.into(),
            log: Vec::new(),
            pre_identity: None,
            pre_for: None,
            times: None,
            sent: Vec::new(),
        }
    }

    /// Keeps `pre_identity` only for the ECU it was recorded for: a Session reused for another target (another `who`) must
    /// not match that one in boot mode against the first one's identity.
    fn forget_other_target(&mut self) {
        if self.pre_identity.is_some() && self.pre_for.as_deref() != Some(self.who.as_str()) {
            self.pre_identity = None;
            self.pre_for = None;
        }
    }

    fn remember(&mut self, id: EcuIdentity) {
        self.pre_identity = Some(id);
        self.pre_for = Some(self.who.clone());
    }

    fn note(&mut self, what: &str) {
        let line = format!("{WRITE_LOG} ecu={} {what}", self.who);
        crate::audit::log(&line);
        self.log.push(line);
    }
}

fn guard(link: &dyn EcuLink, s: &mut Session, what: &str) -> Result<(), FlashError> {
    if link.kind() != LinkKind::Simulator {
        s.note(&format!(
            "step={what} result=refused (not a simulator link)"
        ));
        return Err(FlashError::Refused(
            "the write path takes simulator links only: nothing was sent".into(),
        ));
    }
    if let Err(e) = crate::lock::session_allows_changes() {
        s.note(&format!("step={what} result=refused (session read-only)"));
        return Err(FlashError::Refused(e));
    }
    allowed_family(&s.base.bench.family).map_err(FlashError::Refused)?;
    Ok(())
}

fn is_pending(r: &[u8], sid: u8) -> bool {
    r.len() == 3 && r[0] == 0x7F && r[1] == sid && r[2] == 0x78
}

/// Sends `req` once and waits for its answer: a "response pending" extends the wait to P2* (from the module's own record, else
/// 5 s) and the request is never sent again; a tester present goes out while waiting. A negative answer is an error. A
/// module that keeps saying "pending" is given up on after ten times the policy's cap (10 minutes by default) in all.
fn ask(link: &mut dyn EcuLink, s: &mut Session, req: &[u8]) -> Result<Vec<u8>, FlashError> {
    let sid = req[0];
    link.send(req)?;
    let first = s.times.map_or(SessionTimes::DEFAULT.p2, |t| t.p2) + s.policy.margin;
    let start = link.now();
    let mut deadline = start + first;
    let mut next_tp = start + s.tp_every;
    // the whole wait for one request, however many "pending" answers come: ten times the longest wait a module's word buys
    let total = s.policy.cap.mul_f64(10.0 * s.policy.scale).max(first);
    loop {
        let now = link.now();
        if now >= deadline {
            return Err(FlashError::TimedOut { service: sid });
        }
        let until = deadline.min(next_tp);
        match link.recv(until.saturating_sub(now))? {
            Some(r) if is_pending(&r, sid) => {
                if link.now().saturating_sub(start) >= total {
                    s.note(&format!(
                        "step=wait result=gave up (service {sid:02X} kept answering pending past {total:?})"
                    ));
                    return Err(FlashError::TimedOut { service: sid });
                }
                deadline = link.now() + s.policy.pending(s.times);
            }
            Some(r) if r.len() == 3 && r[0] == 0x7F && r[1] == sid => {
                return Err(FlashError::Negative {
                    service: sid,
                    code: r[2],
                })
            }
            Some(r) if r.first() == Some(&(sid + 0x40)) => return Ok(r),
            Some(_) => {} // something else (a late answer): not this request's
            None => {
                if link.now() >= next_tp {
                    link.send(&[0x3E, 0x80])?;
                    next_tp = link.now() + s.tp_every;
                }
            }
        }
    }
}

fn open(link: &mut dyn EcuLink, s: &mut Session) -> Result<(), FlashError> {
    s.times = None;
    let a = ask(link, s, &[0x10, 0x03])?;
    s.times = SessionTimes::from_session_answer(&a);
    let seed = ask(link, s, &[0x27, 0x01])?;
    if seed.len() < 3 {
        return Err(FlashError::Mismatch(
            "the seed answer (67 01) carries no seed".into(),
        ));
    }
    let key = key_for(&seed[2..]);
    ask(link, s, &[&[0x27, 0x02][..], &key].concat())?;
    s.note("step=session result=ok");
    Ok(())
}

/// The identity the ECU reports; None when it reports none (boot mode).
fn identity(link: &mut dyn EcuLink, s: &mut Session) -> Result<Option<EcuIdentity>, FlashError> {
    let mut get = |hi: u8, lo: u8| -> Result<Option<Vec<u8>>, FlashError> {
        match ask(link, s, &[0x22, hi, lo]) {
            Ok(r) if r.len() >= 3 => Ok(Some(r[3..].to_vec())),
            Ok(_) => Err(FlashError::Mismatch(
                "a data identifier answer (62) is too short".into(),
            )),
            Err(FlashError::Negative { code: 0x31, .. }) => Ok(None),
            Err(e) => Err(e),
        }
    };
    let Some(vin) = get(0xF1, 0x90)? else {
        return Ok(None);
    };
    let text = |b: Option<Vec<u8>>| String::from_utf8_lossy(&b.unwrap_or_default()).to_string();
    let hex = |b: Option<Vec<u8>>| {
        b.unwrap_or_default()
            .iter()
            .map(|x| format!("{x:02X}"))
            .collect::<String>()
    };
    let part = get(0xF1, 0x87)?;
    let (mid, mcvn, sid, scvn, mcu) = (
        get(0xF1, 0xA0)?,
        get(0xF1, 0xA1)?,
        get(0xF1, 0xA2)?,
        get(0xF1, 0xA3)?,
        get(0xF1, 0xA4)?,
    );
    Ok(Some(EcuIdentity {
        vin: String::from_utf8_lossy(&vin).to_string(),
        part: text(part),
        mcu: text(mcu),
        main_cal_id: text(mid),
        main_cvn: hex(mcvn),
        sub_cal_id: text(sid),
        sub_cvn: hex(scvn),
    }))
}

fn read_region(
    link: &mut dyn EcuLink,
    s: &mut Session,
    addr: usize,
    len: usize,
) -> Result<Vec<u8>, FlashError> {
    let (a, l) = (addr as u16, len as u16);
    ask(
        link,
        s,
        &[
            0x35,
            0x00,
            0x22,
            (a >> 8) as u8,
            a as u8,
            (l >> 8) as u8,
            l as u8,
        ],
    )?;
    let mut out = Vec::with_capacity(len);
    let mut seq = 1u8;
    let mut blocks = 0usize;
    while out.len() < len {
        blocks += 1;
        if blocks > len.max(1) {
            return Err(FlashError::Mismatch(
                "the read took more blocks than bytes asked for (empty blocks)".into(),
            ));
        }
        let r = ask(link, s, &[0x36, seq])?;
        if r.len() < 3 || r[1] != seq {
            return Err(FlashError::Mismatch(
                "a block came back out of order".into(),
            ));
        }
        out.extend_from_slice(&r[2..]);
        seq = seq.wrapping_add(1);
    }
    ask(link, s, &[0x37])?;
    if out.len() != len {
        return Err(FlashError::Mismatch(
            "the read gave a different length".into(),
        ));
    }
    Ok(out)
}

fn erase_region(
    link: &mut dyn EcuLink,
    s: &mut Session,
    scope: Scope,
    addr: usize,
    len: usize,
) -> Result<(), FlashError> {
    if !scope.allows(addr, len) {
        s.note(&format!(
            "step=erase result=refused addr={addr:#X} len={len} (outside {scope:?})"
        ));
        return Err(FlashError::Refused(format!(
            "an erase of {len} bytes at {addr:#X} is outside what a {scope:?} write may touch"
        )));
    }
    let (a, l) = (addr as u16, len as u16);
    s.note(&format!("step=erase addr={addr:#X} len={len}"));
    ask(
        link,
        s,
        &[
            0x31,
            0x01,
            0xFF,
            0x00,
            (a >> 8) as u8,
            a as u8,
            (l >> 8) as u8,
            l as u8,
        ],
    )?;
    Ok(())
}

fn write_region(
    link: &mut dyn EcuLink,
    s: &mut Session,
    scope: Scope,
    addr: usize,
    data: &[u8],
) -> Result<(), FlashError> {
    if !scope.allows(addr, data.len()) {
        s.note(&format!(
            "step=write result=refused addr={addr:#X} len={} (outside {scope:?})",
            data.len()
        ));
        return Err(FlashError::Refused(format!(
            "a write of {} bytes at {addr:#X} is outside what a {scope:?} write may touch",
            data.len()
        )));
    }
    let (a, l) = (addr as u16, data.len() as u16);
    s.note(&format!(
        "step=write addr={addr:#X} len={} sha={}",
        data.len(),
        &sha256_hex(data)[..12]
    ));
    ask(
        link,
        s,
        &[
            0x34,
            0x00,
            0x22,
            (a >> 8) as u8,
            a as u8,
            (l >> 8) as u8,
            l as u8,
        ],
    )?;
    let blocks = data.len().div_ceil(BLOCK);
    let mut volts = std::mem::replace(&mut s.volts, Box::new(|| Reading::unread("in use")));
    let mut failed: Option<FlashError> = None;
    let end = preflight::run_blocks(blocks, &mut *volts, &mut |n| {
        let seq = ((n + 1) & 0xFF) as u8;
        let chunk = &data[n * BLOCK..((n + 1) * BLOCK).min(data.len())];
        match ask(link, s, &[&[0x36, seq][..], chunk].concat()) {
            Ok(_) => Ok(()),
            Err(e) => {
                let w = e.to_string();
                failed = Some(e);
                Err(w)
            }
        }
    });
    s.volts = volts;
    match end {
        preflight::TransferEnd::Done => {}
        preflight::TransferEnd::Stopped { blocks, why } => {
            s.note(&format!(
                "step=write result=stopped after {blocks} blocks: {why}"
            ));
            return Err(FlashError::Stopped(format!("after {blocks} blocks: {why}")));
        }
        preflight::TransferEnd::Failed { .. } => {
            return Err(failed.unwrap_or(FlashError::Mismatch("a block failed".into())))
        }
    }
    ask(link, s, &[0x37])?;
    s.sent.push((addr, sha256_hex(data)));
    Ok(())
}

fn validate(link: &mut dyn EcuLink, s: &mut Session) -> Result<(), FlashError> {
    ask(link, s, &[0x31, 0x01, 0xFF, 0x02])?;
    s.note("step=validate result=ok");
    Ok(())
}

fn module_id(i: &EcuIdentity) -> preflight::ModuleId {
    preflight::ModuleId {
        part_number: i.part.clone(),
        software_number: "SIM-SW1".into(),
        calibration_id: i.main_cal_id.clone(),
        vin: Some(i.vin.clone()),
        serial: None,
    }
}

/// Every gate over what was read, before anything is erased: Err with the blocked gates in words.
fn run_gates(
    s: &mut Session,
    scope: Scope,
    reads: [String; 2],
    module: &EcuIdentity,
    image: preflight::ModuleId,
    trusted: bool,
) -> Result<(), FlashError> {
    use preflight::*;
    let areas = match scope {
        Scope::Calibration => Areas {
            write: vec![(CAL.start as u32, CAL.end as u32)],
            calibration: vec![(CAL.start as u32, CAL.end as u32)],
        },
        Scope::Whole => Areas {
            write: vec![
                (BOOT.end as u32, MAIN_LEN as u32),
                (EEPROM_BASE as u32, (EEPROM_BASE + EEPROM_LEN) as u32),
            ],
            calibration: vec![(CAL.start as u32, CAL.end as u32)],
        },
    };
    let e = Evidence {
        subject: s.base.subject.clone(),
        image: ImageEvidence {
            reads: Reading::Got(reads),
            module: Reading::Got(module_id(module)),
            image: Reading::Got(image),
            checksums_trusted: Reading::Got(trusted),
            areas: Reading::Got(areas),
            way_back: Reading::Got((module.part.clone(), s.way_back_tested)),
        },
        vehicle: s.base.vehicle.clone(),
        power: s.base.power.clone(),
        link: s.base.link.clone(),
        bench: s.base.bench.clone(),
    };
    let r = evaluate(&e);
    // a whole restore writes outside the calibration area by design: its own gate (`restore_gate`) stands in for that one
    let blocked: Vec<_> = r
        .blocked()
        .into_iter()
        .filter(|g| !(scope == Scope::Whole && g.name == "calibration area only"))
        .map(|g| format!("{}: {} ({})", g.name, g.reason, g.evidence))
        .collect();
    if blocked.is_empty() {
        s.note("step=preflight result=ok");
        Ok(())
    } else {
        s.note(&format!(
            "step=preflight result=refused gates={}",
            blocked.len()
        ));
        Err(FlashError::Refused(format!(
            "preflight blocked: {}",
            blocked.join("; ")
        )))
    }
}

/// The gates that still mean something with the ECU in boot mode (no identity, no image to compare): the vehicle, power and
/// link groups, which hold the battery, the mains, the wired link and the Read-Only switch. Before the first erase of a
/// recovery. (A rollback, in the middle of a write that already passed every gate, is exempt: stopping it would leave the
/// ECU half-written.)
fn run_boot_gates(s: &mut Session) -> Result<(), FlashError> {
    use preflight::*;
    const WHY: &str = "the ECU is in boot mode";
    let e = Evidence {
        subject: s.base.subject.clone(),
        image: ImageEvidence {
            reads: Reading::unread(WHY),
            module: Reading::unread(WHY),
            image: Reading::unread(WHY),
            checksums_trusted: Reading::unread(WHY),
            areas: Reading::unread(WHY),
            way_back: Reading::unread(WHY),
        },
        vehicle: s.base.vehicle.clone(),
        power: s.base.power.clone(),
        link: s.base.link.clone(),
        bench: s.base.bench.clone(),
    };
    let blocked: Vec<_> = evaluate(&e)
        .blocked()
        .into_iter()
        .filter(|g| matches!(g.group, "vehicle" | "power" | "link"))
        .map(|g| format!("{}: {} ({})", g.name, g.reason, g.evidence))
        .collect();
    if blocked.is_empty() {
        s.note("step=preflight result=ok (boot mode: vehicle, power and link gates)");
        Ok(())
    } else {
        s.note(&format!(
            "step=preflight result=refused gates={} (boot mode)",
            blocked.len()
        ));
        Err(FlashError::Refused(format!(
            "preflight blocked the recovery: {}",
            blocked.join("; ")
        )))
    }
}

fn cal_identity(cal: &[u8]) -> preflight::ModuleId {
    let t = |a: usize, n: usize| String::from_utf8_lossy(&cal[a..a + n]).trim().to_string();
    preflight::ModuleId {
        part_number: t(0, 11),
        software_number: "SIM-SW1".into(),
        calibration_id: t(96, 16),
        vin: None,
        serial: None,
    }
}

/// Reads the whole main flash twice (rule 1) and returns it with both hashes.
fn double_read(
    link: &mut dyn EcuLink,
    s: &mut Session,
) -> Result<(Vec<u8>, [String; 2]), FlashError> {
    let a = read_region(link, s, 0, MAIN_LEN)?;
    let b = read_region(link, s, 0, MAIN_LEN)?;
    let h = [sha256_hex(&a), sha256_hex(&b)];
    s.note(&format!(
        "step=double-read sha1={} sha2={}",
        &h[0][..12],
        &h[1][..12]
    ));
    Ok((a, h))
}

/// Writes a calibration area (rule 6: the calibration only), through every gate, reading back and comparing (rule 7), and
/// the backup back on any doubt. `backup` is the vehicle's or bench ECU's own verified whole backup (rule 1).
pub fn calibration_write(
    link: &mut dyn EcuLink,
    s: &mut Session,
    backup: &Backup,
    new_cal: &[u8],
) -> Result<Outcome, FlashError> {
    guard(link, s, "calibration-write")?;
    open(link, s)?;
    let Some(id) = identity(link, s)? else {
        return Err(FlashError::Refused(
            "the ECU is in boot mode: recover it from the backup first".into(),
        ));
    };
    s.remember(id.clone());
    let st = backup.status();
    if !st.verified {
        s.note("step=backup result=refused (not verified)");
        return Err(FlashError::Refused(format!(
            "the backup is not verified: {}",
            st.why.unwrap_or_default()
        )));
    }
    let stored = backup.stored_sha(Part::Main).unwrap_or_default();
    if new_cal.len() != CAL.len() {
        return Err(FlashError::Refused(
            "the image is not a calibration area".into(),
        ));
    }
    let (before, hashes) = double_read(link, s)?;
    run_gates(
        s,
        Scope::Calibration,
        hashes.clone(),
        &id,
        cal_identity(new_cal),
        cal_ok_area(new_cal),
    )?;
    if hashes[0] != stored {
        s.note("step=backup result=refused (the ECU's flash is not the backup's)");
        return Err(FlashError::Refused(
            "the ECU's main flash is not what the verified backup holds: take a new backup first"
                .into(),
        ));
    }
    let eeprom_before = sha256_hex(&read_region(link, s, EEPROM_BASE, EEPROM_LEN)?);
    let mut expected = before;
    expected[CAL.clone()].copy_from_slice(new_cal);
    let want = sha256_hex(&expected);
    let go = (|| -> Result<(), FlashError> {
        erase_region(link, s, Scope::Calibration, CAL.start, CAL.len())?;
        write_region(link, s, Scope::Calibration, CAL.start, new_cal)?;
        validate(link, s)
    })();
    match go {
        Ok(()) => {}
        Err(e @ (FlashError::Link(_) | FlashError::TimedOut { .. })) => {
            s.note(&format!(
                "step=write result=lost ({e}): the ECU may be in boot mode"
            ));
            return Err(e);
        }
        Err(e @ FlashError::Stopped(_)) => return Err(e),
        Err(e) => return rollback(link, s, backup, &format!("the write did not complete: {e}")),
    }
    let after = read_region(link, s, 0, MAIN_LEN)?;
    let eeprom_after = sha256_hex(&read_region(link, s, EEPROM_BASE, EEPROM_LEN)?);
    if sha256_hex(&after) != want || eeprom_after != eeprom_before {
        return rollback(
            link,
            s,
            backup,
            "the read-back differs from what was written",
        );
    }
    s.note(&format!("step=readback result=ok sha={}", &want[..12]));
    let new_id = identity(link, s)?.unwrap_or_else(|| EcuIdentity {
        vin: String::new(),
        part: String::new(),
        mcu: String::new(),
        main_cal_id: String::new(),
        main_cvn: String::new(),
        sub_cal_id: String::new(),
        sub_cvn: String::new(),
    });
    let cvn = new_id.main_cvn.to_ascii_lowercase();
    s.note(&format!(
        "result=ok cal={} cvn={cvn} sub={} sub_cvn={}",
        log_text(&new_id.main_cal_id),
        log_text(&new_id.sub_cal_id),
        new_id.sub_cvn.to_ascii_lowercase()
    ));
    Ok(Outcome::Written { main_sha: want })
}

fn cal_ok_area(cal: &[u8]) -> bool {
    let (body, tail) = cal.split_at(cal.len() - 4);
    tail == sum32(body).to_le_bytes()
}

/// The backup's calibration area written back (any doubt), read back and compared.
fn rollback(
    link: &mut dyn EcuLink,
    s: &mut Session,
    backup: &Backup,
    why: &str,
) -> Result<Outcome, FlashError> {
    s.note(&format!("step=rollback why={why}"));
    let stock = backup
        .restore_bytes(Part::Main)
        .map_err(FlashError::Refused)?;
    let cal = stock[CAL.clone()].to_vec();
    erase_region(link, s, Scope::Calibration, CAL.start, CAL.len())?;
    write_region(link, s, Scope::Calibration, CAL.start, &cal)?;
    validate(link, s)?;
    let now = read_region(link, s, 0, MAIN_LEN)?;
    if sha256_hex(&now) != backup.stored_sha(Part::Main).unwrap_or_default() {
        s.note("step=rollback result=failed");
        return Err(FlashError::Mismatch(
            "the backup written back does not read back equal: recover the ECU before anything else".into(),
        ));
    }
    s.note("step=rollback result=ok");
    Ok(Outcome::RolledBack { why: why.into() })
}

/// The ECU's main flash and EEPROM through a whole restore: erase, write, validate, read back, compare. `image` is what the
/// gate passed.
///
/// A read-back whose hash differs from the vault's is a `Mismatch` with no retry and no rollback: the backup is what was
/// being written, so there is nothing older to go back to, and the ECU may still report a sound calibration (so `recover`
/// finds nothing to do). The way on is a new `restore` from the same backup, or the outside tool; the log line says so.
fn whole_restore(
    link: &mut dyn EcuLink,
    s: &mut Session,
    backup: &Backup,
    image: &Image,
    route: Route,
) -> Result<Outcome, FlashError> {
    // every region the four steps touch is checked before the first erase: a refusal halfway would leave the ECU erased
    image_geometry(image).map_err(FlashError::Refused)?;
    for (what, addr, len) in [
        ("erase of the main flash", BOOT.end, MAIN_LEN - BOOT.end),
        (
            "write of the main flash",
            BOOT.end,
            image.main.len() - BOOT.end,
        ),
        ("erase of the EEPROM region", EEPROM_BASE, EEPROM_LEN),
        (
            "write of the EEPROM region",
            EEPROM_BASE,
            image.eeprom.len(),
        ),
    ] {
        if !Scope::Whole.allows(addr, len) {
            s.note(&format!(
                "step=restore result=refused ({what} at {addr:#X}, {len} bytes, is outside a whole restore)"
            ));
            return Err(FlashError::Refused(format!(
                "the {what} ({len} bytes at {addr:#X}) is outside what a whole restore may touch: nothing was erased"
            )));
        }
    }
    erase_region(link, s, Scope::Whole, BOOT.end, MAIN_LEN - BOOT.end)?;
    write_region(link, s, Scope::Whole, BOOT.end, &image.main[BOOT.end..])?;
    erase_region(link, s, Scope::Whole, EEPROM_BASE, EEPROM_LEN)?;
    write_region(link, s, Scope::Whole, EEPROM_BASE, &image.eeprom)?;
    validate(link, s)?;
    let main = sha256_hex(&read_region(link, s, 0, MAIN_LEN)?);
    let eeprom = sha256_hex(&read_region(link, s, EEPROM_BASE, EEPROM_LEN)?);
    if Some(&main) != backup.stored_sha(Part::Main).as_ref()
        || Some(&eeprom) != backup.stored_sha(Part::Eeprom).as_ref()
    {
        s.note(
            "step=readback result=FAILED (differs from the vault's hashes): no automatic way back, restore again from \
             the same backup (or use the outside tool) before anything else",
        );
        return Err(FlashError::Mismatch(
            "the read-back hash differs from the vault's".into(),
        ));
    }
    s.note(&format!("step=readback result=ok sha={}", &main[..12]));
    s.note(&format!("result=ok restore route={route:?}"));
    Ok(Outcome::Restored {
        route,
        main_sha: main,
    })
}

/// A restore of `image` (the vault's whole backup, unmodified) to the ECU on `link`, through the restore gate and every
/// preflight gate, read back and compared with the vault's hashes.
pub fn restore(
    link: &mut dyn EcuLink,
    s: &mut Session,
    backup: &Backup,
    image: &Image,
    target_label: Option<&str>,
    ctx: &RestoreContext,
    answers: &Answers,
) -> Result<Outcome, FlashError> {
    guard(link, s, "restore")?;
    if let Err(w) = image_geometry(image) {
        s.note("step=restore-gate result=refused (the image is not the ECU's size)");
        return Err(FlashError::Refused(w));
    }
    s.forget_other_target();
    open(link, s)?;
    let id = identity(link, s)?;
    if let Some(i) = &id {
        if s.pre_identity.is_none() {
            s.remember(i.clone());
        }
    }
    let facts = Facts {
        backup,
        image,
        target: id.as_ref(),
        pre_identity: s.pre_identity.as_ref(),
        target_label,
        garage_vins: &ctx.garage_vins,
        family_confirmed: ctx.family_confirmed,
        rehearsal_proven: ctx.rehearsal_proven,
        rehearsal_yes: ctx.rehearsal_yes,
        target_backup_verified: ctx.target_backup_verified,
        log: &ctx.log,
    };
    let route = match restore_gate(&facts, answers) {
        Verdict::Refused(w) => {
            s.note("step=restore-gate result=refused");
            return Err(FlashError::Refused(w));
        }
        Verdict::NeedsConfirmation(w) => return Ok(Outcome::NeedsConfirmation(w)),
        Verdict::Go { route, .. } => route,
    };
    s.note(&format!("step=restore-gate result=ok route={route:?}"));
    let (cur, hashes) = double_read(link, s)?;
    if cur[BOOT.clone()] != image.main[BOOT.clone()] {
        return Err(FlashError::Refused(
            "hardware mismatch: the boot loader differs from the backup's".into(),
        ));
    }
    let module = id.clone().or_else(|| s.pre_identity.clone()).unwrap();
    let image_id = cal_identity(&image.main[CAL.clone()]);
    run_gates(
        s,
        Scope::Whole,
        hashes,
        &module,
        preflight::ModuleId {
            vin: Some(module.vin.clone()),
            part_number: module.part.clone(),
            calibration_id: module.main_cal_id.clone(),
            ..image_id
        },
        cal_ok(&image.main),
    )?;
    whole_restore(link, s, backup, image, route)
}

/// What a restore needs besides the link and the backup.
#[derive(Clone, Debug, Default)]
pub struct RestoreContext {
    pub garage_vins: Vec<String>,
    pub family_confirmed: bool,
    pub rehearsal_proven: bool,
    pub rehearsal_yes: bool,
    pub target_backup_verified: bool,
    /// The action log's lines (this session's, and earlier ones).
    pub log: Vec<String>,
}

/// Brings an ECU left in boot mode back: the stock image written from the verified backup (the calibration area, or the
/// whole of it when the EEPROM and immobilizer region does not match the backup's), matched by the identity recorded before
/// the interrupted write and my confirmation, until the ECU reports the backup's identity again.
pub fn recover(
    link: &mut dyn EcuLink,
    s: &mut Session,
    backup: &Backup,
    ctx: &RestoreContext,
    answers: &Answers,
    label: Option<&str>,
) -> Result<Outcome, FlashError> {
    guard(link, s, "recover")?;
    s.forget_other_target();
    link.reconnect()?;
    open(link, s)?;
    if identity(link, s)?.is_some() {
        s.note("step=recover result=nothing to do (the ECU is running)");
        return Ok(Outcome::NothingToRecover);
    }
    let image = Image::from_vault(backup).map_err(FlashError::Refused)?;
    image_geometry(&image).map_err(FlashError::Refused)?;
    let facts = Facts {
        backup,
        image: &image,
        target: None,
        pre_identity: s.pre_identity.as_ref(),
        target_label: label,
        garage_vins: &ctx.garage_vins,
        family_confirmed: ctx.family_confirmed,
        rehearsal_proven: ctx.rehearsal_proven,
        rehearsal_yes: ctx.rehearsal_yes,
        target_backup_verified: ctx.target_backup_verified,
        log: &ctx.log,
    };
    let route = match restore_gate(&facts, answers) {
        Verdict::Refused(w) => return Err(FlashError::Refused(w)),
        Verdict::NeedsConfirmation(w) => return Ok(Outcome::NeedsConfirmation(w)),
        Verdict::Go { route, .. } => route,
    };
    run_boot_gates(s)?;
    let eeprom_ok = sha256_hex(&read_region(link, s, EEPROM_BASE, EEPROM_LEN)?)
        == backup.stored_sha(Part::Eeprom).unwrap_or_default();
    s.note(&format!("step=recover eeprom_intact={eeprom_ok}"));
    if eeprom_ok {
        erase_region(link, s, Scope::Calibration, CAL.start, CAL.len())?;
        write_region(
            link,
            s,
            Scope::Calibration,
            CAL.start,
            &image.main[CAL.clone()],
        )?;
        validate(link, s)?;
        let now = sha256_hex(&read_region(link, s, 0, MAIN_LEN)?);
        if Some(&now) != backup.stored_sha(Part::Main).as_ref() {
            return Err(FlashError::Mismatch(
                "the stock calibration does not read back equal".into(),
            ));
        }
    } else {
        whole_restore(link, s, backup, &image, route)?;
    }
    let back = identity(link, s)?;
    if back.is_none() || back.as_ref() != s.pre_identity.as_ref() {
        return Err(FlashError::Mismatch(
            "the ECU does not report its earlier identity after recovery".into(),
        ));
    }
    s.note("result=ok recovered");
    Ok(Outcome::Recovered)
}

#[cfg(test)]
mod tests;
