//! The virtual bench's programming ECU (ICA-151, step 2): one made-up ECU to rehearse a whole programming session on, with
//! every refusal and every fault that session can meet. Built only for this crate's tests or with the non-default
//! `flash-sim` feature, like `flash.rs`: the installed build has none of it, and no command, window or `icarus mcp` tool
//! reaches it. It answers over `canlink::SimBus` and `passthru::SimPassThru` through `simtime::Timed`.
//!
//! Everything in it is invented: the memory layout, the routine IDs, the seed and key (`InventedKey`), the part numbers.
//! It is generic ISO 14229-1, written from memory of the standard and not from any maker's module. What was checked: the
//! all-zero seed for a level already unlocked and the refusals 35, 36 and 37 are as AUTOSAR's public Diagnostic
//! Communication Manager specification (R22-11) has them. What could not be: what a server does with a block counter
//! repeated by a tester that lost its answer. `Repeat::AnswerAgain`, the default, is ISO 14229-1's rule as I remember it;
//! `Repeat::Refuse` is the other reading, so a flash loop can be tried against both.
//!
//! - **Memory** (`Layout`): a boot area nothing writes; a calibration area with its own checksum, described the way
//!   `icarus_core::checksum` describes any image's; and a protected area standing for immobilizer data. The protected
//!   area is read only for a whole-module backup and written only by a whole restore, unchanged (`Grant`).
//! - **Boot mode**: an erase sets "programming incomplete", which only a passing check-memory clears. A reset with it set,
//!   or with a wrong checksum in the image, comes up in boot mode: only `BOOT_SERVICES` answer.
//! - **Refusals** come from one place (`ProgEcu::refusal`), in ISO 14229-1's order; what a service checks after that is
//!   its own, and `handle` alone turns a code into `7F`.
//! - **Faults** (`Fault`) are one-shot switches: each fires once, at a place it names, and leaves the ECU as it says.

use crate::flash::{Module, Route, Verdict};
use crate::simecu::{Act, Condition, EcuState};
use crate::simtime::{Backend, Reply, Whole};
use crate::timing::SessionTimes;
use icarus_core::checksum::{self, Algorithm, Spec, StoredAs};
use std::ops::Range;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The invented routine that erases (`31 01`, the ID, then an address and length as 34 has them).
pub const ERASE: u16 = 0x02E1;
/// The invented routine that checks the memory (`31 01`, the ID, then the CRC-32 the calibration area should have).
pub const CHECK_MEMORY: u16 = 0x02C4;
/// The only services boot mode answers.
pub const BOOT_SERVICES: &[u8] = &[0x10, 0x11, 0x27, 0x31, 0x34, 0x36, 0x37, 0x3E];
/// Wrong keys in a row before the lockout.
pub const KEY_TRIES: u32 = 3;
/// The supply under which nothing is erased or written: T-SB-0134-16's floor for a reflash.
pub const SUPPLY_FLOOR: f64 = 11.8;
/// The largest image `ProgEcu::load` takes.
const MAX_IMAGE: u64 = 16 * 1024 * 1024;
/// What a wrong identity (`Fault::WrongIdentity`) reports.
pub const WRONG_ID: &[u8; 16] = b"BENCH-WRONG-0001";

/// The MCU marking and the second processor's calibration ID it reports: hardware, not in the image.
pub const MCU: &[u8; 16] = b"SIMMCU-PROG-0001";
pub const SUB_CAL_ID: &[u8; 16] = b"BENCH-SUB-PROG01";
pub const SUB_CVN: [u8; 4] = [0xBE, 0x4C, 0x00, 0x51];

/// What `flash.rs` has to know of it, in the default layout (ICA-267).
pub static MODULE: Module = Module {
    main_len: 0x4000,
    boot: 0..0x1000,
    cal: 0x1000..0x2000,
    eeprom: 0x3000..0x3100,
    programming_session: true,
    key: |seed| {
        seed.try_into()
            .map(|s| InventedKey.key(s).to_vec())
            .unwrap_or_default()
    },
    // 22: two bytes each of length and address
    erase: &[0x31, 0x01, (ERASE >> 8) as u8, ERASE as u8, 0x22],
    check: &[0x31, 0x01, (CHECK_MEMORY >> 8) as u8, CHECK_MEMORY as u8],
    check_crc: true,
    restarts: true,
    part: 0..16,
    cal_id: 16..32,
    sound: |main| {
        let l = Layout::default();
        let s = made_up_checksum(&l);
        main.len() >= l.cal.end && checksum::stored(&s, main) == checksum::compute(&s, main)
    },
    whole_restore: false,
};

