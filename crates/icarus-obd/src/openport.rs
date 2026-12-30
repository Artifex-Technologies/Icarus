//! The Tactrix OpenPort 2.0 (`0403:cc4d`), a J2534 cable, driven by Icarus itself: no Windows library and no libusb. Linux's
//! own `cdc_acm` driver makes it a serial port (`/dev/ttyACM0`), and the cable's command language goes over that port: short
//! text commands it answers with `ar...` lines, and binary packets for what it receives from the vehicle. `OpenPort` turns
//! that into the `PassThru` operations, so `PassThruLink` reaches OBD-II and each module through it as through any J2534
//! device (`--adapter openport`).
//!
//! The command words and the packet layout were learned by reading NikolaKozina's and Dale Schultz's j2534 library for Linux
//! and macOS (github.com/NikolaKozina/j2534, with thanks; credited in docs/REFERENCES.md). That library is
//! C over libusb; the code here is Icarus's own. It has not met a cable in hand yet: the tests use a stand-in that answers the
//! way that library expects the cable to.
//!
//! | Sent (each ends with CR LF) | The cable's answer | J2534 |
//! | --- | --- | --- |
//! | `ati` | `ari ... : <firmware version>` | PassThruReadVersion |
//! | `ata`, `atz` | `aro` | PassThruOpen, PassThruClose |
//! | `ato<protocol> <flags> <baud> 0` | `aro` | PassThruConnect (the channel is the protocol's number) |
//! | `atc<channel>` | `aro` | PassThruDisconnect |
//! | `att<channel> <size> <tx flags>`, then the message | `aro` | PassThruWriteMsgs |
//! | `atf<channel> <type> <tx flags> <size>`, then mask, pattern and flow control | `arf... <filter>` | PassThruStartMsgFilter |
//! | `atf<channel> <1 or 2> <tx flags> <size>`, then mask and pattern | `arf... <filter>` | PassThruStartMsgFilter, a pass or block filter (raw CAN, the K-line) |
//! | `atk<channel> <filter>` | `aro` | PassThruStopMsgFilter |
//! | `ats<channel> <parameter> <value>` | `aro` | PassThruIoctl SET_CONFIG |
//! | `atg<channel> <parameter>` | `arg... <parameter> <value>` | PassThruIoctl GET_CONFIG |
//! | `atr 16` | `arr 16 <millivolts>` | PassThruIoctl READ_VBATT (the OBD port's pin 16) |
//! | anything it refuses | `are <J2534 error number>` | |
//!
//! What the cable receives comes as packets: `a` `r`, the channel as a digit (`6` is ISO 15765), the length of the rest as a
//! byte, the packet's kind, then on CAN a four-byte timestamp, the four-byte CAN ID and the data (big-endian). Kind 0x00 is a
//! message, or on ISO 15765 and the K-line a piece of one that 0x40 (0x44 with extended addressing) ends; on the K-line a
//! piece is the bytes alone. The timestamp is the cable's own microsecond counter, 32 bits, kept in `PassThruMsg`
//! (`passthru::Unwrap` carries it past its wrap). Loopback of raw CAN (0x20) is delivered when loopback is on (ICA-132:
//! `config::LOOPBACK`); loopback of ISO 15765 (0x20, 0x60), "sent" (0x10) and "a long message is starting" (0x80, 0xA0) are not
//! answers and are passed over.
//!
//! ICA-132 and ICA-133 added what raw CAN needs. J2534-1's default is that a raw CAN or K-line channel with no pass filter
//! passes nothing (ISO 15765 channels receive through their flow-control filters), so `OpenPortCan` and the watch start
//! with a pass filter (mask 0, pattern 0). The filter, config and error words above, and the two OEM errors below, come from
//! J2534-1 and Tactrix's interface header (`j2534_tactrix.h`), as the can-opener project's copy of it shows (not read from
//! Tactrix's own distribution; the numbers are interface facts, written here fresh and unverified against a cable).
//!
//! **`ats`, `atg` and `atk` are guessed shapes** (the stand-in answers them; no source has been read for them and no cable
//! has met them). So the driver never sends them to a cable: `get_config`, `set_config` and `stop_filter` return an error
//! until the clone confirms the commands (ICA-95), and `PassThruLink::set_flow_control_rates` and the loopback setting
//! fail the same way. Only the tests switch them on, against the stand-in. Likewise the catch-all filter of raw CAN is two
//! pass filters, one with CAN_29BIT_ID in its flags and one without (J2534-1 wants the flag for a 29-bit ID); that 29-bit
//! filter is unverified until a cable has it too (ICA-95).
//!
//! **Raw CAN** (`OpenPortCan`, a `canlink::Frames`): normal mode, `ato5 2048 <baud> 0` (11- and 29-bit IDs), so Icarus's
//! own ISO-TP runs over it (`can_link`), the gateway's address byte (`set_ext`) and 29-bit IDs included, and the battery
//! is `atr 16`. **Bus watching** (`sniff`, an `OpenPortWatch`): the channel opened in the cable's sniff mode
//! (`ato5 268437504 <baud> 0`), in which it takes no part in the bus, so acknowledges nothing; the type can only read.
//! A cable that refuses the flag is not watched through, and normal mode is never the fallback.

use crate::bus::Frame;
use crate::canlink::Frames;
use crate::connect::Watch;
use crate::elm::ObdError;
use crate::passthru::{config, FilterKind, J2534Protocol, PassThru, PassThruMsg, Unwrap, Versions};
use crate::port::{FdPort, Port};
use icarus_core::moddata::capture::answer_ext;
use std::collections::VecDeque;
use std::path::Path;
use std::time::{Duration, Instant};

/// Its USB IDs and name.
pub const VENDOR: u16 = 0x0403;
pub const PRODUCT: u16 = 0xcc4d;
pub const NAME: &str = "Tactrix OpenPort 2.0";

/// How long the cable has to answer a command.
const ANSWER: Duration = Duration::from_secs(2);
/// J2534-1's TxFlags and connect flags.
const ISO15765_FRAME_PAD: u32 = 0x40;
const CAN_29BIT_ID: u32 = 0x100;
const CAN_ID_BOTH: u32 = 0x800;
/// J2534-1's ISO15765_ADDR_TYPE: the address byte follows the ID.
const ISO15765_ADDR_TYPE: u32 = 0x80;
/// The connect flag that puts the cable in sniff mode on raw CAN: it listens, takes no part in the bus (acknowledges
/// nothing), and cannot send.
const SNIFF: u32 = 0x1000_0000;
/// J2534-1's filter types.
const PASS_FILTER: u32 = 1;
const BLOCK_FILTER: u32 = 2;
const FLOW_CONTROL_FILTER: u32 = 3;
/// The OBD port's battery pin, which READ_VBATT measures.
const BATTERY_PIN: u32 = 16;
/// The longest ISO 15765 message.
const LONGEST: usize = 4095;
/// Messages kept for `read` at most (a raw CAN channel nobody reads would otherwise grow without end).
const INBOX: usize = 4096;

/// The channel number the cable uses for a protocol: J2534's own protocol ID.
fn number(p: J2534Protocol) -> u32 {
    match p {
        J2534Protocol::Iso9141 => 3,
        J2534Protocol::Iso14230 => 4,
        J2534Protocol::Can => 5,
        J2534Protocol::Iso15765 => 6,
    }
}

/// The channels J2534-1 says pass nothing until a pass filter is set: raw CAN, ISO 9141 and ISO 14230 (ISO 15765's receive
/// through their flow-control filters).
fn needs_pass_filter(channel: u32) -> bool {
    matches!(channel, 3..=5)
}

fn is_can(channel: u32) -> bool {
    channel == 5 || channel == 6
}

/// The TxFlags for a message or filter on `channel` to or from `id`: ISO 15765 frames padded to eight bytes (as OBD-II
/// modules expect), and 29-bit IDs said as such.
fn tx_flags(channel: u32, id: u32) -> u32 {
    let pad = if channel == 6 { ISO15765_FRAME_PAD } else { 0 };
    let long = if is_can(channel) && id > 0x7FF {
        CAN_29BIT_ID
    } else {
        0
    };
    pad | long
}

/// J2534-1's error numbers, as `are` gives them.
fn error_name(n: u32) -> &'static str {
    match n {
        0x01 => "not supported",
        0x02 => "invalid channel ID",
        0x03 => "invalid protocol ID",
        0x04 => "null parameter",
        0x05 => "invalid ioctl value",
        0x06 => "invalid flags",
        0x07 => "failed",
        0x08 => "device not connected",
        0x09 => "timeout",
        0x0A => "invalid message",
        0x0B => "invalid time interval",
        0x0C => "exceeded limit",
        0x0D => "invalid message ID",
        0x0E => "device in use",
        0x0F => "invalid ioctl ID",
        0x10 => "buffer empty",
        0x11 => "buffer full",
        0x12 => "buffer overflow",
        0x13 => "pin invalid",
        0x14 => "channel in use",
        0x15 => "message protocol ID",
        0x16 => "invalid filter ID",
        0x17 => "no flow control",
        0x18 => "not unique",
        0x19 => "invalid baud rate",
        0x1A => "invalid device ID",
        // Tactrix's own, past J2534-1's list: the numbers as the can-opener project's copy of their interface header has
        // them (not read from Tactrix's own distribution, and not met on a cable)
        0x77 => "battery voltage too high (Tactrix)",
        0x78 => "battery voltage too low (Tactrix)",
        _ => "an error J2534 does not name",
    }
}

fn refusal(what: &str, line: &str) -> ObdError {
    let n = line
        .trim_start_matches("are")
        .split_whitespace()
        .next()
        .and_then(|w| w.parse::<u32>().ok());
    ObdError::Adapter(match n {
        Some(n) => format!(
            "the {NAME} refused {what}: J2534 error {n}, {}",
            error_name(n)
        ),
        None => format!("the {NAME} refused {what}: {line}"),
    })
}

/// The version in `ati`'s answer: the word after its last colon ("ari main code version : 1.17.4877"), or the first word.
fn firmware(line: &str) -> String {
    let rest = line.strip_prefix("ari").unwrap_or(line);
    rest.rsplit(':')
        .next()
        .and_then(|t| t.split_whitespace().next())
        .unwrap_or_default()
        .to_string()
}

/// One thing the cable sent.
#[derive(Debug, PartialEq, Eq)]
enum Piece {
    /// A text answer (`aro`, `ari ...`, `arf...`, `arr ...`, `are ...`), without its line end.
    Text(String),
    /// A packet: its channel, its kind and what follows the kind.
    Packet {
        channel: u8,
        kind: u8,
        body: Vec<u8>,
    },
}

/// The next whole piece at the front of `buf`, taken out of it; None until one has come in full. Bytes before an `ar` (left
/// over from before Icarus opened the port) are dropped.
fn next_piece(buf: &mut Vec<u8>) -> Option<Piece> {
    loop {
        match buf.windows(2).position(|w| w == b"ar") {
            Some(0) => {}
            Some(i) => {
                buf.drain(..i);
            }
            None => {
                // a last `a` stays: its `r` may be on the way
                let keep = usize::from(buf.last() == Some(&b'a'));
                buf.drain(..buf.len() - keep);
                return None;
            }
        }
        let &c = buf.get(2)?;
        if c.is_ascii_digit() {
            let &len = buf.get(3)?;
            let total = 4 + len as usize;
            if buf.len() < total {
                return None;
            }
            let p: Vec<u8> = buf.drain(..total).collect();
            if len == 0 {
                continue;
            }
            return Some(Piece::Packet {
                channel: c - b'0',
                kind: p[4],
                body: p[5..].to_vec(),
            });
        }
        match buf.windows(2).position(|w| w == b"\r\n") {
            Some(end) => {
                let line: Vec<u8> = buf.drain(..end + 2).collect();
                return Some(Piece::Text(
                    String::from_utf8_lossy(&line[..end]).trim().to_string(),
                ));
            }
            // a line that never ends: noise that happened to start with "ar"; look past it
            None if buf.len() > 256 => {
                buf.drain(..2);
            }
            None => return None,
        }
    }
}

