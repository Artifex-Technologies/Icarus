//! CAN FD frames and ISO-TP on them (ICA-190): the frame lengths a CAN FD frame can have, and ISO 15765-2:2016's single,
//! first and consecutive frames for frames longer than eight bytes, written from the standard's description and
//! Linux's `linux/can.h`. A frame is carried in `bus::Frame` with more than eight data bytes: a classic frame never has
//! more, so the length says it is an FD frame (`is_fd_len`).
//!
//! What changes from classic ISO-TP when a frame holds up to 64 bytes:
//! - a single frame of 8 bytes or more (up to `dl - 2`, 62 on a 64-byte frame) starts `00 LL` (the escape: a zero in the
//!   length nibble, the length in the second byte); up to 7 bytes it is the classic `0L` form;
//! - a first frame carries `dl - 2` data bytes after `1H LL` (12-bit length), and a message over 4095 bytes uses the
//!   escape `10 00` and a 32-bit length, `dl - 6` data bytes after it;
//! - a consecutive frame carries `dl - 1` bytes after its `2N` byte;
//! - a frame is as long as one of the lengths the data length code allows (8, 12, 16, 20, 24, 32, 48, 64), so a short last
//!   frame is padded up to the next of them.

use std::collections::BTreeMap;

/// The most data bytes in a CAN FD frame.
pub const FD_MAX: usize = 64;
/// The size of the kernel's `struct canfd_frame`: ID, length, flags, two reserved bytes, 64 data bytes. An interface that
/// carries them has this MTU (a classic one, 16).
pub const FD_MTU: usize = 72;
/// The longest message a 12-bit first frame announces.
const MAX_SHORT: usize = 4095;

/// The data length a CAN FD data length code (0-15) stands for: 0-8 as they are, then 12, 16, 20, 24, 32, 48, 64.
pub fn dlc_to_len(dlc: u8) -> usize {
    match dlc {
        0..=8 => dlc as usize,
        9 => 12,
        10 => 16,
        11 => 20,
        12 => 24,
        13 => 32,
        14 => 48,
        _ => 64,
    }
}

/// The smallest data length code whose frame holds `len` bytes; None past 64.
pub fn len_to_dlc(len: usize) -> Option<u8> {
    (0..=15u8).find(|d| dlc_to_len(*d) >= len)
}

/// The length a frame of `len` data bytes is padded up to (8 at least, as ISO 15765-4 fills every frame); None past 64.
pub fn padded_len(len: usize) -> Option<usize> {
    len_to_dlc(len.max(8)).map(dlc_to_len)
}

/// Whether a frame of `len` data bytes is a CAN FD frame: only those carry more than eight.
pub fn is_fd_len(len: usize) -> bool {
    len > 8
}

/// The single frame holding all of `data` on frames of `dl` bytes (`ext`: an address byte goes in front, taking one), or
/// None when it does not fit one.
pub fn single(data: &[u8], dl: usize, ext: bool) -> Option<Vec<u8>> {
    let x = usize::from(ext);
    if !data.is_empty() && data.len() + 1 + x <= 8 {
        Some([&[data.len() as u8][..], data].concat())
    } else if dl > 8 && data.len() + 2 + x <= dl.min(FD_MAX) && data.len() <= 0xFF {
        Some([&[0x00, data.len() as u8][..], data].concat())
    } else {
        None
    }
}

/// The first frame of `data` (longer than one frame holds) on frames of `dl` bytes, and how many bytes of it went in.
/// None for a message the frame size cannot announce (past 4095 bytes on classic frames).
pub fn first(data: &[u8], dl: usize, ext: bool) -> Option<(Vec<u8>, usize)> {
    let cap = dl.min(FD_MAX) - usize::from(ext);
    if data.len() <= MAX_SHORT {
        let take = (cap - 2).min(data.len());
        let head = [0x10 | (data.len() >> 8) as u8, data.len() as u8];
        Some(([&head[..], &data[..take]].concat(), take))
    } else if dl > 8 && cap > 6 && u32::try_from(data.len()).is_ok() {
        let take = (cap - 6).min(data.len());
        let n = (data.len() as u32).to_be_bytes();
        let head = [0x10, 0x00, n[0], n[1], n[2], n[3]];
        Some(([&head[..], &data[..take]].concat(), take))
    } else {
        None
    }
}