/// Where things are in the image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    pub boot: Range<usize>,
    pub cal: Range<usize>,
    pub protected: Range<usize>,
    /// An erase starts and ends on a multiple of this.
    pub sector: usize,
    /// 16 bytes each: the part number (22 F187) and the calibration ID (22 F188, and F1A0 as `flash.rs` asks for it).
    pub part: usize,
    pub cal_id: usize,
    /// 17 bytes: the VIN (22 F190).
    pub vin: usize,
    /// The rev limiter, rpm, two bytes, big-endian.
    pub limiter: usize,
}

impl Default for Layout {
    fn default() -> Layout {
        Layout {
            boot: 0..0x1000,
            cal: 0x1000..0x2000,
            protected: 0x3000..0x3100,
            sector: 0x100,
            part: 0x1000,
            cal_id: 0x1010,
            vin: 0x3000,
            limiter: 0x1020,
        }
    }
}

impl Layout {
    fn check(&self, size: usize) -> Result<(), String> {
        let areas = [&self.boot, &self.cal, &self.protected];
        if self.sector == 0 || self.cal.is_empty() || areas.iter().any(|a| a.start > a.end) {
            return Err(
                "the layout has an empty calibration area, sector or a backward range".into(),
            );
        }
        for (i, a) in areas.iter().enumerate() {
            if a.end > size {
                return Err(format!("the layout reaches past the image's {size} bytes"));
            }
            if areas[i + 1..].iter().any(|b| overlap(a, b)) {
                return Err("two of the layout's areas overlap".into());
            }
        }
        for a in [&self.cal, &self.protected] {
            if a.start % self.sector != 0 || a.end % self.sector != 0 {
                return Err("an area does not start and end on a sector".into());
            }
        }
        let fields = [
            (self.part, 16),
            (self.cal_id, 16),
            (self.vin, 17),
            (self.limiter, 2),
        ];
        if fields
            .iter()
            .any(|(at, n)| at.checked_add(*n).is_none_or(|end| end > size))
        {
            return Err("a field of the layout is past the image's end".into());
        }
        Ok(())
    }
}

fn overlap(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start < b.end && b.start < a.end
}

fn within(inner: &Range<usize>, outer: &Range<usize>) -> bool {
    inner.start >= outer.start && inner.end <= outer.end
}

/// The made-up image's own checksum: a CRC-32 over the calibration area, kept in its last four bytes.
pub fn made_up_checksum(l: &Layout) -> Spec {
    Spec {
        name: "calibration".into(),
        algorithm: Algorithm::Crc32,
        ranges: std::iter::once(l.cal.start..=l.cal.end - 5).collect(),
        store: l.cal.end - 4,
        stored_as: StoredAs::Value,
        target: 0,
        source: "made up for this simulator".into(),
        checked: true,
    }
}

/// A made-up image in the default layout, its checksum right. `seed` varies the filler.
pub fn made_up_image(vin: &str, limiter: u16, seed: u8) -> Vec<u8> {
    let l = Layout::default();
    let mut m: Vec<u8> = (0..0x4000usize)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed) ^ (i >> 8) as u8)
        .collect();
    m[l.part..l.part + 16].copy_from_slice(b"BENCH-PART-00001");
    m[l.cal_id..l.cal_id + 16].copy_from_slice(b"BENCH-CAL-PROG01");
    m[l.limiter..l.limiter + 2].copy_from_slice(&limiter.to_be_bytes());
    let mut v = vin.as_bytes().to_vec();
    v.resize(17, 0);
    m[l.vin..l.vin + 17].copy_from_slice(&v);
    reseal(&mut m, &[made_up_checksum(&l)]);
    m
}

/// Puts the right number in every checksum of `image`, as an editor does after a change.
pub fn reseal(image: &mut [u8], specs: &[Spec]) {
    for s in specs {
        let (v, w) = (checksum::compute(s, image), s.algorithm.width());
        let le = matches!(s.algorithm, Algorithm::Sum16Le | Algorithm::Sum32Le);
        for k in 0..w {
            let shift = 8 * if le { k } else { w - 1 - k };
            image[s.store + k] = (v >> shift) as u8;
        }
    }
}

/// CRC-32 of `bytes`, by `checksum.rs`, as check-memory compares it.
pub fn crc32(bytes: &[u8]) -> u32 {
    if bytes.is_empty() {
        return 0;
    }
    let spec = Spec {
        name: String::new(),
        algorithm: Algorithm::Crc32,
        ranges: std::iter::once(0..=bytes.len() - 1).collect(),
        store: 0,
        stored_as: StoredAs::Value,
        target: 0,
        source: String::new(),
        checked: true,
    };
    checksum::compute(&spec, bytes) as u32
}

/// How a seed becomes a key.
pub trait KeyAlgorithm: Send {
    /// The n-th seed: never all zero, which says "already unlocked".
    fn seed(&self, n: u32) -> [u8; 4];
    fn key(&self, seed: [u8; 4]) -> [u8; 4];
}

/// The simulator's own, INVENTED for it: no real module uses it, and it opens none.
pub struct InventedKey;