/// An OpenPort 2.0 behind a byte stream: its serial port (`open_tty`), or a stand-in in tests.
pub struct OpenPort<P: Port> {
    port: P,
    buf: Vec<u8>,
    firmware: String,
    /// Open channels, by the cable's numbers.
    open: Vec<u32>,
    /// Messages received and not read yet, with their channel.
    inbox: VecDeque<(u32, PassThruMsg)>,
    /// ISO 15765 and K-line messages still coming in, by channel.
    partial: Vec<(u32, Vec<u8>)>,
    /// Channels whose loopback is on (`config::LOOPBACK`).
    loopback: Vec<u32>,
    /// Messages dropped because `INBOX` was full, not yet reported (`take_dropped`).
    dropped: u64,
    /// The unchecked commands (`ats`, `atg`, `atk`) may be sent: only the tests' stand-in, never a cable.
    unchecked: bool,
    closed: bool,
}

/// Opens the cable on its serial port (`/dev/ttyACM0`). The speed is the USB link's, so any will do.
pub fn open_tty(path: &str) -> Result<OpenPort<FdPort>, ObdError> {
    OpenPort::open(crate::port::open_serial(path, 115_200).map_err(ObdError::Io)?)
}

/// The serial port of the first OpenPort 2.0 plugged in, from `root` (`/sys/bus/usb/devices`).
pub fn find(root: &Path) -> Result<String, String> {
    let found = crate::devices::scan(root);
    let cable = found
        .iter()
        .find(|f| f.vendor == VENDOR && f.product == PRODUCT)
        .ok_or("no Tactrix OpenPort 2.0 is plugged in (icarus devices lists what is)")?;
    cable
        .ports
        .first()
        .map(|p| format!("/dev/{p}"))
        .ok_or_else(|| {
            "the OpenPort 2.0 is plugged in but has no serial port: Linux's cdc_acm driver did not take it".into()
        })
}

impl<P: Port> OpenPort<P> {
    /// Wakes the cable and opens it (PassThruOpen): its firmware version (`ati`), then `ata`. Anything it had kept from
    /// before is dropped.
    pub fn open(port: P) -> Result<Self, ObdError> {
        let mut op = OpenPort {
            port,
            buf: Vec::new(),
            firmware: String::new(),
            open: Vec::new(),
            inbox: VecDeque::new(),
            partial: Vec::new(),
            loopback: Vec::new(),
            dropped: 0,
            unchecked: false,
            closed: false,
        };
        op.send(b"\r\n\r\nati\r\n")?;
        let info = op.answer("ari", "ati")?;
        op.firmware = firmware(&info);
        op.command("ata")?;
        op.inbox.clear();
        op.partial.clear();
        Ok(op)
    }

    /// Closes it (PassThruClose, `atz`): its channels and filters end. Dropping it does the same without waiting.
    pub fn close(mut self) -> Result<(), ObdError> {
        self.closed = true;
        self.command("atz")
    }

    fn send(&mut self, data: &[u8]) -> Result<(), ObdError> {
        self.port.send(data).map_err(ObdError::Io)
    }

    /// Sends a command and waits for its `aro`.
    fn command(&mut self, cmd: &str) -> Result<(), ObdError> {
        self.send(format!("{cmd}\r\n").as_bytes())?;
        self.answer("aro", cmd).map(|_| ())
    }

    /// More bytes from the cable, waiting up to `timeout`.
    fn fill(&mut self, timeout: Duration) -> Result<(), ObdError> {
        let mut b = [0u8; 1024];
        let n = self.port.recv(&mut b, timeout).map_err(ObdError::Io)?;
        self.buf.extend_from_slice(&b[..n]);
        Ok(())
    }

    /// The answer to `cmd`: the next text line that starts with `want` (`are` is a refusal). Messages that come meanwhile are
    /// kept for `read`; other lines (a late `aro`) are passed over.
    fn answer(&mut self, want: &str, cmd: &str) -> Result<String, ObdError> {
        let deadline = Instant::now() + ANSWER;
        loop {
            while let Some(p) = next_piece(&mut self.buf) {
                match p {
                    Piece::Packet {
                        channel,
                        kind,
                        body,
                    } => self.take(channel.into(), kind, &body),
                    Piece::Text(t) if t.starts_with("are") => return Err(refusal(cmd, &t)),
                    Piece::Text(t) if t.starts_with(want) => return Ok(t),
                    Piece::Text(_) => {}
                }
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(ObdError::Io(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    format!("the {NAME} did not answer {cmd} in time (is it plugged in, and is this its port?)"),
                )));
            }
            self.fill(left)?;
        }
    }

    /// The filter ID in an `arf` answer to `cmd`.
    fn filter_id(&mut self, cmd: &str) -> Result<u32, ObdError> {
        let a = self.answer("arf", cmd)?;
        a.split_whitespace()
            .nth(1)
            .and_then(|w| w.parse().ok())
            .ok_or_else(|| ObdError::Garbled(format!("{cmd}: {a}")))
    }

    /// `ato<channel> <flags> <baud> 0`, and the channel is open.
    fn open_channel(&mut self, ch: u32, flags: u32, baud: u32) -> Result<u32, ObdError> {
        self.command(&format!("ato{ch} {flags} {baud} 0"))?;
        if !self.open.contains(&ch) {
            self.open.push(ch);
        }
        Ok(ch)
    }

    fn check(&self, channel: u32) -> Result<(), ObdError> {
        if self.open.contains(&channel) {
            Ok(())
        } else {
            Err(ObdError::Adapter(format!(
                "channel {channel} of the {NAME} is not open"
            )))
        }
    }

    /// The unchecked command `what` is refused (never sent to a cable) until the clone has confirmed it (ICA-95).
    fn guarded(&self, what: &str) -> Result<(), ObdError> {
        if self.unchecked {
            Ok(())
        } else {
            Err(ObdError::Adapter(format!(
                "{what} is not done through the {NAME} yet: its command is a guess no cable has confirmed (ICA-95)"
            )))
        }
    }

    /// A pass or block filter on raw CAN or the K-line with `flags` as given.
    fn filter_with(
        &mut self,
        channel: u32,
        kind: FilterKind,
        flags: u32,
        mask: u32,
        pattern: u32,
    ) -> Result<u32, ObdError> {
        let t = match kind {
            FilterKind::Pass => PASS_FILTER,
            FilterKind::Block => BLOCK_FILTER,
        };
        let cmd = format!("atf{channel} {t} {flags} 4");
        let mut out = format!("{cmd}\r\n").into_bytes();
        out.extend_from_slice(&mask.to_be_bytes());
        out.extend_from_slice(&pattern.to_be_bytes());
        self.send(&out)?;
        self.filter_id(&cmd)
    }

    /// Everything passes on a raw CAN channel: a pass filter with mask 0 and pattern 0 for 11-bit IDs and a second with
    /// CAN_29BIT_ID in its flags for 29-bit ones (J2534-1 matches a 29-bit frame only against a filter that says so). The
    /// 29-bit one is unverified against a cable (ICA-95).
    fn pass_everything(&mut self, channel: u32) -> Result<(), ObdError> {
        self.check(channel)?;
        self.filter_with(channel, FilterKind::Pass, 0, 0, 0)?;
        self.filter_with(channel, FilterKind::Pass, CAN_29BIT_ID, 0, 0)?;
        Ok(())
    }

    /// A packet from the cable: a message, a piece of one, or an indication.
    fn take(&mut self, channel: u32, kind: u8, body: &[u8]) {
        // on CAN the four-byte timestamp comes first; a K-line piece is the bytes alone
        let (ts, bytes) = match body {
            [a, b, c, d, rest @ ..] if is_can(channel) => {
                (Some(u32::from_be_bytes([*a, *b, *c, *d])), rest)
            }
            _ if is_can(channel) => (None, &[][..]),
            _ => (None, body),
        };
        match kind {
            0x00 if channel == 5 => self.deliver(channel, bytes.to_vec(), ts, false),
            0x20 if channel == 5 && self.loopback.contains(&channel) => {
                self.deliver(channel, bytes.to_vec(), ts, true)
            }
            0x00 => {
                let p = self.piece(channel);
                if p.len() + bytes.len() <= LONGEST + 4 {
                    p.extend_from_slice(bytes);
                }
            }
            0x40 | 0x44 => {
                let mut m = self.take_piece(channel);
                if is_can(channel) {
                    m.extend_from_slice(bytes);
                }
                self.deliver(channel, m, ts, false);
            }
            _ => {}
        }
    }

    /// A note of the messages dropped since this was last asked because the inbox was full (nothing read them in time), or
    /// none.
    fn take_dropped(&mut self) -> Vec<String> {
        match std::mem::take(&mut self.dropped) {
            0 => Vec::new(),
            n => vec![format!(
                "the {NAME} sent frames faster than they were read: {n} were dropped unread (the oldest first)"
            )],
        }
    }

    fn piece(&mut self, channel: u32) -> &mut Vec<u8> {
        let i = match self.partial.iter().position(|(c, _)| *c == channel) {
            Some(i) => i,
            None => {
                self.partial.push((channel, Vec::new()));
                self.partial.len() - 1
            }
        };
        &mut self.partial[i].1
    }

    fn take_piece(&mut self, channel: u32) -> Vec<u8> {
        match self.partial.iter().position(|(c, _)| *c == channel) {
            Some(i) => self.partial.swap_remove(i).1,
            None => Vec::new(),
        }
    }

    /// A whole message: on CAN its ID and data, on the K-line its bytes.
    fn deliver(&mut self, channel: u32, bytes: Vec<u8>, timestamp: Option<u32>, loopback: bool) {
        if !self.open.contains(&channel) {
            return;
        }
        let msg = if is_can(channel) {
            if bytes.len() < 4 {
                return;
            }
            PassThruMsg {
                timestamp,
                loopback,
                ..PassThruMsg::new(
                    u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) & 0x1FFF_FFFF,
                    bytes[4..].to_vec(),
                )
            }
        } else {
            PassThruMsg::new(0, bytes)
        };
        if self.inbox.len() >= INBOX {
            self.inbox.pop_front();
            self.dropped += 1;
        }
        self.inbox.push_back((channel, msg));
    }
}

impl<P: Port> Drop for OpenPort<P> {
    fn drop(&mut self) {
        if !self.closed {
            let _ = self.port.send(b"atz\r\n");
        }
    }
}

impl<P: Port> PassThru for OpenPort<P> {
    fn version(&mut self) -> Result<Versions, ObdError> {
        Ok(Versions {
            device: NAME.into(),
            firmware: self.firmware.clone(),
            api: "04.04".into(),
        })
    }

    fn connect(&mut self, protocol: J2534Protocol, baud: u32) -> Result<u32, ObdError> {
        self.connect_ext(protocol, baud, false)
    }

    fn connect_ext(
        &mut self,
        protocol: J2534Protocol,
        baud: u32,
        id29: bool,
    ) -> Result<u32, ObdError> {
        // raw CAN sees 11- and 29-bit frames alike; ISO 15765 is 11-bit unless said (ICA-132); the K-line needs no flags
        let flags = match (protocol, id29) {
            (J2534Protocol::Iso15765, true) => CAN_29BIT_ID,
            (J2534Protocol::Can, true) => CAN_29BIT_ID,
            (J2534Protocol::Can, false) => CAN_ID_BOTH,
            (_, true) => {
                return Err(ObdError::Adapter(
                    "29-bit IDs are CAN's: not on the K-line".into(),
                ))
            }
            _ => 0,
        };
        self.open_channel(number(protocol), flags, baud)
    }

