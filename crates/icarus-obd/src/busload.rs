//! How busy a bus is (ICA-248): bus load from the frames seen, their bit lengths and the bit rate, and frames a second.
//! Only counts what was watched; nothing is sent.

use crate::bus::Frame;
use std::collections::VecDeque;

/// The seconds the load and the frame rate are averaged over.
pub const WINDOW_S: f64 = 1.0;

/// The bits one classical CAN data frame takes on the wire: the fields (47 for an 11-bit ID, 67 for a 29-bit one, with the
/// 3 bits of interframe space, plus 8 per data byte) and the stuff bits at their worst (one after every 5 equal bits in
/// the stuffed part). The real load is at or under it (by up to about a fifth). Only data frames are counted: SocketCAN
/// does not hand over remote and error frames, so a bus's load from it leaves them out.
pub fn frame_bits(ext: bool, len: usize) -> u32 {
    let len = len.min(8) as u32;
    let (fixed, stuffed) = if ext { (67, 54) } else { (47, 34) };
    fixed + 8 * len + (stuffed + 8 * len - 1) / 4
}

/// The load and frame rate over the last `WINDOW_S` seconds of a watch.
#[derive(Clone, Debug, Default)]
pub struct LoadMeter {
    /// The bus's bit rate when known (bit/s).
    pub bitrate: Option<u32>,
    seen: VecDeque<(f64, u32)>,
}

impl LoadMeter {
    pub fn add(&mut self, f: &Frame) {
        self.seen.push_back((f.at, frame_bits(f.ext, f.data.len())));
        while self
            .seen
            .front()
            .is_some_and(|(t, _)| f.at - t > WINDOW_S * 4.0)
        {
            self.seen.pop_front();
        }
    }

    fn recent(&self, now: f64) -> impl Iterator<Item = &(f64, u32)> {
        self.seen
            .iter()
            .filter(move |(t, _)| now - t <= WINDOW_S && *t <= now)
    }

    /// Frames a second, over the window (the watch's first second counts over the time passed).
    pub fn frames_per_second(&self, now: f64) -> f64 {
        self.recent(now).count() as f64 / now.clamp(0.001, WINDOW_S)
    }

    /// The percent of the bus's capacity the frames took, None until the bit rate is known.
    pub fn percent(&self, now: f64) -> Option<f64> {
        let rate = self.bitrate.filter(|r| *r > 0)? as f64;
        let bits: u32 = self.recent(now).map(|(_, b)| *b).sum();
        Some((bits as f64 / (rate * now.clamp(0.001, WINDOW_S)) * 100.0).min(100.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_lengths_follow_the_format() {
        // 8 data bytes, 11-bit ID: 47 + 64 + 24 stuff bits at the worst
        assert_eq!(frame_bits(false, 8), 135);
        assert_eq!(frame_bits(true, 8), 67 + 64 + 29);
        assert!(frame_bits(false, 0) < frame_bits(false, 1));
    }

    /// A simulated bus: 100 frames a second of 8 bytes at 500 kbit/s is 100 * 135 / 500000 = 2.7 percent, and the
    /// rate and percent follow when the traffic doubles.
    #[test]
    fn load_follows_the_traffic_on_a_simulated_bus() {
        let mut m = LoadMeter {
            bitrate: Some(500_000),
            ..Default::default()
        };
        let send = |m: &mut LoadMeter, from: f64, n: usize, per_s: f64| {
            for i in 0..n {
                m.add(&Frame {
                    id: 0x100,
                    ext: false,
                    data: vec![0; 8],
                    at: from + i as f64 / per_s,
                });
            }
        };
        send(&mut m, 0.0, 200, 100.0);
        let (fps, pct) = (m.frames_per_second(1.99), m.percent(1.99).unwrap());
        assert!((fps - 100.0).abs() < 2.0, "{fps}");
        // the worst-case stuffing is assumed, so this is an upper bound (about 2.2 with none)
        assert!((pct - 2.7).abs() < 0.1, "{pct}");
        // from 2 s on, 200 frames a second
        send(&mut m, 2.0, 400, 200.0);
        let (fps, pct) = (m.frames_per_second(3.99), m.percent(3.99).unwrap());
        assert!((fps - 200.0).abs() < 3.0, "{fps}");
        assert!((pct - 5.4).abs() < 0.2, "{pct}");
        // nothing for a while: idle
        assert_eq!(m.frames_per_second(9.0), 0.0);
        assert_eq!(m.percent(9.0), Some(0.0));
    }

    #[test]
    fn no_bit_rate_no_percent_and_a_full_bus_is_capped() {
        let mut m = LoadMeter::default();
        let f = |at| Frame {
            id: 1,
            ext: true,
            data: vec![0; 8],
            at,
        };
        m.add(&f(0.5));
        assert_eq!(m.percent(1.0), None);
        m.bitrate = Some(100);
        assert_eq!(m.percent(1.0), Some(100.0));
    }
}