impl KeyAlgorithm for InventedKey {
    fn seed(&self, n: u32) -> [u8; 4] {
        (n.wrapping_mul(0x1D87_2B41).wrapping_add(0x5EED_0001) | 1).to_be_bytes()
    }
    fn key(&self, seed: [u8; 4]) -> [u8; 4] {
        (!u32::from_be_bytes(seed).rotate_left(5) ^ 0x1CA2_0151).to_be_bytes()
    }
}

/// What the ECU does with a block whose counter is the last one it took.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repeat {
    /// Answers as before and writes nothing again: the tester lost the answer.
    #[default]
    AnswerAgain,
    /// Refuses it as a wrong counter (73).
    Refuse,
}

/// What the job at hand may touch besides the calibration area.
#[derive(Clone, Default, PartialEq, Eq)]
pub enum Grant {
    /// A calibration write, or a restore of the calibration area: never the protected area.
    #[default]
    Calibration,
    /// A whole-module backup: every byte may be read, the protected area too. Nothing more may be written.
    WholeBackup,
    /// A whole restore of the vehicle's own verified backup: the protected area is written too, with exactly its bytes.
    /// Only `Grant::whole_restore` makes one.
    WholeRestore(Restore),
}

/// The backup's protected bytes, never shown.
#[derive(Clone, PartialEq, Eq)]
pub struct Restore(Vec<u8>);

impl Grant {
    /// A whole restore, only on `flash::restore_gate`'s own "go" for the ECU the backup came from or a same-part
    /// replacement for the same vehicle (ICA-157). `protected` is the backup's protected area.
    pub fn whole_restore(verdict: &Verdict, protected: &[u8]) -> Result<Grant, String> {
        match verdict {
            Verdict::Go {
                route: Route::SameEcu | Route::SamePartReplacement,
                ..
            } => Ok(Grant::WholeRestore(Restore(protected.to_vec()))),
            Verdict::Go { route, .. } => {
                Err(format!("{route:?} is no restore of the vehicle's own"))
            }
            Verdict::NeedsConfirmation(_) => {
                Err("the restore gate waits for my confirmation".into())
            }
            Verdict::Refused(why) => Err(why.clone()),
        }
    }
}

impl std::fmt::Debug for Grant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Grant::Calibration => "Calibration",
            Grant::WholeBackup => "WholeBackup",
            Grant::WholeRestore(_) => "WholeRestore(kept)",
        })
    }
}