    fn disconnect(&mut self, channel: u32) -> Result<(), ObdError> {
        self.check(channel)?;
        self.command(&format!("atc{channel}"))?;
        self.open.retain(|c| *c != channel);
        self.inbox.retain(|(c, _)| *c != channel);
        self.loopback.retain(|c| *c != channel);
        self.take_piece(channel);
        Ok(())
    }

    fn flow_control(&mut self, channel: u32, tx: u32, rx: u32) -> Result<u32, ObdError> {
        self.flow_control_ext(channel, tx, rx, None)
    }

    fn flow_control_ext(
        &mut self,
        channel: u32,
        tx: u32,
        rx: u32,
        ext: Option<u8>,
    ) -> Result<u32, ObdError> {
        self.check(channel)?;
        let x: Vec<u8> = ext.into_iter().collect();
        let flags =
            tx_flags(channel, tx.max(rx)) | if ext.is_some() { ISO15765_ADDR_TYPE } else { 0 };
        let cmd = format!("atf{channel} {FLOW_CONTROL_FILTER} {flags} {}", 4 + x.len());
        let mut out = format!("{cmd}\r\n").into_bytes();
        out.extend_from_slice(&[0xFF; 4]); // the mask: the whole ID
        out.extend_from_slice(&x.iter().map(|_| 0xFF).collect::<Vec<u8>>()); // and the whole address byte
        out.extend_from_slice(&rx.to_be_bytes()); // the pattern: answers from rx
        out.extend(answer_ext(tx, ext)); // (with the address byte answers begin with)
        out.extend_from_slice(&tx.to_be_bytes()); // flow control goes to tx
        out.extend_from_slice(&x);
        self.send(&out)?;
        self.filter_id(&cmd)
    }

    fn start_filter(
        &mut self,
        channel: u32,
        kind: FilterKind,
        mask: u32,
        pattern: u32,
    ) -> Result<u32, ObdError> {
        self.check(channel)?;
        if !needs_pass_filter(channel) {
            return Err(ObdError::Adapter(format!(
                "a pass or block filter is for raw CAN and the K-line; ISO 15765 channels take flow-control filters (channel {channel})"
            )));
        }
        // on CAN the ID's width as it goes out: a mask or pattern past 11 bits is a 29-bit filter
        let flags = tx_flags(channel, mask.max(pattern));
        self.filter_with(channel, kind, flags, mask, pattern)
    }

    fn stop_filter(&mut self, channel: u32, filter: u32) -> Result<(), ObdError> {
        self.check(channel)?;
        self.guarded("ending a filter (atk)")?;
        self.command(&format!("atk{channel} {filter}"))
    }

    fn get_config(&mut self, channel: u32, param: u32) -> Result<u32, ObdError> {
        self.check(channel)?;
        self.guarded("reading a configuration parameter (atg)")?;
        let cmd = format!("atg{channel} {param}");
        self.send(format!("{cmd}\r\n").as_bytes())?;
        let a = self.answer("arg", &cmd)?;
        let w: Vec<&str> = a.split_whitespace().collect();
        match (
            w.get(1).and_then(|p| p.parse::<u32>().ok()),
            w.get(2).and_then(|v| v.parse::<u32>().ok()),
        ) {
            (Some(p), Some(v)) if p == param => Ok(v),
            _ => Err(ObdError::Garbled(format!("{cmd}: {a}"))),
        }
    }

    fn set_config(&mut self, channel: u32, param: u32, value: u32) -> Result<(), ObdError> {
        self.check(channel)?;
        self.guarded("setting a configuration parameter (ats)")?;
        self.command(&format!("ats{channel} {param} {value}"))?;
        if param == config::LOOPBACK {
            self.loopback.retain(|c| *c != channel);
            if value != 0 {
                self.loopback.push(channel);
            }
        }
        Ok(())
    }

    fn write(
        &mut self,
        channel: u32,
        msg: &PassThruMsg,
        _timeout: Duration,
    ) -> Result<(), ObdError> {
        self.check(channel)?;
        if msg.data.is_empty() || msg.data.len() > LONGEST {
            return Err(ObdError::Adapter(format!(
                "a message of {} bytes is not one J2534 sends",
                msg.data.len()
            )));
        }
        let mut body = Vec::with_capacity(5 + msg.data.len());
        if is_can(channel) {
            body.extend_from_slice(&msg.id.to_be_bytes());
        }
        body.extend(msg.ext);
        body.extend_from_slice(&msg.data);
        let flags = tx_flags(channel, msg.id)
            | if msg.ext.is_some() {
                ISO15765_ADDR_TYPE
            } else {
                0
            };
        let cmd = format!("att{channel} {} {flags}", body.len());
        let mut out = format!("{cmd}\r\n").into_bytes();
        out.extend_from_slice(&body);
        self.send(&out)?;
        self.answer("aro", &cmd).map(|_| ())
    }

    fn read(&mut self, channel: u32, timeout: Duration) -> Result<Option<PassThruMsg>, ObdError> {
        self.check(channel)?;
        let deadline = Instant::now() + timeout;
        loop {
            while let Some(p) = next_piece(&mut self.buf) {
                match p {
                    Piece::Packet {
                        channel,
                        kind,
                        body,
                    } => self.take(channel.into(), kind, &body),
                    Piece::Text(t) if t.starts_with("are") => return Err(refusal("a message", &t)),
                    Piece::Text(_) => {}
                }
            }
            if let Some(i) = self.inbox.iter().position(|(c, _)| *c == channel) {
                return Ok(self.inbox.remove(i).map(|(_, m)| m));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            self.fill(left)?;
        }
    }

    fn battery_voltage(&mut self) -> Result<Option<f64>, ObdError> {
        let cmd = format!("atr {BATTERY_PIN}");
        self.send(format!("{cmd}\r\n").as_bytes())?;
        let a = self.answer("arr", &cmd)?;
        let w: Vec<&str> = a.split_whitespace().collect();
        match (w.get(1), w.get(2).and_then(|m| m.parse::<u32>().ok())) {
            (Some(pin), Some(mv)) if *pin == BATTERY_PIN.to_string() => {
                Ok(Some(f64::from(mv) / 1000.0))
            }
            _ => Err(ObdError::Garbled(format!("{cmd}: {a}"))),
        }
    }

    /// The serial port the cable was opened on, judged by its own device (`Port::wired`).
    fn wired(&self) -> bool {
        self.port.wired()
    }
}

/// Raw CAN over the cable in normal mode (ICA-133, J2534 protocol 5): the cable takes part in the bus, so it acknowledges
/// frames, and Icarus's own ISO-TP (`can_link`, `canlink::CanLink`) runs over it: 11- and 29-bit IDs, the address byte of
/// Toyota's gateway at 750 (`Link::set_ext`) and the battery voltage from pin 16 (`atr 16`). The bit rate is the one given,
/// from the vehicle's profile: nothing is guessed. A pass filter that passes everything is set first (J2534-1's default is
/// that raw CAN passes nothing), and the cable's timestamps are carried past their wrap (`Frame::at`, seconds from the first
/// frame).
pub struct OpenPortCan<P: Port> {
    op: OpenPort<P>,
    channel: u32,
    clock: Unwrap,
    /// The bit rate the channel was opened at.
    pub bitrate: u32,
}

impl<P: Port> OpenPortCan<P> {
    /// Opens raw CAN at `bitrate` on the cable.
    pub fn open(mut op: OpenPort<P>, bitrate: u32) -> Result<Self, ObdError> {
        let channel = op.connect(J2534Protocol::Can, bitrate)?;
        op.pass_everything(channel)?;
        Ok(OpenPortCan {
            op,
            channel,
            clock: Unwrap::default(),
            bitrate,
        })
    }

    /// The cable's name and firmware, as `Link::adapter` shows an adapter ("Tactrix OpenPort 2.0 1.17.4877").
    pub fn label(&self) -> String {
        format!("{NAME} {}", self.op.firmware)
    }
}

impl<P: Port> Frames for OpenPortCan<P> {
    fn send(&mut self, f: &Frame) -> std::io::Result<()> {
        if f.ext != (f.id > 0x7FF) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "an ID up to 7FF is sent as 11-bit CAN, a larger one as 29-bit",
            ));
        }
        let msg = PassThruMsg::new(f.id, f.data.clone());
        self.op
            .write(self.channel, &msg, ANSWER)
            .map_err(|e| std::io::Error::other(e.to_string()))
    }

    fn recv(&mut self, timeout: Duration) -> std::io::Result<Option<Frame>> {
        let Some(m) = self
            .op
            .read(self.channel, timeout)
            .map_err(|e| std::io::Error::other(e.to_string()))?
        else {
            return Ok(None);
        };
        Ok(Some(frame_of(m, &mut self.clock)))
    }

    fn voltage(&mut self) -> Option<f64> {
        self.op.battery_voltage().ok().flatten()
    }

    fn take_dropped(&mut self) -> Vec<String> {
        self.op.take_dropped()
    }

    fn wired(&self) -> bool {
        self.op.wired()
    }
}

/// A frame from a message: the cable's timestamp carried on, in seconds from the first one seen.
fn frame_of(m: PassThruMsg, clock: &mut Unwrap) -> Frame {
    // (the count starts at 0 with the first stamp; a stamp older than the one before, as a loopback's can be, never goes
    // below the start)
    let at = m
        .timestamp
        .map_or(0.0, |ts| clock.feed(ts).max(0) as f64 / 1e6);
    Frame {
        id: m.id,
        // The packet carries no 29-bit flag (as learned), so the width is judged by the ID: a 29-bit ID of 0x7FF or below
        // (0x00000123) shows as an 11-bit frame.
        ext: m.id > 0x7FF,
        data: m.data,
        at,
    }
}

/// Icarus's ISO-TP over the cable's raw CAN (`OpenPortCan`) as a link: `bitrate` is the vehicle profile's. A request
/// that changes a vehicle switched to Read-Only is refused before any frame, as on every link.
pub fn can_link<P: Port>(
    op: OpenPort<P>,
    name: &str,
    bitrate: u32,
) -> Result<crate::canlink::CanLink<OpenPortCan<P>>, ObdError> {
    let can = OpenPortCan::open(op, bitrate)?;
    let label = can.label();
    Ok(crate::canlink::CanLink::connect(can, name)?
        .named(label)
        .with_bitrate(Some(bitrate)))
}

/// The cable in sniff mode (ICA-133), for watching the bus: it takes no part in the bus, so acknowledges nothing. It is a
/// receive-only type: no `PassThru` and no `Frames` for it, no method that writes, so it cannot send (the doctest below does
/// not compile). It is the cable's own mode, asked for with the connect flag; a cable that refuses the flag is not watched
/// through, and normal mode (which acknowledges every frame) is never the fallback.
///
/// ```compile_fail,E0599
/// use icarus_obd::canlink::Frames;
/// use icarus_obd::openport::OpenPortWatch;
/// use icarus_obd::passthru::{PassThru, PassThruMsg};
/// use icarus_obd::port::Port;
/// fn no_send<P: Port>(w: &mut OpenPortWatch<P>) {
///     let _ = w.write(5, &PassThruMsg::new(0x7DF, vec![1]), std::time::Duration::ZERO);
/// }
/// ```
pub struct OpenPortWatch<P: Port> {
    op: OpenPort<P>,
    channel: u32,
    path: String,
    bitrate: u32,
    clock: Unwrap,
}

