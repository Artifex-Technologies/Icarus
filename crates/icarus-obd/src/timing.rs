//! A module's declared timing (ICA-152): the P2 and P2* it gives in a positive answer to a diagnostic session control
//! request (ISO 14229-2: `50 xx P2hi P2lo P2*hi P2*lo`, P2 in 1 ms units, P2* in 10 ms units), and how long a tester waits
//! for the answer after a module said "response pending" (7F xx 78). With no record, 5 s, as before.
//!
//! Nothing here sends a frame. The links (`canlink::CanLink::note_session_answer`, `passthru::PassThruLink::
//! note_session_answer`) and the flash loop (`flash`) read the record through it.

use std::time::Duration;

/// The wait after a pending answer when the module declared nothing (what every link used before ICA-152).
pub const DEFAULT_PENDING: Duration = Duration::from_secs(5);

/// P2 and P2* as a module declared them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionTimes {
    /// The longest the module takes to start answering.
    pub p2: Duration,
    /// The longest it takes after a "response pending", each time.
    pub p2_star: Duration,
}

impl SessionTimes {
    /// ISO 14229-2's defaults: P2 50 ms (`00 32`), P2* 5 s (`01 F4`).
    pub const DEFAULT: SessionTimes = SessionTimes {
        p2: Duration::from_millis(50),
        p2_star: Duration::from_millis(5000),
    };

    /// The record in a positive answer to `10 xx`: `50 xx` and four bytes at least. A shorter answer (a module that gives
    /// none) and anything but a `50` answer give None.
    pub fn from_session_answer(answer: &[u8]) -> Option<SessionTimes> {
        match answer {
            [0x50, _, a, b, c, d, ..] => Some(SessionTimes {
                p2: Duration::from_millis(u64::from(u16::from_be_bytes([*a, *b]))),
                p2_star: Duration::from_millis(10 * u64::from(u16::from_be_bytes([*c, *d]))),
            }),
            _ => None,
        }
    }

    /// The four record bytes (P2 in milliseconds, P2* in 10 ms units, each saturating at 65535).
    pub fn record(self) -> [u8; 4] {
        let p2 = u16::try_from(self.p2.as_millis()).unwrap_or(u16::MAX);
        let star = u16::try_from(self.p2_star.as_millis() / 10).unwrap_or(u16::MAX);
        let (a, c) = (p2.to_be_bytes(), star.to_be_bytes());
        [a[0], a[1], c[0], c[1]]
    }
}

/// How a tester turns a declared P2* into a wait.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Policy {
    /// Added to P2*, for the link's own delays.
    pub margin: Duration,
    /// The longest wait ever taken from a module's word (a module declaring an hour is not waited on for one).
    pub cap: Duration,
    /// The wait when no record was given.
    pub fallback: Duration,
    /// A test's scale: every wait is multiplied by it (1.0 in a real run).
    pub scale: f64,
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            margin: Duration::from_millis(250),
            cap: Duration::from_secs(60),
            fallback: DEFAULT_PENDING,
            scale: 1.0,
        }
    }
}

impl Policy {
    /// The wait after "response pending": P2* plus the margin, at most the cap; without a record, the fallback.
    pub fn pending(&self, times: Option<SessionTimes>) -> Duration {
        let d = match times {
            Some(t) => (t.p2_star + self.margin).min(self.cap),
            None => self.fallback,
        };
        d.mul_f64(self.scale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_record_is_read_from_a_six_byte_answer() {
        let t = SessionTimes::from_session_answer(&[0x50, 0x03, 0x00, 0x32, 0x01, 0xF4]).unwrap();
        assert_eq!(t, SessionTimes::DEFAULT);
        assert_eq!(t.record(), [0x00, 0x32, 0x01, 0xF4]);
        let ten = SessionTimes::from_session_answer(&[0x50, 0x03, 0x00, 0x32, 0x03, 0xE8]).unwrap();
        assert_eq!(ten.p2_star, Duration::from_secs(10));
    }

    #[test]
    fn an_answer_without_the_record_gives_none_and_the_wait_is_five_seconds() {
        assert_eq!(SessionTimes::from_session_answer(&[0x50, 0x03]), None);
        assert_eq!(
            SessionTimes::from_session_answer(&[0x50, 0x03, 0, 0x32]),
            None
        );
        assert_eq!(SessionTimes::from_session_answer(&[0x7F, 0x10, 0x78]), None);
        assert_eq!(SessionTimes::from_session_answer(&[]), None);
        assert_eq!(Policy::default().pending(None), DEFAULT_PENDING);
    }

    #[test]
    fn the_wait_is_p2_star_plus_a_margin_and_capped() {
        let p = Policy::default();
        let ten = SessionTimes {
            p2: Duration::from_millis(50),
            p2_star: Duration::from_secs(10),
        };
        assert_eq!(p.pending(Some(ten)), Duration::from_millis(10_250));
        let hour = SessionTimes {
            p2: Duration::from_millis(50),
            p2_star: Duration::from_secs(3600),
        };
        assert_eq!(p.pending(Some(hour)), p.cap);
        let scaled = Policy { scale: 0.01, ..p };
        assert_eq!(scaled.pending(Some(ten)), Duration::from_micros(102_500));
    }
}