/// A one-shot fault. Blocks are counted over the ECU's life from 0: data blocks taken, and blocks (36 or 23) read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// Power goes halfway through writing the block: half of it lands. Off until `power_on`, then boot mode.
    PowerLostAtBlock(usize),
    /// Power goes halfway through the next erase: half of it is blank. Off until `power_on`, then boot mode.
    PowerLostMidErase,
    /// The block is written, but its answer is lost and so is the cable until `link_up`. The ECU keeps its power.
    LinkDropAfterBlock(usize),
    /// The next erase says "response pending" and never finishes; `power_on` ends it.
    EndlessPending,
    /// The next erase is done, and the ECU says nothing more until `power_on`.
    SilentAfterErase,
    /// The supply dips as the block comes: refused 93 (voltage too low), nothing written. The next try is taken.
    VoltageDip(usize),
    /// The supply falls to 11.5 V as the block comes and stays there (`supply`): every erase and block is refused 93.
    SupplySag(usize),
    /// The next identity read answers another part number and calibration ID.
    WrongIdentity,
    /// The block is stored with one bit flipped, and answered as good.
    BitFlip(usize),
    /// The block is read out with one bit flipped; the memory is right.
    CorruptRead(usize),
    /// The block is refused 72 (general programming failure), nothing written. The next try is taken.
    ProgrammingFailure(usize),
    /// A bench read is cut off at this block: the ECU does not run until its main flash is read again
    /// (`act(Act::ReadMainFlash)`, ICA-196).
    ReadCutShort(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Session {
    Default,
    Programming,
    Extended,
}

struct Transfer {
    up: bool,
    range: Range<usize>,
    done: usize,
    /// The counter the next block must carry.
    next: u8,
    /// The last block's counter and, for a read, what it answered.
    last: Option<(u8, Vec<u8>)>,
}

/// A service: its shortest request, the sub-functions it knows, the sessions it answers in, whether it needs the unlock.
struct Service {
    sid: u8,
    min_len: usize,
    subs: &'static [u8],
    sessions: &'static [Session],
    unlock: bool,
}

const ANY: &[Session] = &[Session::Default, Session::Programming, Session::Extended];
const NOT_DEFAULT: &[Session] = &[Session::Programming, Session::Extended];
const PROGRAMMING: &[Session] = &[Session::Programming];

const fn service(
    sid: u8,
    min_len: usize,
    subs: &'static [u8],
    sessions: &'static [Session],
    unlock: bool,
) -> Service {
    Service {
        sid,
        min_len,
        subs,
        sessions,
        unlock,
    }
}

const SERVICES: &[Service] = &[
    service(0x10, 2, &[1, 2, 3], ANY, false),
    service(0x11, 2, &[1], ANY, false),
    service(0x22, 3, &[], ANY, false),
    service(0x23, 2, &[], NOT_DEFAULT, true),
    service(0x27, 2, &[1, 2], NOT_DEFAULT, false),
    service(0x31, 4, &[1], PROGRAMMING, true),
    service(0x34, 3, &[], PROGRAMMING, true),
    service(0x35, 3, &[], PROGRAMMING, true),
    service(0x36, 2, &[], PROGRAMMING, true),
    service(0x37, 1, &[], PROGRAMMING, true),
    service(0x3E, 2, &[0], ANY, false),
];

/// What a service comes to: an answer, silence, or a refusal's code.
type Outcome = Result<Option<Reply>, u8>;

pub struct ProgEcu {
    pub image: Vec<u8>,
    pub layout: Layout,
    checksums: Vec<Spec>,
    key: Box<dyn KeyAlgorithm>,
    pub grant: Grant,
    pub repeat: Repeat,
    /// 10 02 is taken only from the extended session (else refused 7E).
    pub extended_first: bool,
    /// The longest 36, counting the service and the counter (what 74 and 75 declare), at least 3.
    pub max_block: usize,
    pub times: SessionTimes,
    pub s3: Duration,
    /// How long it is silent after `51 01`.
    pub reset_time: Duration,
    /// How long three wrong keys lock it out for. A reset does not shorten it.
    pub lockout: Duration,
    pub erase_per_sector: Duration,
    pub block_time: Duration,
    /// The supply it runs on, volts.
    pub supply: f64,
    pub fault: Option<Fault>,
    /// What a failed bench task left it in (ICA-196), as `sim:bench,fault=` has it.
    rung: EcuState,
    session: Session,
    unlocked: bool,
    seed: Option<[u8; 4]>,
    seeds: u32,
    wrong_keys: u32,
    locked_until: Option<Duration>,
    transfer: Option<Transfer>,
    /// Bytes erased and not written since.
    blank: Vec<bool>,
    incomplete: bool,
    boot_mode: bool,
    powered: bool,
    linked: bool,
    mute: bool,
    silent_until: Duration,
    active_until: Duration,
    blocks_written: usize,
    blocks_read: usize,
}

impl ProgEcu {
    /// An ECU holding `image`. `checksums` say when the image is sound (checksum.rs's descriptions).
    pub fn new(image: Vec<u8>, layout: Layout, checksums: Vec<Spec>) -> Result<ProgEcu, String> {
        layout.check(image.len())?;
        for s in &checksums {
            if s.ranges.iter().any(|r| *r.end() >= image.len())
                || s.store + s.algorithm.width() > image.len()
            {
                return Err(format!("checksum {}: past the image's end", s.name));
            }
        }
        let mut e = ProgEcu {
            blank: vec![false; image.len()],
            image,
            layout,
            checksums,
            key: Box::new(InventedKey),
            grant: Grant::default(),
            repeat: Repeat::default(),
            extended_first: true,
            max_block: 0x102,
            times: SessionTimes::DEFAULT,
            s3: Duration::from_secs(5),
            reset_time: Duration::from_millis(500),
            lockout: Duration::from_secs(10),
            erase_per_sector: Duration::from_millis(20),
            block_time: Duration::ZERO,
            supply: 13.5,
            fault: None,
            rung: EcuState::new(crate::simecu::Fault::None),
            session: Session::Default,
            unlocked: false,
            seed: None,
            seeds: 0,
            wrong_keys: 0,
            locked_until: None,
            transfer: None,
            incomplete: false,
            boot_mode: false,
            powered: true,
            linked: true,
            mute: false,
            silent_until: Duration::ZERO,
            active_until: Duration::ZERO,
            blocks_written: 0,
            blocks_read: 0,
        };
        e.start_up();
        Ok(e)
    }

    /// An ECU holding my own image: exactly the file and the checksum description (`icarus_core::checksum`'s TOML) named,
    /// nothing looked for. The files are read, never written, and stay outside the repository.
    pub fn load(image: &Path, checksums: &Path, layout: Layout) -> Result<ProgEcu, String> {
        let read = |p: &Path| -> Result<Vec<u8>, String> {
            let m = std::fs::metadata(p).map_err(|e| format!("{}: {e}", p.display()))?;
            if !m.is_file() || m.len() > MAX_IMAGE {
                return Err(format!(
                    "{}: not a regular file of at most 16 MiB",
                    p.display()
                ));
            }
            std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))
        };
        let bytes = read(image)?;
        let text = String::from_utf8(read(checksums)?)
            .map_err(|_| format!("{}: not text", checksums.display()))?;
        let specs = checksum::parse(&text, bytes.len())?;
        if specs.is_empty() {
            return Err(format!("{}: describes no checksum", checksums.display()));
        }
        ProgEcu::new(bytes, layout, specs)
    }

    /// The same ECU with another seed and key.
    pub fn with_key(mut self, key: Box<dyn KeyAlgorithm>) -> ProgEcu {
        self.key = key;
        self
    }

    pub fn session(&self) -> Session {
        self.session
    }
    pub fn unlocked(&self) -> bool {
        self.unlocked
    }
    pub fn in_boot_mode(&self) -> bool {
        self.boot_mode
    }
    /// "Programming incomplete": set by an erase, cleared by a passing check-memory alone.
    pub fn incomplete(&self) -> bool {
        self.incomplete
    }
    /// Data blocks written so far.
    pub fn blocks_written(&self) -> usize {
        self.blocks_written
    }

    /// Blocks read out so far.
    pub fn blocks_read(&self) -> usize {
        self.blocks_read
    }
    pub fn transferring(&self) -> bool {
        self.transfer.is_some()
    }

    /// The rpm the simulated engine cuts fuel at: the limiter in its own calibration. None when no program runs.
    pub fn cut_rpm(&self) -> Option<u16> {
        let at = self.layout.limiter;
        (self.powered && !self.boot_mode && self.rung.condition == Condition::Running)
            .then(|| u16::from_be_bytes([self.image[at], self.image[at + 1]]))
    }

    /// The engine's speed with the pedal asking for `wanted` rpm: never over the limiter, 0 with no program running.
    pub fn engine_rpm(&self, wanted: u16) -> u16 {
        self.cut_rpm().map_or(0, |cut| wanted.min(cut))
    }

    /// Power back on, or cycled: the program starts over from what is in the memory.
    pub fn power_on(&mut self) {
        self.powered = true;
        self.linked = true;
        self.mute = false;
        self.silent_until = Duration::ZERO;
        self.start_up();
    }

    /// The cable back in, after `Fault::LinkDropAfterBlock`.
    pub fn link_up(&mut self) {
        self.linked = true;
    }

    /// Leaves it as a failed bench task does (ICA-196).
    pub fn bench_fault(&mut self, f: crate::simecu::Fault) {
        self.rung = EcuState::new(f);
    }

    /// What an outside tool, or I, do to it on the bench (`EcuState::act`).
    pub fn act(&mut self, act: Act) -> Result<(), String> {
        self.rung.act(act)
    }

    fn sound(&self) -> bool {
        self.checksums
            .iter()
            .all(|s| checksum::stored(s, &self.image) == checksum::compute(s, &self.image))
    }

    fn start_up(&mut self) {
        self.drop_session();
        self.boot_mode = self.incomplete || !self.sound();
    }

    fn drop_session(&mut self) {
        self.session = Session::Default;
        self.lock_again();
    }

    fn lock_again(&mut self) {
        self.unlocked = false;
        self.seed = None;
        self.transfer = None;
    }

    /// Takes the armed fault when `is` says it is this one.
    fn fires(&mut self, is: impl Fn(Fault) -> bool) -> bool {
        let hit = self.fault.is_some_and(is);
        if hit {
            self.fault = None;
        }
        hit
    }

    /// Why a request is refused before what it asks is looked at, in ISO 14229-1's order: the service (11), the session
    /// (7F), the lock (33), the shortest length (13), the sub-function (12).
    fn refusal(&self, req: &[u8]) -> Option<u8> {
        let Some(s) = SERVICES
            .iter()
            .find(|s| s.sid == req[0] && (!self.boot_mode || BOOT_SERVICES.contains(&s.sid)))
        else {
            return Some(0x11);
        };
        if !s.sessions.contains(&self.session) {
            Some(0x7F)
        } else if s.unlock && !self.unlocked {
            Some(0x33)
        } else if req.len() < s.min_len {
            Some(0x13)
        } else if !s.subs.is_empty() && !s.subs.contains(&(req[1] & 0x7F)) {
            Some(0x12)
        } else {
            None
        }
    }

    /// The answer to `req` at virtual time `now`; None: silence.
    pub fn handle(&mut self, now: Duration, req: &[u8]) -> Option<Reply> {
        if !self.powered || !self.linked || self.mute || now < self.silent_until {
            return None;
        }
        let &sid = req.first()?;
        match self.rung.condition {
            Condition::Silent => return None,
            Condition::ProgrammingOnly if sid != 0x3E => return None,
            _ => {}
        }
        if self.session != Session::Default && now > self.active_until + self.s3 {
            self.drop_session();
        }
        let outcome = match self.refusal(req) {
            Some(code) => Err(code),
            None => self.serve(now, req),
        };
        let reply = match outcome {
            Ok(r) => r?,
            Err(code) => Reply::refuse(sid, code),
        };
        self.active_until = now + reply.busy;
        // "suppress positive response", unless a "response pending" has gone out first
        let suppressed = matches!(sid, 0x10 | 0x11 | 0x27 | 0x31 | 0x3E)
            && req[1..].first().is_some_and(|b| b & 0x80 != 0)
            && reply.busy.is_zero()
            && reply.data.first() != Some(&0x7F);
        (!suppressed).then_some(reply)
    }

    fn serve(&mut self, now: Duration, req: &[u8]) -> Outcome {
        let exactly = |n: usize| if req.len() == n { Ok(()) } else { Err(0x13) };
        match req[0] {
            0x10 => {
                exactly(2)?;
                self.change_session(req[1] & 0x7F)
            }
            0x11 => {
                exactly(2)?;
                self.start_up();
                self.silent_until = now + self.reset_time;
                Ok(Some(Reply::now(vec![0x51, 1])))
            }
            0x22 => self.identity(&req[1..]),
            0x23 => {
                let r = self.readable(&req[1..])?;
                if r.len() + 1 > self.max_block {
                    return Err(0x14);
                }
                Ok(self
                    .read_block(r)
                    .map(|d| Reply::now([vec![0x63], d].concat())))
            }
            0x27 => self.security(now, req),
            0x31 => match u16::from_be_bytes([req[2], req[3]]) {
                ERASE => self.erase(&req[4..]),
                CHECK_MEMORY => {
                    exactly(8)?;
                    self.check_memory(u32::from_be_bytes([req[4], req[5], req[6], req[7]]))
                }
                _ => Err(0x31),
            },
            0x34 | 0x35 => self.start_transfer(req),
            0x36 => self.block(req),
            0x37 => {
                exactly(1)?;
                match self.transfer.take_if(|t| t.done == t.range.len()) {
                    Some(_) => Ok(Some(Reply::now(vec![0x77]))),
                    None => Err(0x24),
                }
            }
            0x3E => {
                exactly(2)?;
                Ok(Some(Reply::now(vec![0x7E, 0])))
            }
            _ => Err(0x11),
        }
    }

    fn change_session(&mut self, sub: u8) -> Outcome {
        let to = match sub {
            1 => Session::Default,
            2 => Session::Programming,
            _ => Session::Extended,
        };
        if to == Session::Programming && self.extended_first && self.session == Session::Default {
            return Err(0x7E);
        }
        self.session = to;
        self.lock_again();
        let mut a = vec![0x50, sub];
        a.extend(self.times.record());
        Ok(Some(Reply::now(a)))
    }

    fn security(&mut self, now: Duration, req: &[u8]) -> Outcome {
        let ask = req[1] & 0x7F == 1;
        if req.len() != if ask { 2 } else { 6 } {
            return Err(0x13);
        }
        if let Some(until) = self.locked_until {
            if now < until {
                return Err(0x37);
            }
            (self.locked_until, self.wrong_keys) = (None, 0);
        }
        if ask {
            let seed = if self.unlocked {
                [0; 4]
            } else {
                // a seed asked for again before its key is the same one
                *self.seed.get_or_insert_with(|| {
                    self.seeds += 1;
                    self.key.seed(self.seeds)
                })
            };
            return Ok(Some(Reply::now([&[0x67, 1][..], &seed].concat())));
        }
        // a key counts once: right or wrong, the next one needs a new seed
        let seed = self.seed.take().ok_or(0x24)?;
        if req[2..] == self.key.key(seed) {
            (self.unlocked, self.wrong_keys) = (true, 0);
            return Ok(Some(Reply::now(vec![0x67, 2])));
        }
        self.wrong_keys += 1;
        if self.wrong_keys >= KEY_TRIES {
            self.locked_until = Some(now + self.lockout);
            return Err(0x36);
        }
        Err(0x35)
    }

    fn identity(&mut self, dids: &[u8]) -> Outcome {
        if !dids.len().is_multiple_of(2) {
            return Err(0x13);
        }
        let l = &self.layout;
        let kept = |at: usize, n: usize| self.image[at..at + n].to_vec();
        let mut fields = Vec::new();
        for did in dids.chunks(2) {
            let data = match did {
                [0xF1, 0x87] => kept(l.part, 16),
                [0xF1, 0x88 | 0xA0] => kept(l.cal_id, 16),
                [0xF1, 0x90] => kept(l.vin, 17),
                [0xF1, 0xA1] => crc32(&self.image[l.cal.clone()]).to_be_bytes().to_vec(),
                [0xF1, 0xA2] => SUB_CAL_ID.to_vec(),
                [0xF1, 0xA3] => SUB_CVN.to_vec(),
                [0xF1, 0xA4] => MCU.to_vec(),
                _ => return Err(0x31),
            };
            fields.push((did[1], data));
        }
        // the part number and the calibration ID are what can be wrong: a read of the VIN alone leaves the fault armed
        let part_or_cal = |id: u8| matches!(id, 0x87 | 0x88 | 0xA0);
        let other = self.rung.condition == Condition::WrongIdentity;
        let wrong =
            fields.iter().any(|f| part_or_cal(f.0)) && self.fires(|f| f == Fault::WrongIdentity);
        for (id, data) in &mut fields {
            if part_or_cal(*id) && (wrong || (other && *id != 0x87)) {
                *data = WRONG_ID.to_vec();
            }
        }
        let mut a = vec![0x62];
        for (id, data) in fields {
            a.extend([0xF1, id]);
            a.extend(data);
        }
        Ok(Some(Reply::now(a)))
    }

    /// The range an address-and-length format byte and what follows it name. Its order: the format (31), the length of the
    /// message (13), more than the ECU has in all (70), past its end or empty (31). Nothing is allocated for any of it.
    fn range(&self, r: &[u8]) -> Result<Range<usize>, u8> {
        let &format = r.first().ok_or(0x13)?;
        let (n_len, n_addr) = (usize::from(format >> 4), usize::from(format & 0x0F));
        if !(1..=4).contains(&n_len) || !(1..=4).contains(&n_addr) {
            return Err(0x31);
        }
        if r.len() != 1 + n_addr + n_len {
            return Err(0x13);
        }
        let number = |b: &[u8]| b.iter().fold(0u64, |v, b| v << 8 | u64::from(*b));
        let (addr, len) = (number(&r[1..1 + n_addr]), number(&r[1 + n_addr..]));
        let size = self.image.len() as u64;
        if len > size {
            return Err(0x70);
        }
        if len == 0 || addr + len > size {
            return Err(0x31);
        }
        Ok(addr as usize..(addr + len) as usize)
    }

    fn readable(&self, r: &[u8]) -> Result<Range<usize>, u8> {
        let r = self
            .range(r)
            .map_err(|c| if c == 0x70 { 0x31 } else { c })?;
        let whole = self.grant != Grant::Calibration;
        if whole || within(&r, &self.layout.cal) {
            Ok(r)
        } else {
            Err(0x31)
        }
    }

    fn writable(&self, r: &[u8]) -> Result<Range<usize>, u8> {
        let r = self.range(r)?;
        let restore = matches!(self.grant, Grant::WholeRestore(_));
        if within(&r, &self.layout.cal) || (restore && within(&r, &self.layout.protected)) {
            Ok(r)
        } else {
            Err(0x31)
        }
    }

    fn erase(&mut self, r: &[u8]) -> Outcome {
        let r = self
            .writable(r)
            .map_err(|c| if c == 0x70 { 0x31 } else { c })?;
        let sector = self.layout.sector;
        if r.start % sector != 0 || r.end % sector != 0 {
            return Err(0x31);
        }
        if self.transfer.is_some() {
            return Err(0x22);
        }
        if self.supply < SUPPLY_FLOOR {
            return Err(0x93);
        }
        self.incomplete = true;
        let cut = self.fires(|f| f == Fault::PowerLostMidErase);
        let end = if cut { r.start + r.len() / 2 } else { r.end };
        self.image[r.start..end].fill(0xFF);
        self.blank[r.start..end].fill(true);
        if cut {
            self.powered = false;
            return Ok(None);
        }
        if self.fires(|f| f == Fault::SilentAfterErase) {
            self.mute = true;
            return Ok(None);
        }
        let done = vec![0x71, 1, (ERASE >> 8) as u8, ERASE as u8, 0];
        if self.fires(|f| f == Fault::EndlessPending) {
            self.mute = true;
            return Ok(Some(Reply::after(vec![], Duration::from_secs(1_000_000))));
        }
        let busy = self.erase_per_sector * (r.len() / sector) as u32;
        Ok(Some(Reply::after(done, busy)))
    }

    /// Passes when every erased byte was written again and the calibration area's CRC-32 is the one given. It says nothing
    /// of the image's own checksum: that is what the next start-up looks at.
    fn check_memory(&mut self, want: u32) -> Outcome {
        if self.transfer.is_some() {
            return Err(0x22);
        }
        let have = crc32(&self.image[self.layout.cal.clone()]);
        let pass = have == want && !self.blank.contains(&true);
        if pass {
            self.incomplete = false;
        }
        let mut a = vec![0x71, 1, (CHECK_MEMORY >> 8) as u8, CHECK_MEMORY as u8];
        a.push(u8::from(!pass));
        a.extend(have.to_be_bytes());
        Ok(Some(Reply::now(a)))
    }

    fn start_transfer(&mut self, req: &[u8]) -> Outcome {
        let up = req[0] == 0x35;
        // no compression, no encryption
        if req[1] != 0 {
            return Err(0x31);
        }
        let range = if up {
            self.readable(&req[2..])
        } else {
            self.writable(&req[2..])
        }?;
        if self.transfer.is_some() {
            return Err(0x22);
        }
        self.transfer = Some(Transfer {
            up,
            range,
            done: 0,
            next: 1,
            last: None,
        });
        let max = self.max_block as u16;
        Ok(Some(Reply::now(vec![
            req[0] + 0x40,
            0x20,
            (max >> 8) as u8,
            max as u8,
        ])))
    }

    fn block(&mut self, req: &[u8]) -> Outcome {
        let t = self.transfer.as_ref().ok_or(0x24)?;
        let (up, counter) = (t.up, req[1]);
        if req.len() > self.max_block || (up && req.len() != 2) || (!up && req.len() == 2) {
            return Err(0x13);
        }
        if let Some((_, before)) = t.last.as_ref().filter(|(c, _)| *c == counter) {
            return match self.repeat {
                Repeat::AnswerAgain => {
                    Ok(Some(Reply::now([&[0x76, counter][..], before].concat())))
                }
                Repeat::Refuse => Err(0x73),
            };
        }
        let left = t.range.len() - t.done;
        if left == 0 {
            return Err(0x24);
        }
        if counter != t.next {
            return Err(0x73);
        }
        let at = t.range.start + t.done;
        let (busy, n, out) = if up {
            let n = left.min(self.max_block - 2);
            let Some(d) = self.read_block(at..at + n) else {
                return Ok(None);
            };
            (Duration::ZERO, n, d)
        } else {
            let data = &req[2..];
            if data.len() > left {
                return Err(0x31);
            }
            if !self.write_block(at, data)? {
                return Ok(None);
            }
            (self.block_time, data.len(), vec![])
        };
        let answer = [&[0x76, counter][..], &out].concat();
        if let Some(t) = self.transfer.as_mut() {
            t.done += n;
            // 01 to FF, then 00
            t.next = counter.wrapping_add(1);
            t.last = Some((counter, out));
        }
        let taken = self.blocks_written;
        if !up && self.fires(|f| f == Fault::LinkDropAfterBlock(taken - 1)) {
            self.linked = false;
            return Ok(None);
        }
        Ok(Some(Reply::after(answer, busy)))
    }

    /// Writes one block; false when power went in the middle of it.
    fn write_block(&mut self, at: usize, data: &[u8]) -> Result<bool, u8> {
        let n = self.blocks_written;
        let r = at..at + data.len();
        if self.fires(|f| f == Fault::VoltageDip(n)) {
            return Err(0x93);
        }
        if self.fires(|f| f == Fault::SupplySag(n)) {
            self.supply = 11.5;
        }
        if self.supply < SUPPLY_FLOOR {
            return Err(0x93);
        }
        if self.fires(|f| f == Fault::ProgrammingFailure(n))
            || self.blank[r.clone()].contains(&false)
        {
            return Err(0x72);
        }
        // a whole restore gives the protected area back unchanged, or not at all
        if let Grant::WholeRestore(Restore(kept)) = &self.grant {
            let p = &self.layout.protected;
            if within(&r, p) && kept.get(r.start - p.start..r.end - p.start) != Some(data) {
                return Err(0x72);
            }
        }
        let cut = self.fires(|f| f == Fault::PowerLostAtBlock(n));
        let landed = if cut { data.len() / 2 } else { data.len() };
        self.image[at..at + landed].copy_from_slice(&data[..landed]);
        self.blank[at..at + landed].fill(false);
        if cut {
            self.powered = false;
            return Ok(false);
        }
        if self.fires(|f| f == Fault::BitFlip(n)) {
            self.image[at] ^= 1;
        }
        self.blocks_written += 1;
        Ok(true)
    }

    /// One block read out; None when the read was cut off there.
    fn read_block(&mut self, r: Range<usize>) -> Option<Vec<u8>> {
        let n = self.blocks_read;
        self.blocks_read += 1;
        if self.fires(|f| f == Fault::ReadCutShort(n)) {
            self.bench_fault(crate::simecu::Fault::InterruptedRead);
            self.drop_session();
            return None;
        }
        let mut d = self.image[r].to_vec();
        if self.fires(|f| f == Fault::CorruptRead(n)) {
            d[0] ^= 1;
        }
        Some(d)
    }
}

/// A `ProgEcu` as a `simtime::TimedEcu`'s backend, shared with whoever drives a test.
pub struct Handle(pub Arc<Mutex<ProgEcu>>);

impl Backend for Handle {
    fn handle(&mut self, request: &[u8]) -> Reply {
        // `whole` takes every request
        Reply::refuse(request[0], 0x10)
    }
    fn whole(&mut self, now: Duration, request: &[u8]) -> Whole {
        match self.0.lock().unwrap().handle(now, request) {
            Some(r) => Whole::Answer(r),
            None => Whole::Silent,
        }
    }
}

#[cfg(test)]
mod tests;