/// Opens the cable in sniff mode at `bitrate`, which only the vehicle's profile gives (no default, no search).
pub fn sniff<P: Port>(port: P, path: &str, bitrate: u32) -> Result<OpenPortWatch<P>, ObdError> {
    if bitrate == 0 {
        return Err(ObdError::Adapter(
            "a bus watch through the OpenPort needs the vehicle's bit rate (from its profile)"
                .into(),
        ));
    }
    let mut op = OpenPort::open(port)?;
    let channel = op
        .open_channel(number(J2534Protocol::Can), CAN_ID_BOTH | SNIFF, bitrate)
        .map_err(|e| match e {
            ObdError::Adapter(why) => ObdError::Adapter(format!(
                "the {NAME} would not open the bus in its listen-only (sniff) mode, so Icarus does not watch through it \
                 (it never opens the bus in normal mode for a watch, which would acknowledge frames): {why}"
            )),
            other => other,
        })?;
    // (a filter is not a frame: the cable takes in nothing without one)
    op.pass_everything(channel)?;
    Ok(OpenPortWatch {
        op,
        channel,
        path: path.to_string(),
        bitrate,
        clock: Unwrap::default(),
    })
}

impl<P: Port> Watch for OpenPortWatch<P> {
    /// The next frame, its `at` the cable's own clock in seconds from the first frame (the wrap of its 32-bit counter
    /// carried on), not `at` as the caller counts it.
    fn read(&mut self, timeout: Duration, _at: f64) -> std::io::Result<Option<Frame>> {
        let m = self
            .op
            .read(self.channel, timeout)
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        Ok(m.map(|m| frame_of(m, &mut self.clock)))
    }

    fn close(&mut self) -> Result<(), String> {
        self.op.disconnect(self.channel).map_err(|e| e.to_string())
    }

    fn take_dropped(&mut self) -> Vec<String> {
        self.op.take_dropped()
    }

    fn words(&self) -> String {
        format!("the {NAME} on {} (listen only)", self.path)
    }