/// The consecutive frame numbered `seq` (0-15) carrying the start of `rest`, and how many bytes went in.
pub fn consecutive(seq: u8, rest: &[u8], dl: usize, ext: bool) -> (Vec<u8>, usize) {
    let cap = dl.min(FD_MAX) - usize::from(ext);
    let take = (cap - 1).min(rest.len());
    ([&[0x20 | (seq & 0x0F)][..], &rest[..take]].concat(), take)
}

/// What one frame's ISO-TP bytes are, by its first byte: the parts `Reassembler` works from.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Part<'a> {
    Single(&'a [u8]),
    First { len: usize, data: &'a [u8] },
    Consecutive { seq: u8, data: &'a [u8] },
    Flow,
}

fn part(b: &[u8]) -> Result<Part<'_>, &'static str> {
    let pci = *b.first().ok_or("an empty frame")?;
    match pci >> 4 {
        0 => {
            let (n, at) = if pci & 0x0F == 0 && b.len() > 8 {
                (*b.get(1).ok_or("a cut single frame")? as usize, 2)
            } else {
                ((pci & 0x0F) as usize, 1)
            };
            if n == 0 || (at == 1 && n > 7) || b.len() < at + n {
                return Err("a single frame whose length does not fit");
            }
            Ok(Part::Single(&b[at..at + n]))
        }
        1 => {
            let n12 = ((pci as usize & 0x0F) << 8) | *b.get(1).ok_or("a cut first frame")? as usize;
            let (len, at) = if n12 == 0 && b.len() > 8 {
                let n = b.get(2..6).ok_or("a cut first frame")?;
                (u32::from_be_bytes([n[0], n[1], n[2], n[3]]) as usize, 6)
            } else {
                (n12, 2)
            };
            if len <= 7 || len > MAX_LEN {
                return Err("a first frame whose length does not fit");
            }
            Ok(Part::First {
                len,
                data: &b[at..],
            })
        }
        2 => Ok(Part::Consecutive {
            seq: pci & 0x0F,
            data: &b[1..],
        }),
        3 => Ok(Part::Flow),
        _ => Err("not an ISO-TP frame"),
    }
}

/// What a frame did to the messages being put together.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fed {
    Message(Vec<u8>),
    Partial,
    FlowControl,
    /// The frame does not fit (the message it belonged to is dropped).
    Broken(&'static str),
}

/// The longest message taken in (the classic limit is 4095; a bus watch must not grow without bound on a hostile length).
pub const MAX_LEN: usize = 64 * 1024;
/// A message left open this long is dropped.
const STALE: std::time::Duration = std::time::Duration::from_secs(5);
/// Most messages open at once; the oldest goes first.
const MAX_OPEN: usize = 64;

struct Open {
    at: std::time::Instant,
    buf: Vec<u8>,
    len: usize,
    next: u8,
}

/// Puts ISO-TP messages together from classic and FD frames, one message per key (usually the CAN ID).
pub struct Reassembler<K: Ord> {
    open: BTreeMap<K, Open>,
}

impl<K: Ord> Default for Reassembler<K> {
    fn default() -> Self {
        Reassembler {
            open: BTreeMap::new(),
        }
    }
}

impl<K: Ord + Clone> Reassembler<K> {
    /// Whether a message from `key` is part way through.
    pub fn is_open(&self, key: &K) -> bool {
        self.open.contains_key(key)
    }

    /// Drops messages left open longer than `age` before `now`.
    fn forget_stale(&mut self, now: std::time::Instant, age: std::time::Duration) {
        self.open.retain(|_, o| now.duration_since(o.at) < age);
    }

    /// How many messages are part way through.
    pub fn open_count(&self) -> usize {
        self.open.len()
    }

    /// One frame's bytes (the data field, padding included) from `key`.
    pub fn feed(&mut self, key: K, b: &[u8]) -> Fed {
        match part(b) {
            Err(why) => {
                self.open.remove(&key);
                Fed::Broken(why)
            }
            Ok(Part::Flow) => Fed::FlowControl,
            Ok(Part::Single(m)) => {
                self.open.remove(&key);
                Fed::Message(m.to_vec())
            }
            Ok(Part::First { len, data }) => {
                let take = data.len().min(len);
                self.forget_stale(std::time::Instant::now(), STALE);
                if !self.open.contains_key(&key) && self.open.len() >= MAX_OPEN {
                    let oldest = self
                        .open
                        .iter()
                        .min_by_key(|(_, o)| o.at)
                        .map(|(k, _)| k.clone());
                    if let Some(k) = oldest {
                        self.open.remove(&k);
                    }
                }
                self.open.insert(
                    key,
                    Open {
                        at: std::time::Instant::now(),
                        buf: data[..take].to_vec(),
                        len,
                        next: 1,
                    },
                );
                Fed::Partial
            }
            Ok(Part::Consecutive { seq, data }) => {
                let Some(o) = self.open.get_mut(&key) else {
                    return Fed::Broken("a frame of a message that never started");
                };
                if seq != o.next {
                    self.open.remove(&key);
                    return Fed::Broken("a frame was lost or repeated");
                }
                o.next = (o.next + 1) & 0x0F;
                let take = data.len().min(o.len - o.buf.len());
                o.buf.extend_from_slice(&data[..take]);
                if o.buf.len() >= o.len {
                    return match self.open.remove(&key) {
                        Some(o) => Fed::Message(o.buf),
                        None => Fed::Partial,
                    };
                }
                Fed::Partial
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_huge_first_frame_length_is_refused_and_open_messages_are_bounded() {
        let mut r: Reassembler<u32> = Reassembler::default();
        let mut huge = vec![0x10, 0x00, 0xFF, 0xFF, 0xFF, 0xFF];
        huge.resize(12, 0);
        assert!(matches!(r.feed(1, &huge), Fed::Broken(_)));
        assert!(!r.is_open(&1));
        let mut ok = vec![0x10, 0x00, 0x00, 0x00, 0x10, 0x00];
        ok.resize(12, 0);
        assert_eq!(r.feed(1, &ok), Fed::Partial);
        for k in 0..500u32 {
            r.feed(k, &ok);
        }
        assert!(r.open_count() <= MAX_OPEN);
        r.forget_stale(
            std::time::Instant::now() + std::time::Duration::from_secs(60),
            STALE,
        );
        assert_eq!(r.open_count(), 0);
    }

    #[test]
    fn the_length_codes() {
        let lens: Vec<usize> = (0..=15).map(dlc_to_len).collect();
        assert_eq!(
            lens,
            [0, 1, 2, 3, 4, 5, 6, 7, 8, 12, 16, 20, 24, 32, 48, 64]
        );
        assert_eq!(len_to_dlc(9), Some(9));
        assert_eq!(len_to_dlc(13), Some(10));
        assert_eq!(len_to_dlc(64), Some(15));
        assert_eq!(len_to_dlc(65), None);
        assert_eq!(padded_len(3), Some(8));
        assert_eq!(padded_len(25), Some(32));
        assert_eq!(padded_len(49), Some(64));
        assert!(is_fd_len(12) && !is_fd_len(8));
    }

    #[test]
    fn single_frames_of_both_forms() {
        assert_eq!(single(&[1, 2, 3], 64, false), Some(vec![3, 1, 2, 3]));
        assert_eq!(single(&[0; 7], 64, false).unwrap()[0], 7);
        let eight = single(&[9; 8], 64, false).unwrap();
        assert_eq!(&eight[..2], &[0x00, 8], "from 8 bytes the escape form");
        assert_eq!(single(&[1; 62], 64, false).unwrap().len(), 64);
        assert_eq!(single(&[1; 63], 64, false), None);
        assert_eq!(single(&[1; 61], 64, true).unwrap().len(), 63);
        assert_eq!(single(&[1; 62], 64, true), None);
        assert_eq!(single(&[1; 8], 8, false), None, "classic frames: 7 at most");
    }

    #[test]
    fn first_and_consecutive_frames() {
        let msg: Vec<u8> = (0..4000).map(|i| i as u8).collect();
        let (ff, n) = first(&msg, 64, false).unwrap();
        assert_eq!((ff.len(), n), (64, 62));
        assert_eq!(&ff[..2], &[0x1F, 0xA0]);
        let (cf, n) = consecutive(1, &msg[62..], 64, false);
        assert_eq!((cf.len(), n, cf[0]), (64, 63, 0x21));
        // past 4095 the escape and a 32-bit length
        let big = vec![0u8; 5000];
        let (ff, n) = first(&big, 64, false).unwrap();
        assert_eq!(&ff[..6], &[0x10, 0x00, 0, 0, 0x13, 0x88]);
        assert_eq!((ff.len(), n), (64, 58));
        assert_eq!(first(&big, 8, false), None, "classic frames cannot");
    }

    #[test]
    fn messages_go_out_and_come_back_in_whole() {
        for (len, dl, ext) in [
            (62, 64, false),
            (4000, 64, false),
            (5000, 64, true),
            (300, 12, false),
            (20, 8, false),
        ] {
            let msg: Vec<u8> = (0..len).map(|i| (i * 7) as u8).collect();
            let mut r = Reassembler::default();
            let mut frames = Vec::new();
            match single(&msg, dl, ext) {
                Some(f) => frames.push(f),
                None => {
                    let (ff, mut at) = first(&msg, dl, ext).unwrap();
                    frames.push(ff);
                    let mut seq = 1;
                    while at < msg.len() {
                        let (cf, n) = consecutive(seq, &msg[at..], dl, ext);
                        frames.push(cf);
                        (at, seq) = (at + n, (seq + 1) & 0x0F);
                    }
                }
            }
            let mut got = None;
            for f in frames {
                // on the wire: the address byte (if any), the ISO-TP bytes, then padding to a length a frame can have
                let mut wire: Vec<u8> = ext.then_some(0x5A).into_iter().chain(f).collect();
                wire.resize(padded_len(wire.len()).unwrap(), 0xAA);
                assert!(wire.len() <= dl);
                let f = if ext { &wire[1..] } else { &wire[..] };
                if let Fed::Message(m) = r.feed(1u32, f) {
                    got = Some(m);
                }
            }
            assert_eq!(got.as_deref(), Some(&msg[..]), "{len} bytes on {dl}");
        }
    }

    #[test]
    fn a_frame_lost_breaks_the_message() {
        let mut r = Reassembler::default();
        let msg = vec![5u8; 200];
        let (ff, at) = first(&msg, 64, false).unwrap();
        assert_eq!(r.feed(7u32, &ff), Fed::Partial);
        assert!(r.is_open(&7));
        let (_, n) = consecutive(1, &msg[at..], 64, false);
        let (cf3, _) = consecutive(3, &msg[at + n..], 64, false);
        assert!(matches!(r.feed(7, &cf3), Fed::Broken(_)));
        assert!(!r.is_open(&7));
        assert!(matches!(r.feed(7, &cf3), Fed::Broken(_)));
        assert_eq!(r.feed(7, &[0x30, 0, 0]), Fed::FlowControl);
    }
}