    fn bitrate(&self) -> Option<u32> {
        Some(self.bitrate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canlink::SimBus;
    use crate::link::Link;
    use crate::passthru::PassThruLink;
    use crate::sim::SimCar;
    use std::io;
    use std::sync::{Arc, Mutex};

    /// A packet as the cable frames it.
    fn packet(channel: u8, kind: u8, body: &[u8]) -> Vec<u8> {
        let mut p = vec![b'a', b'r', b'0' + channel, (body.len() + 1) as u8, kind];
        p.extend_from_slice(body);
        p
    }

    fn ts() -> [u8; 4] {
        [0x00, 0x01, 0x86, 0xA0]
    }

    /// A stand-in OpenPort 2.0 in front of the simulated car, answering as the j2534 library expects the cable to: an ISO
    /// 15765 answer comes as kind 0x00 pieces (the first after the CAN ID, at most twelve data bytes each) and a 0x40 end,
    /// after a "sent" indication and, for a long one, a "starting" one. What it sends back is handed over a few bytes at a
    /// time, as a serial line does.
    ///
    /// Raw CAN (ICA-133) is a `SimBus` behind the cable (`on_bus`); frames the test puts on it (`chatter`) come from the
    /// vehicle. As J2534-1 says (ICA-132) a raw CAN or K-line channel (protocols 5, 3 and 4) with no pass filter takes in
    /// nothing; ISO 15765 receives through its flow-control filters only.
    struct Cable {
        car: SimCar,
        out: VecDeque<u8>,
        sent: Arc<Mutex<Vec<String>>>,
        /// Flow-control filters: the answer ID and the address byte.
        filters: Vec<(u32, Option<u8>)>,
        millivolts: u32,
        /// The port is on a USB cable (`Port::wired`).
        wired: bool,
        /// The bus behind raw CAN, when a test wants one.
        bus: Option<SimBus>,
        /// Frames on the bus that no request asked for: (ID, data).
        chatter: VecDeque<(u32, Vec<u8>)>,
        /// Pass and block filters: (channel, filter ID, type, flags, mask, pattern).
        pass: Vec<(u32, u32, u32, u32, u32, u32)>,
        next_filter: u32,
        /// Configuration parameters set, by (channel, parameter).
        configs: std::collections::BTreeMap<(u32, u32), u32>,
        /// The cable's microsecond clock, and how far it moves with each frame.
        clock: u32,
        step: u32,
        /// A cable that refuses the sniff flag (`are 6`, invalid flags).
        refuse_sniff: bool,
        /// A cable that opens ISO 15765 at 250 kbit/s too.
        accept_250: bool,
        /// A vehicle that answers nothing on ISO 15765.
        deaf: bool,
        /// The channel's 29-bit mode, as it was opened.
        can29: bool,
        /// What `atr 16` answers instead of the voltage: a J2534 error number.
        voltage_error: Option<u32>,
        /// K-line messages the vehicle sends: (channel, bytes).
        kline: VecDeque<(u32, Vec<u8>)>,
        /// Every raw CAN frame Icarus sent: (ID, data).
        #[allow(clippy::type_complexity)]
        wrote: Arc<Mutex<Vec<(u32, Vec<u8>)>>>,
    }

    impl Cable {
        fn new(car: SimCar) -> (Cable, Arc<Mutex<Vec<String>>>) {
            let sent = Arc::new(Mutex::new(Vec::new()));
            // left over from an earlier program: dropped when the cable is opened
            let out = b"leftover\r\n".iter().copied().collect();
            (
                Cable {
                    car,
                    out,
                    sent: sent.clone(),
                    filters: Vec::new(),
                    millivolts: 12_600,
                    wired: false,
                    bus: None,
                    chatter: VecDeque::new(),
                    pass: Vec::new(),
                    next_filter: 0,
                    configs: Default::default(),
                    clock: 100_000,
                    step: 250,
                    refuse_sniff: false,
                    accept_250: false,
                    deaf: false,
                    can29: false,
                    voltage_error: None,
                    kline: VecDeque::new(),
                    wrote: Arc::new(Mutex::new(Vec::new())),
                },
                sent,
            )
        }

        /// A cable with raw CAN on a bus the simulated car is on.
        fn on_bus(car: SimCar) -> (Cable, Arc<Mutex<Vec<String>>>) {
            let (mut c, sent) = Cable::new(SimCar::new());
            c.bus = Some(SimBus::new(car));
            (c, sent)
        }

        /// Whether the cable takes `id` in on `channel` (J2534-1: no pass filter, nothing; a block filter drops). A filter
        /// matches only IDs of its own width: CAN_29BIT_ID in its flags for a 29-bit `long` ID, none for an 11-bit one.
        fn admits(&self, channel: u32, id: u32, long: bool) -> bool {
            let on = |kind| {
                self.pass.iter().any(|(c, _, k, fl, m, p)| {
                    *c == channel
                        && *k == kind
                        && (*fl & CAN_29BIT_ID != 0) == long
                        && id & m == p & m
                })
            };
            on(1) && !on(2)
        }

        /// A frame from the bus as a packet on channel 5, when the cable takes it in (and, with loopback on, our own).
        fn raw_in(&mut self, f: &crate::bus::Frame, own: bool) {
            if own && self.configs.get(&(5, 3)).copied().unwrap_or(0) == 0 {
                return;
            }
            self.clock = self.clock.wrapping_add(self.step);
            if self.admits(5, f.id, f.ext) {
                let kind = if own { 0x20 } else { 0x00 };
                let body = [&self.clock.to_be_bytes()[..], &f.id.to_be_bytes(), &f.data].concat();
                self.out.extend(packet(5, kind, &body));
            }
        }

        fn say(&mut self, line: &str) {
            self.out.extend(format!("{line}\r\n").bytes());
        }

        /// An ISO 15765 answer, under the module's address byte when there is one (the end is 0x44 then).
        fn answer_ext(&mut self, id: u32, ext: Option<u8>, data: &[u8]) {
            if !self.filters.contains(&(id, ext)) {
                return;
            }
            let id = id.to_be_bytes();
            let data: Vec<u8> = ext.into_iter().chain(data.iter().copied()).collect();
            if data.len() > 7 {
                self.out
                    .extend(packet(6, 0x80, &[&ts()[..], &id[..]].concat()));
            }
            let mut chunks = data.chunks(12);
            let first = chunks.next().unwrap_or_default();
            self.out
                .extend(packet(6, 0x00, &[&ts()[..], &id[..], first].concat()));
            for c in chunks {
                self.out.extend(packet(6, 0x00, &[&ts()[..], c].concat()));
            }
            let end = if ext.is_some() { 0x44 } else { 0x40 };
            self.out.extend(packet(6, end, &ts()));
        }
    }

    impl Port for Cable {
        fn send(&mut self, data: &[u8]) -> io::Result<()> {
            let mut rest = data;
            while let Some(end) = rest.windows(2).position(|w| w == b"\r\n") {
                let line = String::from_utf8_lossy(&rest[..end]).to_string();
                rest = &rest[end + 2..];
                if line.is_empty() {
                    continue;
                }
                self.sent.lock().unwrap().push(line.clone());
                let w: Vec<u32> = line[3.min(line.len())..]
                    .split_whitespace()
                    .filter_map(|x| x.parse().ok())
                    .collect();
                match &line[..3.min(line.len())] {
                    "ati" => self.say("ari main code version : 1.17.4877"),
                    "ata" | "atz" | "atc" => self.say("aro"),
                    "ato" if w.len() == 4 && w[0] == 6 && w[3] == 0 => {
                        let rate = w[2] == 500_000 || (self.accept_250 && w[2] == 250_000);
                        if rate && (w[1] == 0 || w[1] == CAN_29BIT_ID) {
                            self.can29 = w[1] == CAN_29BIT_ID;
                            self.say("aro");
                        } else {
                            self.say("are 3");
                        }
                    }
                    "ato" if w.len() == 4 && w[0] == 5 => {
                        if self.refuse_sniff && w[1] & SNIFF != 0 {
                            self.say("are 6");
                        } else {
                            self.say("aro");
                        }
                    }
                    "ato" if w.len() == 4 && (w[0] == 3 || w[0] == 4) && w[1] == 0 => {
                        self.say("aro")
                    }
                    "ato" => self.say("are 3"),
                    "atr" if w == [16] => match self.voltage_error {
                        Some(n) => self.say(&format!("are {n}")),
                        None => {
                            let mv = self.millivolts;
                            self.say(&format!("arr 16 {mv}"));
                        }
                    },
                    "atf" => {
                        let (ch, kind, flags, size) = (w[0], w[1], w[2], w[3] as usize);
                        let blocks = if kind == 3 { 3 } else { 2 };
                        self.next_filter += 1;
                        let n = self.next_filter;
                        if kind == 3 {
                            let rx = u32::from_be_bytes(rest[size..size + 4].try_into().unwrap());
                            let ext = (flags & ISO15765_ADDR_TYPE != 0).then(|| rest[size + 4]);
                            self.filters.push((rx, ext));
                        } else {
                            let mask = u32::from_be_bytes(rest[..4].try_into().unwrap());
                            let pat = u32::from_be_bytes(rest[size..size + 4].try_into().unwrap());
                            self.pass.push((ch, n, kind, flags, mask, pat));
                        }
                        rest = &rest[blocks * size..];
                        self.say(&format!("arf{ch} {n}"));
                    }
                    "atk" => {
                        self.pass.retain(|f| !(f.0 == w[0] && f.1 == w[1]));
                        self.say("aro");
                    }
                    "ats" => {
                        self.configs.insert((w[0], w[1]), w[2]);
                        self.say("aro");
                    }
                    "atg" => {
                        let v = self.configs.get(&(w[0], w[1])).copied().unwrap_or(0);
                        self.say(&format!("arg{} {} {v}", w[0], w[1]));
                    }
                    "att" if w[0] == 5 => {
                        let size = w[1] as usize;
                        let msg = &rest[..size];
                        rest = &rest[size..];
                        self.say("aro");
                        let id = u32::from_be_bytes(msg[..4].try_into().unwrap());
                        let f = crate::bus::Frame {
                            id,
                            ext: w[2] & CAN_29BIT_ID != 0,
                            data: msg[4..].to_vec(),
                            at: 0.0,
                        };
                        self.wrote.lock().unwrap().push((f.id, f.data.clone()));
                        self.raw_in(&f, true);
                        if let Some(bus) = self.bus.as_mut() {
                            bus.send(&f).unwrap();
                        }
                    }
                    "att" => {
                        let size = w[1] as usize;
                        let msg = &rest[..size];
                        rest = &rest[size..];
                        self.say("aro");
                        let id = u32::from_be_bytes(msg[..4].try_into().unwrap());
                        let ext = (w[2] & ISO15765_ADDR_TYPE != 0).then(|| msg[4]);
                        let req = msg[4 + usize::from(ext.is_some())..].to_vec();
                        self.out
                            .extend(packet(6, 0x10, &[&ts()[..], &msg[..4]].concat()));
                        // a vehicle on 29-bit CAN hears 29-bit IDs only, one on 11-bit CAN 11-bit ones
                        let car29 = self.car.functional() > 0x7FF;
                        if self.deaf || (id > 0x7FF) != car29 || self.can29 != car29 {
                            continue;
                        }
                        let answers: Vec<(u32, Option<u8>, Vec<u8>)> = if ext.is_some() || car29 {
                            self.car.can_answers(id, ext, &req)
                        } else if id == 0x7DF {
                            self.car
                                .broadcast_answers(&req)
                                .into_iter()
                                .filter_map(|(h, d)| {
                                    u32::from_str_radix(h, 16).ok().map(|i| (i, None, d))
                                })
                                .collect()
                        } else {
                            self.car
                                .module_answers(id, &req)
                                .into_iter()
                                .map(|d| (id + 8, None, d))
                                .collect()
                        };
                        for (from, x, d) in answers {
                            self.answer_ext(from, x, &d);
                        }
                    }
                    _ => self.say("are 1"),
                }
            }
            Ok(())
        }

        fn recv(&mut self, buf: &mut [u8], timeout: Duration) -> io::Result<usize> {
            if self.out.is_empty() {
                // the bus: what the car answered, then what is said on it unasked
                while let Some(f) = self
                    .bus
                    .as_mut()
                    .and_then(|b| b.recv(Duration::ZERO).unwrap())
                {
                    self.raw_in(&f, false);
                }
                while let Some((id, data)) = self.chatter.pop_front() {
                    let f = crate::bus::Frame {
                        ext: id > 0x7FF,
                        id,
                        data,
                        at: 0.0,
                    };
                    self.raw_in(&f, false);
                }
                while let Some((ch, bytes)) = self.kline.pop_front() {
                    let first = bytes
                        .iter()
                        .take(4)
                        .fold(0u32, |a, b| a << 8 | u32::from(*b));
                    if self.admits(ch, first << (8 * (4 - bytes.len().min(4)) as u32), false) {
                        self.out.extend(packet(ch as u8, 0x00, &bytes));
                        self.out.extend(packet(ch as u8, 0x40, &[]));
                    }
                }
            }
            if self.out.is_empty() {
                std::thread::sleep(timeout.min(Duration::from_millis(2)));
                return Ok(0);
            }
            let n = self.out.len().min(5).min(buf.len());
            for (i, b) in self.out.drain(..n).enumerate() {
                buf[i] = b;
            }
            Ok(n)
        }

        fn wired(&self) -> bool {
            self.wired
        }
    }

    /// ICA-206: an OpenPort link is as wired as the serial port it holds, as it was opened.
    #[test]
    fn an_openport_link_is_judged_by_its_port() {
        for on_usb in [true, false] {
            let (mut cable, _) = Cable::new(SimCar::new());
            cable.wired = on_usb;
            let l = PassThruLink::connect(OpenPort::open(cable).unwrap()).unwrap();
            assert_eq!(l.wired(), on_usb);
        }
    }

    #[test]
    fn the_cable_framing_is_read_piece_by_piece() {
        let mut buf = b"noise".to_vec();
        buf.extend(b"aro\r\nari main code version : 1.17\r\n");
        buf.extend(packet(
            6,
            0x00,
            &[1, 2, 3, 4, 0, 0, 7, 0xE8, 0x41, 0x0C, 0x1A, 0xF8],
        ));
        buf.extend(b"ar"); // the start of something still coming
        assert_eq!(next_piece(&mut buf), Some(Piece::Text("aro".into())));
        assert_eq!(
            next_piece(&mut buf).map(|p| match p {
                Piece::Text(t) => firmware(&t),
                p => format!("{p:?}"),
            }),
            Some("1.17".into())
        );
        assert_eq!(
            next_piece(&mut buf),
            Some(Piece::Packet {
                channel: 6,
                kind: 0x00,
                body: vec![1, 2, 3, 4, 0, 0, 7, 0xE8, 0x41, 0x0C, 0x1A, 0xF8],
            })
        );
        assert_eq!(next_piece(&mut buf), None);
        assert_eq!(buf, b"ar", "a half-come piece waits");
        buf.extend(b"r 16 12650\r\n");
        assert_eq!(
            next_piece(&mut buf),
            Some(Piece::Text("arr 16 12650".into()))
        );
        // a packet can hold the bytes of a line end
        let mut buf = packet(5, 0x00, &[0, 0, 0, 0, 0, 0, 0x01, 0x23, b'\r', b'\n']);
        assert!(matches!(
            next_piece(&mut buf),
            Some(Piece::Packet { channel: 5, .. })
        ));
        assert!(buf.is_empty());
    }

    #[test]
    fn obd_and_one_module_over_an_openport() {
        let (cable, sent) = Cable::new(SimCar::new());
        let mut l = PassThruLink::connect(OpenPort::open(cable).unwrap()).unwrap();
        assert_eq!(l.adapter(), "Tactrix OpenPort 2.0 1.17.4877");
        assert_eq!(l.voltage(), Some(12.6));
        // a long answer in three pieces: the VIN
        assert_eq!(
            crate::j1979::vin(&mut l).unwrap().as_deref(),
            Some(crate::sim::VIN)
        );
        // the instrument cluster says "response pending" first: waited out
        let m = l.request_to(0x7C0, 0x7C8, &[0x19, 0x02, 0xFF]).unwrap();
        assert_eq!(m[0].data[0], 0x59, "{m:?}");
        let rpm = l.request(&[0x01, 0x0C]).unwrap();
        assert_eq!(rpm[0].from, "7E8");
        assert_eq!(&rpm[0].data[..2], &[0x41, 0x0C]);
        let log = sent.lock().unwrap().clone();
        assert_eq!(&log[..3], ["ati", "ata", "ato6 0 500000 0"]);
        assert!(log.contains(&"atf6 3 64 4".to_string()), "{log:?}");
        assert!(log.contains(&"att6 6 64".to_string()), "{log:?}");
        assert!(log.contains(&"atr 16".to_string()), "{log:?}");
    }

    /// ICA-151: the bench ECM (`sim:bench`) behind the cable: both calibrations and the donor VIN read, the rest of the
    /// bus silent.
    #[test]
    fn a_bench_ecm_over_an_openport() {
        let (cable, _) = Cable::new(SimCar::bench(crate::simecu::Bench::default()));
        let mut l = PassThruLink::connect(OpenPort::open(cable).unwrap()).unwrap();
        let ids = crate::j1979::calibration_ids(&mut l).unwrap();
        assert_eq!(ids.len(), 2, "the Main and the Sub CPU: {ids:?}");
        assert_eq!(
            crate::j1979::vin(&mut l).unwrap().as_deref(),
            Some(crate::simecu::DONOR_VIN)
        );
        assert!(l.request_to(0x7C0, 0x7C8, &[0x22, 0xF1, 0x87]).is_err());
    }

    #[test]
    fn a_refusal_is_said_with_its_j2534_name() {
        let (cable, _) = Cable::new(SimCar::new());
        let mut op = OpenPort::open(cable).unwrap();
        let e = op.connect(J2534Protocol::Iso15765, 250_000).unwrap_err();
        assert_eq!(
            e.to_string(),
            "the adapter said: the Tactrix OpenPort 2.0 refused ato6 0 250000 0: J2534 error 3, invalid protocol ID"
        );
        assert!(
            op.read(6, Duration::ZERO).is_err(),
            "a channel that did not open is not read"
        );
    }

    #[test]
    fn raw_can_frames_and_what_is_not_an_answer() {
        let (cable, _) = Cable::new(SimCar::new());
        let mut op = OpenPort::open(cable).unwrap();
        op.open.push(5);
        op.open.push(6);
        let id = |i: u32| i.to_be_bytes();
        let mut stream = Vec::new();
        // raw CAN: each 0x00 packet is a frame, 11- or 29-bit
        stream.extend(packet(
            5,
            0x00,
            &[&ts()[..], &id(0x2C4), &[1, 2, 3]].concat(),
        ));
        stream.extend(packet(
            5,
            0x00,
            &[&ts()[..], &id(0x18DA_F110), &[4]].concat(),
        ));
        // ISO 15765: loopback, "sent" and "starting" are passed over; the message is the pieces up to its end
        stream.extend(packet(
            6,
            0x20,
            &[&ts()[..], &id(0x7E0), &[0x01, 0x0C]].concat(),
        ));
        stream.extend(packet(6, 0x60, &ts()));
        stream.extend(packet(6, 0x10, &[&ts()[..], &id(0x7E0)].concat()));
        stream.extend(packet(6, 0x80, &[&ts()[..], &id(0x7E8)].concat()));
        stream.extend(packet(
            6,
            0x00,
            &[&ts()[..], &id(0x7E8), &[0x41, 0x0C]].concat(),
        ));
        stream.extend(packet(6, 0x00, &[&ts()[..], &[0x1A, 0xF8]].concat()));
        stream.extend(packet(6, 0x40, &ts()));
        op.buf = stream;
        let r = |op: &mut OpenPort<Cable>, ch| op.read(ch, Duration::ZERO).unwrap();
        // ICA-132: each message keeps the cable's timestamp (an ISO 15765 one, the message's end)
        let stamped = |id, data: &[u8]| PassThruMsg {
            timestamp: Some(100_000),
            ..PassThruMsg::new(id, data.to_vec())
        };
        assert_eq!(
            r(&mut op, 6),
            Some(stamped(0x7E8, &[0x41, 0x0C, 0x1A, 0xF8]))
        );
        assert_eq!(r(&mut op, 6), None, "nothing else on ISO 15765");
        assert_eq!(r(&mut op, 5), Some(stamped(0x2C4, &[1, 2, 3])));
        assert_eq!(r(&mut op, 5).unwrap().id, 0x18DA_F110);
        assert_eq!(r(&mut op, 5), None);
    }

    #[test]
    fn a_read_only_vehicle_is_never_changed_over_an_openport() {
        crate::lock::switch_for_test(&[crate::sim::VIN]);
        let (cable, sent) = Cable::new(SimCar::new());
        let mut l = PassThruLink::connect(OpenPort::open(cable).unwrap()).unwrap();
        assert!(matches!(l.request(&[0x04]), Err(ObdError::ReadOnly(_))));
        crate::lock::switch_for_test(&[]);
        assert!(
            !sent.lock().unwrap().iter().any(|c| c.starts_with("att6 5")),
            "the clear request never reached the cable"
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_cable_is_found_by_its_ids() {
        let root = crate::TestDir::new("openport");
        assert!(find(&root)
            .unwrap_err()
            .starts_with("no Tactrix OpenPort 2.0"));
        let d = root.join("1-2");
        std::fs::create_dir_all(&d).unwrap();
        for (f, v) in [
            ("idVendor", "0403"),
            ("idProduct", "cc4d"),
            ("busnum", "1"),
            ("devnum", "4"),
        ] {
            std::fs::write(d.join(f), format!("{v}\n")).unwrap();
        }
        assert!(find(&root).unwrap_err().contains("cdc_acm"));
        std::fs::create_dir_all(root.join("1-2:1.0/tty/ttyACM0")).unwrap();
        assert_eq!(find(&root).unwrap(), "/dev/ttyACM0");
    }

    /// ICA-104: the udev rule that gives the person at the seat the cable's ttyACM port also tells ModemManager to leave
    /// it alone (it would probe it with AT commands as root, past the port lock).
    #[test]
    fn modemmanager_is_told_the_cable_is_not_a_modem() {
        let rules = include_str!("../../../packaging/70-icarus-tuners.rules");
        let line = rules
            .lines()
            .find(|l| {
                !l.starts_with('#')
                    && l.contains(&format!("ATTRS{{idVendor}}==\"{VENDOR:04x}\""))
                    && l.contains(&format!("ATTRS{{idProduct}}==\"{PRODUCT:04x}\""))
            })
            .expect("the OpenPort's line");
        assert!(line.starts_with("SUBSYSTEM==\"tty\""), "{line}");
        assert!(line.contains("ENV{ID_MM_DEVICE_IGNORE}=\"1\""), "{line}");
    }

    /// What the cable's log says it was sent, as lines.
    fn log(sent: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
        sent.lock().unwrap().clone()
    }

    /// ICA-132: J2534-1's default, on the raw CAN, ISO 9141 and ISO 14230 channels only (protocols 5, 3 and 4): with no pass
    /// filter nothing is received. A pass filter (`atf5 1`, its `arf` ID) lets frames in, a block filter takes some out
    /// again, and `atk` ends a filter, which silences the channel once more.
    #[test]
    fn a_pass_filter_round_trip() {
        let (cable, sent) = Cable::on_bus(SimCar::new());
        let mut op = OpenPort::open(cable).unwrap();
        op.unchecked = true;
        let ch = op.connect(J2534Protocol::Can, 500_000).unwrap();
        assert_eq!(ch, 5);
        let ask = |op: &mut OpenPort<Cable>| {
            op.write(5, &PassThruMsg::new(0x7DF, vec![0x02, 0x01, 0x00]), ANSWER)
                .unwrap();
            op.read(5, Duration::from_millis(30)).unwrap()
        };
        assert_eq!(ask(&mut op), None, "no pass filter, nothing received");
        let pass = op.start_filter(5, FilterKind::Pass, 0, 0).unwrap();
        assert_eq!(pass, 1, "the cable's filter ID");
        let m = ask(&mut op).expect("a frame from the engine computer");
        assert_eq!(m.id, 0x7E8);
        assert_eq!(&m.data[1..3], &[0x41, 0x00]);
        assert!(m.timestamp.is_some() && !m.loopback);
        // a block filter on the engine computer's ID takes its frames out again
        let block = op.start_filter(5, FilterKind::Block, 0x7FF, 0x7E8).unwrap();
        assert_ne!(block, pass);
        while op.read(5, Duration::from_millis(5)).unwrap().is_some() {}
        let m = ask(&mut op);
        assert!(m.as_ref().is_none_or(|m| m.id != 0x7E8), "{m:?}");
        op.stop_filter(5, block).unwrap();
        assert!(ask(&mut op).is_some_and(|m| m.id == 0x7E8));
        // the pass filter ended: silent again
        op.stop_filter(5, pass).unwrap();
        while op.read(5, Duration::from_millis(5)).unwrap().is_some() {}
        assert_eq!(ask(&mut op), None);
        let log = log(&sent);
        for line in ["atf5 1 0 4", "atf5 2 0 4", "atk5 1", "atk5 2"] {
            assert!(log.contains(&line.to_string()), "{line} in {log:?}");
        }
        // ISO 15765 has flow-control filters, not these
        let iso = op.connect(J2534Protocol::Iso15765, 500_000).unwrap();
        assert!(op.start_filter(iso, FilterKind::Pass, 0, 0).is_err());
    }

    /// ICA-132: the K-line channels (protocols 3 and 4) pass nothing without a pass filter either.
    #[test]
    fn the_k_line_passes_nothing_without_a_pass_filter() {
        for protocol in [J2534Protocol::Iso9141, J2534Protocol::Iso14230] {
            let (cable, _) = Cable::new(SimCar::new());
            let mut op = OpenPort::open(cable).unwrap();
            let ch = op.connect(protocol, 10_400).unwrap();
            op.port.kline.push_back((ch, vec![0x48, 0x6B, 0x11, 0x41]));
            assert_eq!(op.read(ch, Duration::from_millis(20)).unwrap(), None);
            op.start_filter(ch, FilterKind::Pass, 0, 0).unwrap();
            op.port.kline.push_back((ch, vec![0x48, 0x6B, 0x11, 0x41]));
            let m = op.read(ch, Duration::from_millis(50)).unwrap().unwrap();
            assert_eq!(m.data, [0x48, 0x6B, 0x11, 0x41]);
        }
    }

    /// ICA-132: a configuration parameter set (`ats`) is read back (`atg`); loopback is one of them, and the block size and
    /// separation time of ISO 15765 flow control are two more.
    #[test]
    fn a_config_round_trip() {
        let (cable, sent) = Cable::on_bus(SimCar::new());
        let mut op = OpenPort::open(cable).unwrap();
        op.unchecked = true;
        op.connect(J2534Protocol::Can, 500_000).unwrap();
        assert_eq!(op.get_config(5, config::ISO15765_BS).unwrap(), 0);
        op.set_config(5, config::ISO15765_BS, 8).unwrap();
        op.set_config(5, config::ISO15765_STMIN, 0xF2).unwrap();
        assert_eq!(op.get_config(5, config::ISO15765_BS).unwrap(), 8);
        assert_eq!(op.get_config(5, config::ISO15765_STMIN).unwrap(), 0xF2);
        let log = log(&sent);
        assert!(log.contains(&"ats5 30 8".to_string()), "{log:?}");
        assert!(log.contains(&"atg5 31".to_string()), "{log:?}");
        assert!(op.get_config(9, 1).is_err(), "a channel that is not open");
    }

    /// ICA-132: `ats`, `atg` and `atk` are guessed shapes no cable has confirmed (ICA-95), so a real cable is never sent
    /// them: each is refused before any byte goes out, and so are the things built on them.
    #[test]
    fn the_unchecked_commands_never_reach_a_cable() {
        let (cable, sent) = Cable::on_bus(SimCar::new());
        let mut op = OpenPort::open(cable).unwrap();
        op.connect(J2534Protocol::Can, 500_000).unwrap();
        let before = log_len(&sent);
        let f = op.start_filter(5, FilterKind::Pass, 0, 0).unwrap();
        let after_filter = log_len(&sent);
        for e in [
            op.get_config(5, config::ISO15765_BS).unwrap_err(),
            op.set_config(5, config::LOOPBACK, 1).unwrap_err(),
            op.stop_filter(5, f).unwrap_err(),
        ] {
            assert!(e.to_string().contains("ICA-95"), "{e}");
        }
        assert_eq!(log_len(&sent), after_filter, "nothing was sent for them");
        assert!(after_filter > before);
        let log = log(&sent);
        assert!(
            log.iter()
                .all(|l| !l.starts_with("ats") && !l.starts_with("atg") && !l.starts_with("atk")),
            "{log:?}"
        );
        // the loopback setting did not take hold either
        assert!(op.loopback.is_empty());
        // and the flow-control rates of a PassThruLink, on top of them
        let (cable, sent) = Cable::new(SimCar::new());
        let mut l = PassThruLink::find(OpenPort::open(cable).unwrap()).unwrap();
        assert!(l.set_flow_control_rates(0, 0).is_err());
        assert!(sent.lock().unwrap().iter().all(|l| !l.starts_with("ats")));
    }

    /// ICA-132, ICA-133: J2534-1 matches a 29-bit frame only against a filter with CAN_29BIT_ID set, so the catch-all is
    /// two pass filters, one each; the stand-in is as strict, and a channel with only the 11-bit one hears no 29-bit frame.
    /// (Unverified against a cable until the clone, ICA-95.)
    #[test]
    fn a_29_bit_frame_needs_a_filter_that_says_so() {
        let (mut cable, sent) = Cable::on_bus(SimCar::new());
        cable.chatter.push_back((0x18DA_F110, vec![1]));
        let mut op = OpenPort::open(cable).unwrap();
        op.connect(J2534Protocol::Can, 500_000).unwrap();
        op.start_filter(5, FilterKind::Pass, 0, 0).unwrap();
        assert_eq!(op.read(5, Duration::from_millis(20)).unwrap(), None);
        op.port.chatter.push_back((0x18DA_F110, vec![2]));
        op.port.chatter.push_back((0x2C4, vec![3]));
        // the 11-bit frame comes, the 29-bit one does not
        let m = op.read(5, Duration::from_millis(20)).unwrap().unwrap();
        assert_eq!((m.id, m.data), (0x2C4, vec![3]));
        assert_eq!(op.read(5, Duration::from_millis(20)).unwrap(), None);
        assert!(log(&sent).contains(&"atf5 1 0 4".to_string()));
        // `pass_everything` adds the one with the flag, and both widths come
        op.pass_everything(5).unwrap();
        op.port.chatter.push_back((0x18DA_F110, vec![4]));
        let m = op.read(5, Duration::from_millis(20)).unwrap().unwrap();
        assert_eq!((m.id, m.data), (0x18DA_F110, vec![4]));
        assert!(log_len(&sent) > 0 && sent.lock().unwrap().contains(&"atf5 1 256 4".to_string()));
    }

    /// ICA-133: the pass-everything filters go out when raw CAN and a watch open, 11-bit then 29-bit, and 29-bit traffic
    /// arrives through each of them.
    #[test]
    fn raw_can_and_the_watch_start_both_catch_all_filters() {
        let (mut cable, sent) = Cable::on_bus(SimCar::new());
        cable.chatter.push_back((0x18DA_F110, vec![9]));
        let mut w = sniff(cable, "/dev/ttyACM0", 500_000).unwrap();
        let f = w.read(Duration::from_millis(30), 0.0).unwrap().unwrap();
        assert_eq!((f.id, f.ext), (0x18DA_F110, true));
        let log = log(&sent);
        let pos = |s: &str| log.iter().position(|l| l == s).unwrap_or(usize::MAX);
        assert!(pos("atf5 1 0 4") < pos("atf5 1 256 4"), "{log:?}");
        let (cable, sent) = Cable::on_bus(SimCar::honda());
        let _ = can_link(OpenPort::open(cable).unwrap(), "/dev/ttyACM0", 500_000).unwrap();
        assert!(sent.lock().unwrap().contains(&"atf5 1 256 4".to_string()));
    }

    /// ICA-133: a 29-bit ID of 0x7FF or below cannot be told from an 11-bit one (the packet carries no 29-bit flag as
    /// learned), so it shows as 11-bit: the documented limit of `frame_of`.
    #[test]
    fn a_small_29_bit_id_shows_as_11_bit() {
        let f = frame_of(
            PassThruMsg::new(0x0000_0123, vec![1]),
            &mut Unwrap::default(),
        );
        assert_eq!((f.id, f.ext), (0x123, false));
    }

    /// ICA-133: frames dropped because the inbox was full are counted and said, not lost silently: the oldest go first.
    #[test]
    fn dropped_frames_are_counted_and_reported() {
        let (cable, _) = Cable::new(SimCar::new());
        let mut op = OpenPort::open(cable).unwrap();
        op.connect(J2534Protocol::Can, 500_000).unwrap();
        assert!(op.take_dropped().is_empty());
        let mut stream = Vec::new();
        for i in 0..(INBOX as u32 + 7) {
            let body = [&ts()[..], &0x2C4u32.to_be_bytes(), &i.to_be_bytes()].concat();
            stream.extend(packet(5, 0x00, &body));
        }
        op.buf = stream;
        let first = op.read(5, Duration::ZERO).unwrap().unwrap();
        assert_eq!(first.data, 7u32.to_be_bytes(), "the oldest seven are gone");
        let notes = op.take_dropped();
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("7 were dropped"), "{notes:?}");
        assert!(op.take_dropped().is_empty(), "said once");
    }

    /// ICA-132: loopback is off until asked for; then each frame sent comes back marked as ours.
    #[test]
    fn loopback_comes_back_only_when_asked_for() {
        let (cable, _) = Cable::on_bus(SimCar::new());
        let mut op = OpenPort::open(cable).unwrap();
        op.unchecked = true;
        op.connect(J2534Protocol::Can, 500_000).unwrap();
        op.start_filter(5, FilterKind::Pass, 0, 0).unwrap();
        let q = PassThruMsg::new(0x7E0, vec![0x02, 0x01, 0x0C]);
        op.write(5, &q, ANSWER).unwrap();
        let first = op.read(5, Duration::from_millis(30)).unwrap().unwrap();
        assert!(!first.loopback && first.id == 0x7E8, "{first:?}");
        while op.read(5, Duration::from_millis(5)).unwrap().is_some() {}
        op.set_config(5, config::LOOPBACK, 1).unwrap();
        op.write(5, &q, ANSWER).unwrap();
        let ours = op.read(5, Duration::from_millis(30)).unwrap().unwrap();
        assert!(ours.loopback, "{ours:?}");
        assert_eq!((ours.id, ours.data), (0x7E0, vec![0x02, 0x01, 0x0C]));
        assert!(ours.timestamp.is_some());
    }

    /// ICA-132: Tactrix's own errors past J2534-1's list are named. Their numbers, 0x77 for a battery voltage too high and
    /// 0x78 for one too low, are as the can-opener project's copy of Tactrix's interface header (`j2534_tactrix.h`) has them:
    /// that copy is the only source checked, not Tactrix's own distribution, and no cable has said them; nothing of the
    /// header's text is here.
    #[test]
    fn tactrixs_voltage_errors_are_named() {
        for (n, words) in [(0x77, "voltage too high"), (0x78, "voltage too low")] {
            let (mut cable, _) = Cable::new(SimCar::new());
            cable.voltage_error = Some(n);
            let mut op = OpenPort::open(cable).unwrap();
            let e = op.battery_voltage().unwrap_err().to_string();
            assert!(e.contains(words) && e.contains("Tactrix"), "{e}");
            assert!(e.contains(&format!("J2534 error {n}")), "{e}");
        }
        assert_eq!(error_name(0x76), "an error J2534 does not name");
    }

    /// ICA-133: the cable's 32-bit microsecond counter wraps about every 71.6 minutes; carried on, time goes on.
    #[test]
    fn the_timestamp_wrap_is_carried_on() {
        let mut u = Unwrap::default();
        assert_eq!(u.feed(u32::MAX - 99), 0);
        assert_eq!(u.feed(u32::MAX), 99);
        assert_eq!(u.feed(0), 100, "the wrap");
        assert_eq!(u.feed(400), 500);
        // a count that starts anywhere
        let mut u = Unwrap::default();
        assert_eq!(u.feed(1_000_000), 0);
        assert_eq!(u.feed(1_500_000), 500_000);
    }

    /// ICA-133: a stamp older than the last (a loopback or send-done stamp) steps back by its distance, not forward by a
    /// whole wrap (2^32 us, about 71.6 minutes), and the count carries on from where the newest frame left it.
    #[test]
    fn an_older_timestamp_steps_back_not_a_wrap_forward() {
        let mut u = Unwrap::default();
        assert_eq!(u.feed(1_000_000), 0);
        assert_eq!(u.feed(1_000_500), 500);
        assert_eq!(u.feed(1_000_200), 200, "300 us older");
        assert_eq!(u.feed(1_000_900), 900);
        // across the wrap, both ways
        let mut u = Unwrap::default();
        assert_eq!(u.feed(10), 0);
        assert_eq!(
            u.feed(u32::MAX - 4),
            -15,
            "older, before the counter's start"
        );
        assert_eq!(u.feed(5), -5, "and forward across the wrap");
        // a frame's `at` never goes below the first
        let mut c = Unwrap::default();
        let msg = |t| PassThruMsg {
            timestamp: Some(t),
            ..PassThruMsg::new(0x2C4, vec![1])
        };
        assert_eq!(frame_of(msg(1_000), &mut c).at, 0.0);
        assert_eq!(frame_of(msg(500), &mut c).at, 0.0);
        assert!((frame_of(msg(2_000), &mut c).at - 0.001).abs() < 1e-12);
    }

    /// ICA-132: the OpenPort finds the vehicle on 11-bit CAN as it did, and on 29-bit CAN (CAN_29BIT_ID, 18DB33F1,
    /// 18DAF1xx) when 11-bit gets no answer: a 29-bit simulated car reads 01 00 and its VIN, and a 250 kbit/s rate is only
    /// ever the one named.
    #[test]
    fn a_29_bit_car_is_found_after_the_11_bit_try() {
        let (cable, sent) = Cable::new(SimCar::honda());
        let mut l = PassThruLink::find(OpenPort::open(cable).unwrap()).unwrap();
        assert_eq!(l.protocol(), crate::elm::Protocol::Can29At500);
        let a = l.request(&[0x01, 0x00]).unwrap();
        assert!(a.iter().all(|a| a.from.starts_with("18DAF1")), "{a:?}");
        assert_eq!(
            crate::j1979::vin(&mut l).unwrap().as_deref(),
            Some(crate::sim::HONDA_VIN)
        );
        let log = log(&sent);
        let pos = |s: &str| log.iter().position(|l| l == s).unwrap_or(usize::MAX);
        assert!(pos("ato6 0 500000 0") < pos("atc6"), "{log:?}");
        assert!(pos("atc6") < pos("ato6 256 500000 0"), "{log:?}");
        // the flow-control filters of the modules at 18DAxxF1, 29-bit and padded
        assert!(log.contains(&"atf6 3 320 4".to_string()), "{log:?}");
        assert!(
            log.iter().all(|l| !l.contains("250000")),
            "never tried at 250 kbit/s: {log:?}"
        );
        // a module by its 29-bit IDs
        let r = l
            .request_to(0x18DA_10F1, 0x18DA_F110, &[0x22, 0xF1, 0x87])
            .unwrap();
        assert_eq!(r[0].data[0], 0x62, "{r:?}");
        assert!(l.request_to(0x7E0, 0x7E8, &[0x3E, 0x00]).is_err());
    }

    /// ICA-132: an 11-bit car is found on the first try, as `connect` finds it, with one request more.
    #[test]
    fn an_11_bit_car_is_found_on_the_first_try() {
        let (cable, sent) = Cable::new(SimCar::new());
        let mut l = PassThruLink::find(OpenPort::open(cable).unwrap()).unwrap();
        assert_eq!(l.protocol(), crate::elm::Protocol::Can11At500);
        assert_eq!(
            crate::j1979::vin(&mut l).unwrap().as_deref(),
            Some(crate::sim::VIN)
        );
        let log = log(&sent);
        assert_eq!(&log[..3], ["ati", "ata", "ato6 0 500000 0"]);
        assert!(log.iter().all(|l| !l.starts_with("ato6 256")), "{log:?}");
        assert!(log.contains(&"atf6 3 64 4".to_string()), "{log:?}");
    }

    /// ICA-132: nothing answering on either width still connects (a bench ECM, a module-only session, the ignition off),
    /// on the 11-bit channel `connect` opens, after the two tries at 500 kbit/s and none at 250; the requests fail one by
    /// one as they did.
    #[test]
    fn a_silent_vehicle_still_connects_on_11_bit_and_is_not_tried_at_250_kbit() {
        let (mut cable, sent) = Cable::new(SimCar::new());
        cable.deaf = true;
        cable.accept_250 = true;
        let mut l = PassThruLink::find(OpenPort::open(cable).unwrap()).expect("connects");
        assert_eq!(l.protocol(), crate::elm::Protocol::Can11At500);
        assert!(l.request_to(0x7E0, 0x7E8, &[0x3E, 0x00]).is_err());
        let log = log(&sent);
        assert!(log.contains(&"ato6 256 500000 0".to_string()), "{log:?}");
        let last_open = log.iter().rposition(|l| l.starts_with("ato6")).unwrap();
        assert_eq!(log[last_open], "ato6 0 500000 0", "ends on 11-bit: {log:?}");
        assert!(log.iter().all(|l| !l.contains("250000")), "{log:?}");
    }

    /// ICA-132: 250 kbit/s only when named, with the protocol saying so.
    #[test]
    fn a_named_250_kbit_rate_is_used() {
        let (mut cable, sent) = Cable::new(SimCar::new());
        cable.accept_250 = true;
        let l = PassThruLink::find_at(OpenPort::open(cable).unwrap(), 250_000).unwrap();
        assert_eq!(l.protocol(), crate::elm::Protocol::Can11At250);
        assert!(log(&sent).contains(&"ato6 0 250000 0".to_string()));
        let (cable, _) = Cable::new(SimCar::new());
        let e = PassThruLink::find_at(OpenPort::open(cable).unwrap(), 125_000)
            .err()
            .unwrap();
        assert!(e.to_string().contains("500 or 250"), "{e}");
    }

    /// ICA-132: the block size and separation time for a long answer are set on the ISO 15765 channel (for whole-image
    /// reads later).
    #[test]
    fn flow_control_rates_are_set_on_the_channel() {
        let (cable, sent) = Cable::new(SimCar::new());
        let mut op = OpenPort::open(cable).unwrap();
        op.unchecked = true;
        let mut l = PassThruLink::find(op).unwrap();
        l.set_flow_control_rates(0, 0).unwrap();
        let log = log(&sent);
        assert!(log.contains(&"ats6 30 0".to_string()), "{log:?}");
        assert!(log.contains(&"ats6 31 0".to_string()), "{log:?}");
    }

    /// ICA-133: the cable's sniff mode watches the bus: frames come with the cable's timestamps, the counter's wrap is
    /// carried on, nothing is sent but the setup, and the watch has no way to send (the doctest on `OpenPortWatch`).
    #[test]
    fn a_sniff_watch_sees_frames_with_the_cables_clock() {
        let (mut cable, sent) = Cable::on_bus(SimCar::new());
        // the counter wraps between the second frame and the third
        cable.clock = u32::MAX - 600;
        cable.step = 250;
        cable.chatter.extend([
            (0x2C4, vec![1, 2, 3]),
            (0x18DA_F110, vec![4]),
            (0x2C4, vec![5, 6]),
        ]);
        let mut w = sniff(cable, "/dev/ttyACM0", 500_000).unwrap();
        assert_eq!(w.bitrate(), Some(500_000));
        assert!(w.words().contains("listen only"));
        // (the `at` the caller passes is not what is used: the cable's clock is)
        let a = w.read(Duration::from_millis(50), 123.0).unwrap().unwrap();
        let b = w.read(Duration::from_millis(50), 123.0).unwrap().unwrap();
        let c = w.read(Duration::from_millis(50), 123.0).unwrap().unwrap();
        assert_eq!((a.id, a.ext, a.data.clone()), (0x2C4, false, vec![1, 2, 3]));
        assert_eq!((b.id, b.ext), (0x18DA_F110, true));
        assert_eq!(c.data, [5, 6]);
        assert_eq!((a.at, b.at), (0.0, 0.00025));
        assert!(c.at > b.at && (c.at - 0.0005).abs() < 1e-9, "{}", c.at);
        assert!(w.read(Duration::from_millis(5), 0.0).unwrap().is_none());
        let log = log(&sent);
        assert!(
            log.contains(&"ato5 268437504 500000 0".to_string()),
            "{log:?}"
        );
        assert!(log.iter().all(|l| !l.starts_with("att")), "{log:?}");
        assert!(w.close().is_ok());
    }

    /// ICA-133: a cable that refuses the sniff flag is not watched through, with the reason, and normal mode (which
    /// acknowledges frames) is never tried instead.
    #[test]
    fn a_refused_sniff_flag_stops_with_a_reason() {
        let (mut cable, sent) = Cable::on_bus(SimCar::new());
        cable.refuse_sniff = true;
        let e = sniff(cable, "/dev/ttyACM0", 500_000).err().unwrap();
        let e = e.to_string();
        assert!(
            e.contains("listen-only") && e.contains("does not watch"),
            "{e}"
        );
        assert!(e.contains("invalid flags"), "{e}");
        let log = log(&sent);
        assert!(log.iter().all(|l| !l.starts_with("ato5 2048")), "{log:?}");
        assert!(log.iter().all(|l| !l.starts_with("att")), "{log:?}");
        // and a bit rate nobody gave is not made up
        let (cable, sent) = Cable::on_bus(SimCar::new());
        assert!(sniff(cable, "/dev/ttyACM0", 0).is_err());
        assert!(log_len(&sent) == 0, "nothing was sent");
    }

    fn log_len(sent: &Arc<Mutex<Vec<String>>>) -> usize {
        sent.lock().unwrap().len()
    }

    /// ICA-133: the watch through `connect::watch_openport` takes the bit rate it is given and no other.
    #[test]
    fn the_watch_is_opened_through_the_devices() {
        let (cable, sent) = Cable::on_bus(SimCar::new());
        let cable = Mutex::new(Some(cable));
        let serial = |_: &str, _: u32| -> io::Result<Box<dyn Port>> {
            Ok(Box::new(cable.lock().unwrap().take().unwrap()))
        };
        let can = |_: &str| -> io::Result<(Box<dyn Frames>, Option<u32>)> {
            Err(io::Error::other("no interface here"))
        };
        let devices = crate::connect::Devices {
            can: &can,
            serial: &serial,
            lock: &crate::connect::no_lock,
        };
        let w = crate::connect::watch_openport("/dev/ttyACM0", 250_000, &devices).unwrap();
        assert_eq!(w.bitrate(), Some(250_000));
        assert!(log(&sent).contains(&"ato5 268437504 250000 0".to_string()));
    }

    /// ICA-133: Icarus's ISO-TP over the cable's raw CAN in normal mode: OBD-II, 29-bit IDs and the tire pressure module
    /// behind Toyota's gateway at 750 under its address byte 2A, the voltage from `atr 16`.
    #[test]
    fn a_can_link_over_the_openport_reaches_a_module_behind_750() {
        let (cable, sent) = Cable::on_bus(SimCar::new());
        let mut l = can_link(OpenPort::open(cable).unwrap(), "/dev/ttyACM0", 500_000).unwrap();
        assert_eq!(l.adapter(), "Tactrix OpenPort 2.0 1.17.4877 (500 kbit/s)");
        assert_eq!(l.voltage(), Some(12.6));
        assert_eq!(
            crate::j1979::vin(&mut l).unwrap().as_deref(),
            Some(crate::sim::VIN)
        );
        l.set_ext(Some(0x2A)).unwrap();
        let a = l.request_to(0x750, 0x758, &[0x22, 0x20, 0x21]).unwrap();
        assert_eq!(&a[0].data[..3], &[0x62, 0x20, 0x21], "{a:?}");
        l.set_ext(None).unwrap();
        let log = log(&sent);
        assert!(log.contains(&"ato5 2048 500000 0".to_string()), "{log:?}");
        assert!(
            log.contains(&"atf5 1 0 4".to_string()),
            "pass everything first: {log:?}"
        );
        assert!(log.contains(&"atr 16".to_string()), "{log:?}");
    }

    /// ICA-133: and 29-bit IDs go out as 29-bit frames.
    #[test]
    fn a_can_link_over_the_openport_speaks_29_bit_ids() {
        let (cable, sent) = Cable::on_bus(SimCar::honda());
        let mut l = can_link(OpenPort::open(cable).unwrap(), "/dev/ttyACM0", 500_000).unwrap();
        assert_eq!(l.protocol(), crate::elm::Protocol::Can29At500);
        assert_eq!(
            crate::j1979::vin(&mut l).unwrap().as_deref(),
            Some(crate::sim::HONDA_VIN)
        );
        // 18DB33F1 as a 29-bit frame: the flag on the send
        assert!(
            log(&sent).iter().any(|l| l.starts_with("att5 12 256")),
            "{:?}",
            log(&sent)
        );
    }

    /// ICA-99, ICA-133: a request that changes the vehicle is refused before any frame when the vehicle is Read-Only.
    #[test]
    fn a_read_only_vehicle_is_never_changed_through_the_raw_can_link() {
        let (cable, _) = Cable::on_bus(SimCar::new());
        let wrote = cable.wrote.clone();
        let mut l = can_link(OpenPort::open(cable).unwrap(), "/dev/ttyACM0", 500_000).unwrap();
        let before = wrote.lock().unwrap().len();
        crate::lock::switch_for_test(&[crate::sim::VIN]);
        let r = l.request(&[0x04]);
        let r2 = l.request_to(0x7E0, 0x7E8, &[0x2E, 0xA0, 0x01, 0x00]);
        crate::lock::switch_for_test(&[]);
        assert!(matches!(r, Err(ObdError::ReadOnly(_))), "{r:?}");
        assert!(matches!(r2, Err(ObdError::ReadOnly(_))), "{r2:?}");
        // (the Read-Only check reads the vehicle's VIN, 09 02: reads go; the clear and the write never reached the bus)
        let wrote = wrote.lock().unwrap().clone();
        assert!(!wrote.is_empty());
        assert!(
            wrote.iter().all(|(_, d)| d[1] != 0x04 && d[1] != 0x2E),
            "{wrote:?}"
        );
        // by their whole frames too: neither the clear (single frame 01 04) nor the write (04 2E A0 01 00) went out
        assert!(
            wrote.iter().all(|(_, d)| !d.starts_with(&[0x01, 0x04])
                && !d.starts_with(&[0x04, 0x2E, 0xA0, 0x01, 0x00])),
            "{wrote:?}"
        );
        // since the switch went to Read-Only only the VIN read (02 09 02) and flow control (30..) left, both before
        // either refusal came back: the two requests themselves sent nothing
        let since = &wrote[before..];
        assert!(
            since
                .iter()
                .all(|(_, d)| d.starts_with(&[0x02, 0x09, 0x02]) || d[0] >> 4 == 3),
            "{since:?}"
        );
    }

    /// A transcript of a session as the cable's serial line carried it, played back: Icarus must send exactly these lines
    /// (the binary that follows a line is counted, not compared), and what the cable said comes back as it said it.
    struct Recorded {
        /// (a line Icarus sends, the bytes of binary after it, what the cable answers).
        steps: VecDeque<(&'static str, usize, Vec<u8>)>,
        out: VecDeque<u8>,
        /// What the cable says after the last step, unasked.
        tail: Vec<u8>,
    }

    impl Port for Recorded {
        fn send(&mut self, data: &[u8]) -> io::Result<()> {
            let mut rest = data;
            while let Some(end) = rest.windows(2).position(|w| w == b"\r\n") {
                let line = String::from_utf8_lossy(&rest[..end]).to_string();
                rest = &rest[end + 2..];
                if line.is_empty() {
                    continue;
                }
                // (dropping the cable says `atz`, unanswered)
                if self.steps.is_empty() && line == "atz" {
                    continue;
                }
                let (want, binary, reply) = self
                    .steps
                    .pop_front()
                    .unwrap_or_else(|| panic!("a line the session never had: {line}"));
                assert_eq!(line, want, "the session sends these lines");
                rest = &rest[binary.min(rest.len())..];
                self.out.extend(reply);
                if self.steps.is_empty() {
                    self.out.extend(std::mem::take(&mut self.tail));
                }
            }
            Ok(())
        }

        fn recv(&mut self, buf: &mut [u8], _timeout: Duration) -> io::Result<usize> {
            let n = self.out.len().min(7).min(buf.len());
            for (i, b) in self.out.drain(..n).enumerate() {
                buf[i] = b;
            }
            Ok(n)
        }
    }

    /// ICA-133: a recorded serial session replays: the lines Icarus sends are the session's, and the frames the cable gave
    /// are read with their timestamps, 29-bit IDs included.
    #[test]
    fn a_recorded_serial_session_replays() {
        let mut tail = packet(
            5,
            0x00,
            &[
                &[0, 0, 0x27, 0x10][..],
                &0x2C4u32.to_be_bytes(),
                &[0xAA, 0xBB],
            ]
            .concat(),
        );
        tail.extend(packet(
            5,
            0x00,
            &[
                &[0, 0, 0x4E, 0x20][..],
                &0x18DA_F110u32.to_be_bytes(),
                &[0x03, 0x41, 0x0D, 0x2A],
            ]
            .concat(),
        ));
        let session = Recorded {
            steps: VecDeque::from([
                ("ati", 0, b"ari main code version : 1.17.4877\r\n".to_vec()),
                ("ata", 0, b"aro\r\n".to_vec()),
                ("ato5 268437504 500000 0", 0, b"aro\r\n".to_vec()),
                ("atf5 1 0 4", 8, b"arf5 1\r\n".to_vec()),
                ("atf5 1 256 4", 8, b"arf5 2\r\n".to_vec()),
            ]),
            out: b"noise before\r\n".iter().copied().collect(),
            tail,
        };
        let mut w = sniff(session, "/dev/ttyACM0", 500_000).unwrap();
        let a = w.read(Duration::from_millis(20), 0.0).unwrap().unwrap();
        assert_eq!((a.id, a.data, a.at), (0x2C4, vec![0xAA, 0xBB], 0.0));
        let b = w.read(Duration::from_millis(20), 0.0).unwrap().unwrap();
        assert_eq!((b.id, b.ext, b.at), (0x18DA_F110, true, 0.010));
        assert_eq!(b.data, [0x03, 0x41, 0x0D, 0x2A]);
    }

    /// ICA-132 (ISO15765_ADDR_TYPE): a module behind a gateway by extended addressing over PassThruLink: the filter and the
    /// message carry the address byte, and the answer's is taken off.
    #[test]
    fn extended_addressing_over_a_passthru_link() {
        let (cable, sent) = Cable::new(SimCar::new());
        let mut l = PassThruLink::connect(OpenPort::open(cable).unwrap()).unwrap();
        l.set_ext(Some(0x2A)).unwrap();
        let a = l.request_to(0x750, 0x758, &[0x22, 0x20, 0x21]).unwrap();
        assert_eq!(a[0].from, "758");
        assert_eq!(&a[0].data[..3], &[0x62, 0x20, 0x21], "{a:?}");
        let log = log(&sent);
        // filter: mask, pattern and flow control each with the address byte (5 bytes); message: ID, address, 3 bytes
        assert!(log.contains(&"atf6 3 192 5".to_string()), "{log:?}");
        assert!(log.contains(&"att6 8 192".to_string()), "{log:?}");
        l.set_ext(None).unwrap();
    }

    /// ICA-305: a BMW's engine computer (6F1.12), a value in one frame and one in several, over the OpenPort, by its own ISO-TP and by Icarus's.
    #[test]
    fn a_bmw_engine_is_read_over_the_openport() {
        let (cable, _) = Cable::new(SimCar::bmw());
        let mut l = PassThruLink::connect(OpenPort::open(cable).unwrap()).unwrap();
        crate::sim::reads_as_a_bmw(&mut l);
        let (cable, _) = Cable::on_bus(SimCar::bmw());
        let mut l = can_link(OpenPort::open(cable).unwrap(), "/dev/ttyACM0", 500_000).unwrap();
        crate::sim::reads_as_a_bmw(&mut l);
    }
}
