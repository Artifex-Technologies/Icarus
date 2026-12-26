//! What limited the vehicle in a recorded drive (ICA-115): each stretch where the pedal was held open and the engine
//! computer held the engine back, with what it looks like, when it was, and the readings that say so. A verdict is always
//! "looks like": one recording shows what happened, not why. Nothing is named without a sign of the engine being held
//! back; a flat speed or a flat engine speed alone never is (a grade held at full throttle is all the engine had).
//!
//! The signs, all with the pedal `PEDAL_OPEN` points or more above its rest reading in the same recording:
//!
//! - **the throttle held back**: its rise above its own rest reading is `THROTTLE_SHARE` of the pedal's rise or less;
//! - **a cut**: timing falling `TIMING_DROP` degrees or more between two readings while the pedal went no further down
//!   and engine speed did not jump (a downshift), or fuel cut as the full-throttle summary (`wot`) counts it: a front
//!   wide-band sensor at `FUEL_CUT_LAMBDA` or more, or commanded lambda under `FUEL_CUT_COMMANDED`;
//! - **a bounce** (the rev limit only): engine speed falling `REV_BOUNCE` rpm or more and coming back.
//!
//! What they are taken for:
//!
//! - **the rev limit**: engine speed at this recording's highest (`REV_FLOOR` or more), flat (under `REV_CLIMB` rpm a
//!   second either way) over `REV_READINGS` readings and `REV_HOLD_S` or more, with a bounce, cuts, or the throttle held
//!   back. A pull that passes through on its way to a shift, a slow climb that ends with a lift, and a grade held at
//!   high engine speed show none of them;
//! - **the vehicle speed limiter**: the signs at this recording's highest road speed (within `SPEED_ZONE_KMH`, so a
//!   limiter that hunts a few mph is one stretch; `SPEED_MIN_KMH` or more) over `SPEED_READINGS` readings and
//!   `SPEED_HOLD_S` or more. A limiter caps the speed, so the same signs at a lower speed are not it;
//! - **the throttle held back** anywhere else, over `THROTTLE_READINGS` readings and `THROTTLE_HOLD_S` or more:
//!   traction or stability control, torque management, a fault mode. The recording does not say which.
//!
//! A recording's rows may be a twentieth of a second apart or more than a second (the adapter sets the pace), so every
//! rule asks for a count of readings as well as a time, and an empty result says how long a limit would have had to
//! last to show at this recording's pace: a shorter touch falls between the rows. The speed is the vehicle's own
//! (PID 0D), which the dash needle may not match. The full-throttle summary (`wot`, ICA-114) reads the same drive for
//! another question (lambda against commanded at full throttle) and sets its fuel-cut rows apart; "pedal held open"
//! here is less than its full throttle, so a limit may be named in a drive it finds no full-throttle stretch in. A diesel's rev limit under `REV_FLOOR` is not named. For recordings
//! of closed-course or otherwise lawful runs; offline, only the file is read.

use super::Series;

/// The pedal counts as held open this many points above its rest reading (its lowest in the recording).
pub const PEDAL_OPEN: f64 = 30.0;
/// The throttle is held back when its rise above its rest reading is this share of the pedal's rise or less.
pub const THROTTLE_SHARE: f64 = 1.0 / 3.0;
/// The throttle counts as a stretch's sign when this share of the stretch's readings or more have it held back (a
/// limiter that hunts opens it again half the time; a shift's torque reduction is a reading or two).
pub const HELD_SHARE: f64 = 1.0 / 3.0;
/// The speed limiter: road speed within this of the recording's highest (km/h; 5 mph), which is `SPEED_MIN_KMH`
/// (31 mph) or more, with the signs over `SPEED_READINGS` readings and `SPEED_HOLD_S` or more.
pub const SPEED_ZONE_KMH: f64 = 8.0;
pub const SPEED_MIN_KMH: f64 = 50.0;
pub const SPEED_HOLD_S: f64 = 1.0;
pub const SPEED_READINGS: usize = 2;
/// The rev limit: engine speed of `REV_FLOOR` or more, within `REV_ZONE` of the recording's highest (a limiter that
/// cuts bounces a few hundred rpm), reaching within `REV_NEAR_TOP` of it; counted from the first reading within
/// `REV_NEAR` of the stretch's own highest to the last, over `REV_READINGS` readings and `REV_HOLD_S` or more.
pub const REV_FLOOR: f64 = 5000.0;
pub const REV_ZONE: f64 = 600.0;
pub const REV_NEAR_TOP: f64 = 300.0;
pub const REV_NEAR: f64 = 200.0;
pub const REV_HOLD_S: f64 = 1.0;
pub const REV_READINGS: usize = 4;
/// Still climbing (or falling): the line fitted through those readings rises this many rpm a second or more.
pub const REV_CLIMB: f64 = 100.0;
/// A bounce: engine speed falls this much (rpm) from where it was and comes back up by as much.
pub const REV_BOUNCE: f64 = 100.0;
/// The throttle held back away from a named limit: over this many readings with it held, and this long.
pub const THROTTLE_HOLD_S: f64 = 2.0;
pub const THROTTLE_READINGS: usize = 3;
/// Fuel cut is what the full-throttle summary counts as fuel cut (`wot::FUEL_CUT_LAMBDA`, `wot::FUEL_CUT_COMMANDED`):
/// a front wide-band sensor at lambda 1.5 or more, or commanded lambda under 0.6. One rule for both, so a row that
/// summary sets apart as "in fuel cut (a limiter)" is a cut here, and the two never say different things of one row.
pub use super::wot::{FUEL_CUT_COMMANDED, FUEL_CUT_LAMBDA};
/// A timing drop of this many degrees or more between two readings (as `drivelog::summarize` counts them), with the
/// pedal no more than `PEDAL_SAME` points further down and engine speed no more than `RPM_JUMP` higher.
pub const TIMING_DROP: f64 = 4.0;
pub const PEDAL_SAME: f64 = 2.0;
pub const RPM_JUMP: f64 = 300.0;
/// Cuts are a stretch's sign when `CUTS_MIN` readings or more show one and they keep coming: `CUTS_A_SECOND` or more
/// over the stretch, or `CUT_SHARE` of its readings (two timing drops a minute apart are the engine's own map, or knock).
/// At the rev limit, already flat at the recording's highest, `REV_CUTS` readings are enough.
pub const CUTS_MIN: usize = 3;
pub const CUTS_A_SECOND: f64 = 0.5;
pub const CUT_SHARE: f64 = 0.25;
pub const REV_CUTS: usize = 2;
/// Between two touches of one speed limiter the vehicle slows no further than this (km/h) under the recording's highest
/// speed.
pub const SPEED_AROUND_KMH: f64 = 15.0;
/// The throttle easing shut into a limiter: points or more from one reading to the next.
pub const EASING: f64 = 1.0;
/// Rows further apart than this (seconds), or than `PACES` times the recording's usual pace when that is longer, are
/// not one stretch (the adapter dropped, or the next part file began; the full-throttle summary's `wot::GAP_S`); and
/// readings with the throttle held back that are closer than that are one stretch.
pub const GAP_S: f64 = super::wot::GAP_S;
pub const PACES: f64 = 2.5;

/// What a stretch looks like.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    SpeedLimiter,
    RevLimit,
    ThrottleLimit,
}

impl Cause {
    /// As a verdict's words: always what it looks like.
    pub fn name(self) -> &'static str {
        match self {
            Cause::SpeedLimiter => "looks like the vehicle speed limiter",
            Cause::RevLimit => "looks like the rev limit",
            Cause::ThrottleLimit => {
                "looks like the engine computer holding the throttle back (traction or stability control, torque \
                 management, a fault mode)"
            }
        }
    }
}

/// One stretch where the engine was held back.
#[derive(Clone, Debug, PartialEq)]
pub struct Limit {
    pub cause: Cause,
    /// When its first reading was (the recording's own time, seconds), and the time from that reading to its last: the
    /// limit itself lasted that long or up to two rows longer.
    pub at: f64,
    pub seconds: f64,
    /// Its readings, and how many of them have the throttle held back, show a cut, and how many times engine speed
    /// bounced.
    pub readings: usize,
    pub held: usize,
    pub cuts: usize,
    pub bounces: usize,
    /// Means over it: road speed as the vehicle reports it (km/h), engine speed, the pedal and the throttle (%).
    pub kmh: Option<f64>,
    pub rpm: Option<f64>,
    pub pedal: Option<f64>,
    pub throttle: Option<f64>,
    /// A rev limit at the recording's highest road speed too: it could as well be the speed limiter.
    pub at_top_speed: bool,
}

/// What a recording says about limits.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub limits: Vec<Limit>,
    /// The usual time from one row to the next (the median), seconds.
    pub pace: f64,
    /// Whether the recording has a throttle column, and a timing or wide-band lambda column: without any of them the
    /// speed limiter cannot be judged, and without the throttle the throttle held back cannot.
    pub has_throttle: bool,
    pub has_cuts: bool,
}

impl Found {
    /// How long a limit of this kind has to last to be sure to show at this recording's pace: long enough to hold the
    /// readings its rule asks for.
    pub fn shows_after(&self, cause: Cause) -> f64 {
        let (readings, hold) = match cause {
            Cause::SpeedLimiter => (SPEED_READINGS, SPEED_HOLD_S),
            Cause::RevLimit => (REV_READINGS, REV_HOLD_S),
            Cause::ThrottleLimit => (THROTTLE_READINGS, THROTTLE_HOLD_S),
        };
        (readings as f64 * self.pace).max(hold + self.pace)
    }
}

/// One reading, with what the search needs worked out.
#[derive(Clone, Copy, Debug, Default)]
struct Row {
    t: f64,
    rpm: Option<f64>,
    kmh: Option<f64>,
    pedal: Option<f64>,
    throttle: Option<f64>,
    /// The pedal is `PEDAL_OPEN` or more above rest.
    open: bool,
    /// The throttle's rise is `THROTTLE_SHARE` of the pedal's or less, with the pedal open.
    held: bool,
    /// A timing drop into this reading, or a front sensor far lean, with the pedal open.
    cut: bool,
}

struct Rows {
    rows: Vec<Row>,
    has_throttle: bool,
    has_cuts: bool,
}

fn rows(s: &Series) -> Result<Rows, String> {
    // a column by how its name begins, as the full-throttle summary finds its own (`wot`): "throttle position" is not
    // "relative throttle position", and a value worked out from engine speed (`derived`) is not engine speed
    let begins = |n: &String, start: &str| n.to_lowercase().starts_with(start);
    let col = |start: &str| {
        s.names
            .iter()
            .position(|n| begins(n, start))
            .map(|c| &s.cols[c])
    };
    let pedal = col("accelerator pedal").ok_or(
        "it has no accelerator pedal column, so nothing shows what was asked of the engine",
    )?;
    let (rpm, kmh) = (col("engine speed"), col("vehicle speed [km/h]"));
    if rpm.is_none() && kmh.is_none() {
        return Err("it has neither an engine speed nor a vehicle speed column".into());
    }
    // the throttle as measured (every row), else as commanded (in turn: empty in most rows)
    let throttle = col("throttle position").or(col("commanded throttle"));
    let timing = col("timing advance");
    // fuel cut as the full-throttle summary counts it: a front wide-band sensor (either kind, either bank) at
    // `FUEL_CUT_LAMBDA` or more, or commanded lambda under `FUEL_CUT_COMMANDED`
    let lambda: Vec<&Vec<Option<f64>>> = s
        .names
        .iter()
        .enumerate()
        .filter(|(_, n)| begins(n, "wide-band lambda"))
        .map(|(i, _)| &s.cols[i])
        .collect();
    let commanded = col("commanded lambda");
    let rest = |c: &Vec<Option<f64>>| {
        c.iter()
            .flatten()
            .copied()
            .filter(|x| x.is_finite())
            .fold(f64::MAX, f64::min)
    };
    let pedal_rest = rest(pedal);
    let throttle_rest = throttle.map(rest);
    let at = |c: Option<&Vec<Option<f64>>>, i: usize| {
        c.and_then(|c| c.get(i).copied().flatten())
            .filter(|x| x.is_finite())
    };
    let mut out: Vec<Row> = Vec::with_capacity(s.t.len());
    // the last reading that had a timing value: (when, timing, pedal, engine speed)
    let mut before: Option<(f64, f64, Option<f64>, Option<f64>)> = None;
    for (i, &t) in s.t.iter().enumerate() {
        let p = at(Some(pedal), i);
        let th = at(throttle, i);
        let r = at(rpm, i);
        let open = p.is_some_and(|p| p - pedal_rest >= PEDAL_OPEN);
        let held = open
            && match (p, th, throttle_rest) {
                (Some(p), Some(th), Some(rest)) => th - rest <= (p - pedal_rest) * THROTTLE_SHARE,
                _ => false,
            };
        let now = at(timing, i);
        let dropped = match (before, now) {
            (Some((t0, a, p0, r0)), Some(b)) => {
                t - t0 <= GAP_S
                    && a - b >= TIMING_DROP
                    && p.zip(p0).is_none_or(|(p, p0)| p - p0 <= PEDAL_SAME)
                    && r.zip(r0).is_none_or(|(r, r0)| r - r0 <= RPM_JUMP)
            }
            _ => false,
        };
        if let Some(b) = now {
            before = Some((t, b, p, r));
        }
        let lean = at(commanded, i).is_some_and(|c| c < FUEL_CUT_COMMANDED)
            || lambda
                .iter()
                .any(|c| at(Some(c), i).is_some_and(|l| l >= FUEL_CUT_LAMBDA));
        out.push(Row {
            t,
            rpm: r,
            kmh: at(kmh, i),
            pedal: p,
            throttle: th,
            open,
            held,
            cut: open && (dropped || lean),
        });
    }
    Ok(Rows {
        rows: out,
        has_throttle: throttle.is_some(),
        has_cuts: timing.is_some() || !lambda.is_empty() || commanded.is_some(),
    })
}

/// The usual time from one row to the next: the median.
fn pace(rows: &[Row]) -> f64 {
    let mut steps: Vec<f64> = rows
        .windows(2)
        .map(|w| w[1].t - w[0].t)
        .filter(|d| *d > 0.0)
        .collect();
    steps.sort_by(f64::total_cmp);
    // to the hundredth, as a row's time is written
    (steps.get(steps.len() / 2).copied().unwrap_or(0.0) * 100.0).round() / 100.0
}

/// The longest runs (first row, last row) of rows that `keep` lets through, none further than `gap` from the one
/// before it.
fn runs(rows: &[Row], gap: f64, keep: impl Fn(&Row) -> bool) -> Vec<(usize, usize)> {
    let mut out: Vec<(usize, usize)> = Vec::new();
    let mut open: Option<(usize, usize)> = None;
    for (i, r) in rows.iter().enumerate() {
        let on = keep(r);
        open = match open {
            Some((a, b)) if on && r.t - rows[b].t <= gap => Some((a, i)),
            Some(run) => {
                out.push(run);
                on.then_some((i, i))
            }
            None => on.then_some((i, i)),
        };
    }
    out.extend(open);
    out
}

fn mean(v: impl Iterator<Item = f64>) -> Option<f64> {
    let (mut sum, mut n) = (0.0, 0usize);
    for x in v {
        sum += x;
        n += 1;
    }
    (n > 0).then_some(sum / n as f64)
}

fn seconds(r: &[Row]) -> f64 {
    r[r.len() - 1].t - r[0].t
}

fn count(r: &[Row], what: impl Fn(&Row) -> bool) -> usize {
    r.iter().filter(|x| what(x)).count()
}

/// A time asked for is met by a span of it to the hundredth (a row's time is written to two decimals).
fn lasts(r: &[Row], hold: f64) -> bool {
    seconds(r) >= hold - 0.005
}

/// The throttle held back in `HELD_SHARE` of the readings or more, and in at least `least` of them.
fn throttled(r: &[Row], least: usize) -> bool {
    let held = count(r, |x| x.held);
    held >= least && held as f64 >= r.len() as f64 * HELD_SHARE
}

/// Cuts that keep coming (`CUTS_MIN`, `CUTS_A_SECOND` or `CUT_SHARE`).
fn cutting(r: &[Row]) -> bool {
    let cuts = count(r, |x| x.cut);
    cuts >= CUTS_MIN
        && (cuts as f64 >= seconds(r) * CUTS_A_SECOND || cuts as f64 >= r.len() as f64 * CUT_SHARE)
}

/// How many times engine speed fell `REV_BOUNCE` or more from where it had been and came back up by as much.
fn bounces(r: &[Row]) -> usize {
    let mut rpm = r.iter().filter_map(|x| x.rpm);
    let Some(first) = rpm.next() else {
        return 0;
    };
    let (mut high, mut low, mut fallen, mut n) = (first, first, false, 0);
    for v in rpm {
        if fallen {
            low = low.min(v);
            if v - low >= REV_BOUNCE {
                (n, fallen, high) = (n + 1, false, v);
            }
        } else {
            high = high.max(v);
            if high - v >= REV_BOUNCE {
                (fallen, low) = (true, v);
            }
        }
    }
    n
}

/// The slope of the line fitted (least squares) through the readings' engine speeds, rpm a second.
fn climb(r: &[Row]) -> f64 {
    let pts: Vec<(f64, f64)> = r.iter().filter_map(|x| Some((x.t, x.rpm?))).collect();
    if pts.len() < 2 {
        return 0.0;
    }
    let n = pts.len() as f64;
    let (mt, mv) = (
        pts.iter().map(|p| p.0).sum::<f64>() / n,
        pts.iter().map(|p| p.1).sum::<f64>() / n,
    );
    let (num, den) = pts.iter().fold((0.0, 0.0), |a, p| {
        (a.0 + (p.0 - mt) * (p.1 - mv), a.1 + (p.0 - mt).powi(2))
    });
    if den > 0.0 {
        num / den
    } else {
        0.0
    }
}

fn limit(cause: Cause, r: &[Row]) -> Limit {
    Limit {
        cause,
        at: r[0].t,
        seconds: seconds(r),
        readings: r.len(),
        held: count(r, |x| x.held),
        cuts: count(r, |x| x.cut),
        bounces: bounces(r),
        kmh: mean(r.iter().filter_map(|x| x.kmh)),
        rpm: mean(r.iter().filter_map(|x| x.rpm)),
        pedal: mean(r.iter().filter_map(|x| x.pedal)),
        throttle: mean(r.iter().filter_map(|x| x.throttle)),
        at_top_speed: false,
    }
}

fn overlap(a: (usize, usize), b: (usize, usize)) -> bool {
    a.0 <= b.1 && b.0 <= a.1
}

/// The part of a run from its first row with `sign` to its last.
fn between_signs(
    rows: &[Row],
    (a, b): (usize, usize),
    sign: impl Fn(&Row) -> bool,
) -> Option<(usize, usize)> {
    let first = (a..=b).find(|&i| sign(&rows[i]))?;
    let last = (a..=b).rev().find(|&i| sign(&rows[i]))?;
    Some((first, last))
}

/// What limited the vehicle in this recording, in order of time. An error, in words, when the recording cannot say: no
/// pedal column (nothing shows what was asked of the engine), or neither engine speed nor road speed.
pub fn find(s: &Series) -> Result<Found, String> {
    let Rows {
        rows,
        has_throttle,
        has_cuts,
    } = rows(s)?;
    let pace = pace(&rows);
    let gap = GAP_S.max(PACES * pace);
    let top_rpm = rows.iter().filter_map(|r| r.rpm).fold(0.0, f64::max);
    let top_kmh = rows.iter().filter_map(|r| r.kmh).fold(0.0, f64::max);
    let at_top_speed =
        |r: &Row| top_kmh >= SPEED_MIN_KMH && r.kmh.is_some_and(|k| k >= top_kmh - SPEED_ZONE_KMH);

    // the rev limit: engine speed at the recording's highest, flat, with a sign of the limiter
    let rev_floor = REV_FLOOR.max(top_rpm - REV_ZONE);
    let rev: Vec<(usize, usize)> = runs(&rows, gap, |r| {
        r.open && r.rpm.is_some_and(|x| x >= rev_floor)
    })
    .into_iter()
    .filter_map(|(a, b)| {
        let high = rows[a..=b].iter().filter_map(|r| r.rpm).fold(0.0, f64::max);
        if high < top_rpm - REV_NEAR_TOP {
            return None;
        }
        // from where it first comes near its highest: the climb up to there is not part of the hold
        let (a, b) = between_signs(&rows, (a, b), |r| {
            r.rpm.is_some_and(|x| x >= high - REV_NEAR)
        })?;
        let r = &rows[a..=b];
        let sign = bounces(r) >= 1 || count(r, |x| x.cut) >= REV_CUTS || throttled(r, 2);
        (r.len() >= REV_READINGS && lasts(r, REV_HOLD_S) && climb(r).abs() < REV_CLIMB && sign)
            .then_some((a, b))
    })
    .collect();

    // a limiter lets the vehicle slow a little and holds it again: spans of the throttle held back or of cuts, with the
    // pedal kept open and the speed near its highest all the way between them, are one touch of it (ICA-270)
    let one_touch = |a: usize, b: usize| {
        rows[a..=b]
            .iter()
            .all(|r| r.open && r.kmh.is_none_or(|k| k >= top_kmh - SPEED_AROUND_KMH))
            && rows[a..=b].windows(2).all(|w| w[1].t - w[0].t <= gap)
    };
    // the speed limiter: the signs at the recording's highest road speed, from the first sign there to the last
    let speed: Vec<(usize, usize)> = runs(&rows, gap, |r| r.open && at_top_speed(r))
        .into_iter()
        .filter_map(|run| between_signs(&rows, run, |r| r.held || r.cut))
        .filter(|&(a, b)| {
            let r = &rows[a..=b];
            r.len() >= SPEED_READINGS
                && lasts(r, SPEED_HOLD_S)
                && (throttled(r, SPEED_READINGS) || cutting(r))
        })
        .filter(|s| !rev.iter().any(|r| overlap(*s, *r)))
        .collect();

    // the throttle held back anywhere else: readings with it held no further apart than a gap, the pedal open between
    let throttle: Vec<(usize, usize)> = runs(&rows, f64::MAX, |r| r.open)
        .into_iter()
        .flat_map(|(a, b)| {
            let held: Vec<usize> = (a..=b).filter(|&i| rows[i].held).collect();
            let mut spans: Vec<(usize, usize)> = Vec::new();
            for i in held {
                match spans.last_mut() {
                    Some(last) if rows[i].t - rows[last.1].t <= gap => last.1 = i,
                    _ => spans.push((i, i)),
                }
            }
            spans
        })
        .filter(|&(a, b)| {
            let r = &rows[a..=b];
            lasts(r, THROTTLE_HOLD_S) && throttled(r, THROTTLE_READINGS)
        })
        .filter(|t| !rev.iter().chain(&speed).any(|o| overlap(*t, *o)))
        .collect();
    let mut spans: Vec<((usize, usize), bool)> = speed
        .iter()
        .map(|s| (*s, true))
        .chain(throttle.iter().map(|t| (*t, false)))
        .collect();
    spans.sort_unstable();
    let mut touches: Vec<((usize, usize), bool)> = Vec::new();
    for (s, limiter) in spans {
        match touches.last_mut() {
            Some((last, is)) if (*is || limiter) && one_touch(last.0, s.1) => {
                last.1 = last.1.max(s.1);
                *is = true;
            }
            _ => touches.push((s, limiter)),
        }
    }
    let part = |limiter: bool| -> Vec<(usize, usize)> {
        touches
            .iter()
            .filter(|t| t.1 == limiter)
            .map(|t| t.0)
            .collect()
    };
    // a limiter eases the throttle shut: it began with the first reading lower than the one before it
    let eased = |(mut a, b): (usize, usize)| {
        let falls = |i: usize| {
            rows[i - 1]
                .throttle
                .zip(rows[i].throttle)
                .is_some_and(|(x, y)| x - y >= EASING)
        };
        while a >= 2 && falls(a) && falls(a - 1) && one_touch(a - 2, a) {
            a -= 1;
        }
        (a, b)
    };
    let speed: Vec<(usize, usize)> = part(true).into_iter().map(eased).collect();
    let throttle = part(false);

    let named = |spans: &[(usize, usize)], cause: Cause| -> Vec<Limit> {
        spans
            .iter()
            .map(|&(a, b)| Limit {
                at_top_speed: cause == Cause::RevLimit
                    && count(&rows[a..=b], at_top_speed) * 2 > b - a,
                ..limit(cause, &rows[a..=b])
            })
            .collect()
    };
    let mut limits = named(&rev, Cause::RevLimit);
    limits.extend(named(&speed, Cause::SpeedLimiter));
    limits.extend(named(&throttle, Cause::ThrottleLimit));
    limits.sort_by(|a, b| a.at.total_cmp(&b.at));
    Ok(Found {
        limits,
        pace,
        has_throttle,
        has_cuts,
    })
}

/// A moment of a recording as a person reads it: 0:07, 12:05, 1:02:09.
pub fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0).round() as u64;
    match s / 3600 {
        0 => format!("{}:{:02}", s / 60, s % 60),
        h => format!("{h}:{:02}:{:02}", s / 60 % 60, s % 60),
    }
}

fn secs(seconds: f64) -> String {
    if seconds < 10.0 {
        format!("{seconds:.1} s")
    } else {
        format!("{seconds:.0} s")
    }
}

fn times(n: usize) -> String {
    match n {
        1 => "once".into(),
        2 => "twice".into(),
        n => format!("{n} times"),
    }
}

/// One stretch in words, with its evidence, the speed in mph first: "at 12:05 for 6.0 s: looks like the vehicle speed
/// limiter: 93 mph (150 km/h) as the vehicle reports it, this recording's highest, at 4500 rpm; pedal 85 %, throttle
/// 20 %, held back in 12 of 12 readings".
pub fn line(l: &Limit) -> String {
    let kmh = l.kmh.map(|k| {
        format!(
            "{} as the vehicle reports it",
            crate::units::both("km/h", k, 0)
        )
    });
    let rpm = l.rpm.map(|r| format!("{r:.0} rpm"));
    let highest = ", this recording's highest";
    let what = match (l.cause, kmh, rpm) {
        (Cause::RevLimit, k, Some(r)) => match k {
            Some(k) if l.at_top_speed => format!(
                ": {r}{highest}, at {k}, its highest too (it could as well be the speed limiter)"
            ),
            Some(k) => format!(": {r}{highest}, at {k}"),
            None => format!(": {r}{highest}"),
        },
        (Cause::SpeedLimiter, Some(k), r) => match r {
            Some(r) => format!(": {k}{highest}, at {r}"),
            None => format!(": {k}{highest}"),
        },
        (_, Some(k), Some(r)) => format!(": {k} at {r}"),
        (_, Some(k), None) => format!(": {k}"),
        (_, None, Some(r)) => format!(": {r}"),
        (_, None, None) => String::new(),
    };
    let mut o = format!(
        "at {} for {}: {}{what}",
        clock(l.at),
        secs(l.seconds),
        l.cause.name()
    );
    match (l.pedal, l.throttle) {
        (Some(p), Some(t)) => o.push_str(&format!(
            "; pedal {p:.0} %, throttle {t:.0} %, held back in {} of {} readings",
            l.held, l.readings
        )),
        (Some(p), None) => o.push_str(&format!("; pedal {p:.0} %, {} readings", l.readings)),
        _ => {}
    }
    if l.bounces > 0 {
        o.push_str(&format!(
            "; engine speed fell and came back {}",
            times(l.bounces)
        ));
    }
    if l.cuts > 0 {
        o.push_str(&format!(
            "; {} reading{} with the timing pulled or fuel cut",
            l.cuts,
            if l.cuts == 1 { "" } else { "s" }
        ));
    }
    o
}

/// The rules in one line, with their thresholds: what every verdict (and an empty result) was judged by.
pub fn judged_by() -> String {
    let mph = |kmh: f64| kmh * 0.621_371;
    format!(
        "Judged by, with the pedal {PEDAL_OPEN:.0} points or more above its rest reading: the throttle held back (its \
         rise above rest a third of the pedal's or less); a cut (timing falling {TIMING_DROP:.0}° or more between \
         readings with the pedal no further down, or fuel cut: a front sensor at lambda {FUEL_CUT_LAMBDA} or more, or \
         commanded lambda under {FUEL_CUT_COMMANDED}). The speed limiter: \
         either at this recording's highest speed (within {:.0} mph, {:.0} mph or more) over {SPEED_READINGS} readings \
         and {SPEED_HOLD_S:.0} s or more. The rev limit: engine speed of {REV_FLOOR:.0} rpm or more that comes within \
         {REV_NEAR_TOP:.0} rpm of this recording's highest and stays within {REV_ZONE:.0}, flat (under {REV_CLIMB:.0} \
         rpm a second), over {REV_READINGS} readings and {REV_HOLD_S:.0} s or more, with either or a bounce of \
         {REV_BOUNCE:.0} rpm. The throttle held back anywhere else: over {THROTTLE_READINGS} readings and \
         {THROTTLE_HOLD_S:.0} s or more.",
        mph(SPEED_ZONE_KMH),
        mph(SPEED_MIN_KMH),
    )
}

/// What `find` found, as the summary's lines: a line a stretch, or that there was none (and how long one would have
/// had to last to show), what could not be judged, and the rules; or why the recording cannot say.
pub fn lines(found: &Result<Found, String>) -> Vec<String> {
    let f = match found {
        Ok(f) => f,
        Err(why) => {
            return vec![format!(
                "What limited the vehicle: cannot be told from this recording: {why}."
            )]
        }
    };
    let pace = format!("a row every {:.2} s", f.pace);
    let mut v = Vec::new();
    if f.limits.is_empty() {
        v.push(format!(
            "What limited the vehicle: none found lasting {} or more ({pace}; a rev limit would need {}, the throttle \
             held back {}; a shorter touch would not show).",
            secs(f.shows_after(Cause::SpeedLimiter)),
            secs(f.shows_after(Cause::RevLimit)),
            secs(f.shows_after(Cause::ThrottleLimit)),
        ));
    } else {
        v.push(format!(
            "What limited the vehicle (pedal held open; {pace}, so each lasted as long as said or up to two rows longer):"
        ));
        v.extend(f.limits.iter().map(|l| format!("- {}", line(l))));
    }
    match (f.has_throttle, f.has_cuts) {
        (false, false) => v.push(
            "The speed limiter and the throttle held back could not be judged: this recording has no throttle, timing \
             or wide-band lambda column to show the engine being held back."
                .into(),
        ),
        (false, true) => v.push(
            "The throttle held back could not be judged: this recording has no throttle column.".into(),
        ),
        _ => {}
    }
    v.push(judged_by());
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "time_s,\"Engine speed [rpm]\",\"Vehicle speed [km/h]\",\"Accelerator pedal position D [%]\",\"Throttle position [%]\",\"Timing advance [° before TDC]\",\"Wide-band lambda (current), bank 1 sensor 1 [λ]\"";

    /// The paces every rule is held to: 20 rows a second, three, two, and fewer than one.
    const PACE: [f64; 4] = [0.05, 0.3, 0.5, 1.2];

    /// (rpm, km/h, pedal, throttle, timing, lambda).
    type Reading = (f64, f64, f64, f64, f64, f64);

    /// The pedal at rest, the engine idling: every made-up drive begins with it, so the rest readings are in it.
    const IDLE: Reading = (700.0, 0.0, 15.0, 15.0, 10.0, 1.0);

    /// A made-up drive with a row every `step` seconds: `each(t)` gives the reading at `t` seconds.
    fn drive(step: f64, secs: f64, each: impl Fn(f64) -> Reading) -> Series {
        let mut text = String::from(HEAD);
        for i in 0..(secs / step).round() as usize {
            let t = i as f64 * step;
            let (rpm, kmh, pedal, throttle, timing, lambda) = each(t);
            text.push_str(&format!(
                "\n{t:.2},{rpm:.0},{kmh:.0},{pedal:.1},{throttle:.1},{timing:.1},{lambda:.2}"
            ));
        }
        crate::drivelog::series(&text).unwrap()
    }

    /// A small wobble, the same every run.
    fn wobble(t: f64, size: f64) -> f64 {
        ((t * 7.3).sin() + (t * 3.1).cos()) * size / 2.0
    }

    fn causes(f: &Found) -> Vec<Cause> {
        f.limits.iter().map(|l| l.cause).collect()
    }

    /// ICA-115's done, the speed limiter: a run up to 150 km/h (93 mph), where the engine computer closes the throttle
    /// while the pedal stays down and the speed holds, with engine speed well below its ceiling. At every pace.
    #[test]
    fn the_throttle_closed_at_the_highest_speed_looks_like_the_speed_limiter() {
        for step in PACE {
            let s = drive(step, 48.0, |t| {
                if t < 6.0 {
                    IDLE
                } else if t < 24.0 {
                    // the pull: the pedal down, the throttle wide open
                    let v = (t - 6.0) / 18.0 * 150.0;
                    (2000.0 + v * 18.0, v, 85.0, 90.0, 22.0, 0.88)
                } else if t < 36.0 {
                    // held at 150: the pedal still down, the throttle closed to hold the speed
                    (
                        4700.0 + wobble(t, 40.0),
                        150.0 + wobble(t, 1.0),
                        85.0,
                        20.0 + wobble(t, 2.0),
                        30.0,
                        1.0,
                    )
                } else {
                    // lifting off
                    (3000.0, 140.0 - (t - 36.0) * 5.0, 15.0, 15.0, 20.0, 1.0)
                }
            });
            let found = find(&s).unwrap();
            assert_eq!(
                causes(&found),
                [Cause::SpeedLimiter],
                "every {step} s: {found:#?}"
            );
            let l = &found.limits[0];
            assert!(
                (l.at - 24.0).abs() <= step,
                "every {step} s: began at {}",
                l.at
            );
            assert!(
                l.seconds <= 12.0 && l.seconds >= 12.0 - 2.0 * step,
                "every {step} s: lasted {}",
                l.seconds
            );
            assert!((l.kmh.unwrap() - 150.0).abs() < 1.0);
            assert!(l.rpm.unwrap() < REV_FLOOR);
            assert_eq!(
                l.held, l.readings,
                "the throttle held back in every reading"
            );
            assert!((found.pace - step).abs() < 0.011, "{}", found.pace);
            let text = line(l);
            assert!(text.starts_with("at 0:24 for 1"), "{text}");
            assert!(
                text.contains(
                    ": looks like the vehicle speed limiter: 93 mph (150 km/h) as the vehicle reports it, this \
                     recording's highest, at 4"
                ),
                "{text}"
            );
            assert!(
                text.contains(&format!(
                    "; pedal 85 %, throttle 20 %, held back in {0} of {0} readings",
                    l.readings
                )),
                "{text}"
            );
            let all = lines(&Ok(found));
            assert_eq!(all.len(), 3, "a heading, the stretch, the rules: {all:#?}");
            assert!(all[0].starts_with("What limited the vehicle (pedal held open; a row every "));
            assert!(all[2]
                .starts_with("Judged by, with the pedal 30 points or more above its rest reading"));
        }
    }

    /// ICA-115's done, the rev limit: a low gear held to the ceiling, engine speed bouncing on the cut with the pedal
    /// down, then on to a higher speed. Told by the bounce alone (no timing or lambda says anything here), at every
    /// pace; and, at the recording's highest speed too, said to be perhaps the speed limiter.
    #[test]
    fn engine_speed_bouncing_at_its_highest_looks_like_the_rev_limit() {
        for step in PACE {
            for faster_later in [true, false] {
                let s = drive(step, 60.0, |t| {
                    if t < 6.0 {
                        IDLE
                    } else if t < 12.0 {
                        let rpm = 1500.0 + (t - 6.0) / 6.0 * 4800.0;
                        (rpm, rpm / 100.0, 85.0, 90.0, 24.0, 0.88)
                    } else if t < 24.0 {
                        // on the limiter: 6300 down to 6000 and back, a little over twice a second
                        let phase = ((t - 12.0) * 2.3).fract();
                        let dip = if phase < 0.3 {
                            300.0 * phase / 0.3
                        } else {
                            0.0
                        };
                        (6300.0 - dip, 63.0, 85.0, 90.0, 24.0, 0.88)
                    } else if faster_later && t > 30.0 {
                        (2500.0, 110.0, 15.0, 15.0, 20.0, 1.0)
                    } else {
                        (1500.0, 40.0, 15.0, 15.0, 20.0, 1.0)
                    }
                });
                let found = find(&s).unwrap();
                assert_eq!(
                    causes(&found),
                    [Cause::RevLimit],
                    "every {step} s: {found:#?}"
                );
                let l = &found.limits[0];
                assert!(
                    (l.at - 12.0).abs() <= step + 0.3,
                    "every {step} s: began at {}",
                    l.at
                );
                assert!(l.seconds >= 12.0 - 2.0 * step - 0.2, "lasted {}", l.seconds);
                assert!(l.rpm.unwrap() > 6100.0);
                assert!(l.bounces >= 1 && l.cuts == 0 && l.held == 0, "{l:?}");
                assert_eq!(l.at_top_speed, !faster_later);
                let text = line(l);
                assert!(text.contains(": looks like the rev limit: 62"), "{text}");
                assert!(
                    text.contains(" rpm, this recording's highest, at 39 mph (63 km/h) as the vehicle reports it"),
                    "{text}"
                );
                assert!(
                    text.contains("; engine speed fell and came back "),
                    "{text}"
                );
                assert_eq!(
                    text.contains("its highest too (it could as well be the speed limiter)"),
                    !faster_later,
                    "{text}"
                );
            }
        }
    }

    /// The rev limit by its other signs: a limiter that cuts (timing dropping, the front sensor lean) sampled where no
    /// bounce shows, and one that closes the throttle and holds engine speed smoothly.
    #[test]
    fn the_rev_limit_by_cuts_or_by_the_throttle() {
        for step in PACE {
            for by_throttle in [false, true] {
                let s = drive(step, 40.0, |t| {
                    if t < 6.0 {
                        IDLE
                    } else if t < 12.0 {
                        let rpm = 1500.0 + (t - 6.0) / 6.0 * 4800.0;
                        (rpm, rpm / 100.0, 85.0, 90.0, 24.0, 0.88)
                    } else if t < 24.0 && by_throttle {
                        (6300.0 + wobble(t, 30.0), 63.0, 85.0, 22.0, 24.0, 1.0)
                    } else if t < 24.0 {
                        // lean and timing pulled four readings in ten, engine speed steady between
                        let cut = ((t - 12.0) / step).round() as usize % 5 < 2;
                        (
                            6280.0,
                            63.0,
                            85.0,
                            90.0,
                            if cut { 4.0 } else { 24.0 },
                            if cut { 1.9 } else { 0.9 },
                        )
                    } else {
                        (2500.0, 110.0, 15.0, 15.0, 20.0, 1.0)
                    }
                });
                let found = find(&s).unwrap();
                assert_eq!(
                    causes(&found),
                    [Cause::RevLimit],
                    "every {step} s: {found:#?}"
                );
                let l = &found.limits[0];
                if by_throttle {
                    // (the last readings of the pull, within 200 rpm of the top, are counted with it)
                    assert!(l.held + 6 >= l.readings && l.cuts == 0, "{l:?}");
                } else {
                    assert!(l.cuts >= REV_CUTS && l.bounces == 0 && l.held == 0, "{l:?}");
                    assert!(
                        line(l).contains(" with the timing pulled or fuel cut"),
                        "{}",
                        line(l)
                    );
                }
            }
        }
    }

    /// ICA-115's done, neither, at every pace: an ordinary cruise; a slow pull that ends with a lift at the recording's
    /// highest engine speed (75 rpm a second up to 5,250); a grade held at 5,200 rpm for half a minute with the pedal
    /// well down and the throttle following it; pulls that shift inside the rev zone, quick ones and slow ones; and a
    /// grade climbed at the recording's highest speed at full throttle. None shows a sign of the engine being held
    /// back, so none is named.
    #[test]
    fn a_cruise_a_pull_a_grade_and_a_shift_are_no_limit() {
        for step in PACE {
            let none = |what: &str, s: &Series| {
                let found = find(s).unwrap();
                assert_eq!(found.limits, vec![], "{what}, every {step} s");
            };
            none(
                "a cruise",
                &drive(step, 60.0, |t| {
                    (
                        2200.0 + wobble(t, 20.0),
                        105.0 + wobble(t, 1.0),
                        24.0 + wobble(t, 1.0),
                        24.0,
                        32.0,
                        1.0,
                    )
                }),
            );
            none(
                "a slow pull to a lift",
                &drive(step, 40.0, |t| {
                    if t < 6.0 {
                        IDLE
                    } else if t < 26.0 {
                        // 3,750 to 5,250 rpm at 75 rpm a second, then the lift
                        let rpm = 3750.0 + (t - 6.0) * 75.0;
                        (rpm, rpm / 48.0, 70.0, 75.0, 24.0, 0.9)
                    } else {
                        (2500.0, 90.0, 15.0, 15.0, 20.0, 1.0)
                    }
                }),
            );
            none(
                "a grade at high engine speed",
                &drive(step, 50.0, |t| {
                    if t < 6.0 {
                        IDLE
                    } else if t < 12.0 {
                        let rpm = 2000.0 + (t - 6.0) / 6.0 * 3200.0;
                        (rpm, rpm / 60.0, 64.0, 70.0, 24.0, 0.9)
                    } else if t < 41.0 {
                        (
                            5200.0 + wobble(t, 40.0),
                            87.0 + wobble(t, 1.0),
                            64.0,
                            70.0,
                            26.0,
                            0.9,
                        )
                    } else {
                        (2500.0, 80.0, 15.0, 15.0, 20.0, 1.0)
                    }
                }),
            );
            for rate in [1500.0, 400.0, 150.0, 90.0] {
                none(
                    "pulls that shift inside the rev zone",
                    &drive(step, 6.0 + 3.0 * 2400.0 / rate, |t| {
                        if t < 6.0 {
                            return IDLE;
                        }
                        // each gear from 3,900 to 6,300 rpm at `rate` rpm a second; for the shift, the last 50 rpm of
                        // it, timing is pulled and the throttle closed
                        let into = (t - 6.0) % (2400.0 / rate);
                        let rpm = 3900.0 + into * rate;
                        let shifting = rpm > 6250.0;
                        (
                            rpm,
                            40.0 + (t - 6.0) * rate / 100.0,
                            85.0,
                            if shifting { 30.0 } else { 90.0 },
                            if shifting { 8.0 } else { 24.0 },
                            0.88,
                        )
                    }),
                );
            }
            none(
                "a grade at the highest speed, full throttle",
                &drive(step, 80.0, |t| {
                    if t < 6.0 {
                        IDLE
                    } else if t < 20.0 {
                        let v = (t - 6.0) / 14.0 * 120.0;
                        (2000.0 + v * 12.0, v, 85.0, 90.0, 24.0, 0.9)
                    } else {
                        (
                            3440.0 + wobble(t, 30.0),
                            120.0 + wobble(t, 1.0),
                            85.0,
                            90.0,
                            26.0,
                            0.9,
                        )
                    }
                }),
            );
        }
    }

    /// Traction control at a steady 56 km/h (35 mph), in a recording that went faster elsewhere: the throttle held
    /// back, not the speed limiter, which would cap the recording's highest speed. A shift's half second of torque
    /// reduction is nothing.
    #[test]
    fn the_throttle_held_back_below_the_highest_speed_is_not_the_speed_limiter() {
        for step in PACE {
            let s = drive(step, 60.0, |t| {
                if t < 6.0 {
                    IDLE
                } else if (20.0..26.0).contains(&t) {
                    // the wheels slipping: the pedal down, the throttle held nearly shut
                    (2300.0, 56.0 + wobble(t, 1.0), 70.0, 20.0, 18.0, 1.0)
                } else if (30.0..30.4).contains(&t) {
                    // a shift
                    (3000.0, 60.0, 70.0, 25.0, 18.0, 1.0)
                } else if t < 40.0 {
                    (2600.0, 56.0, 70.0, 75.0, 22.0, 0.95)
                } else {
                    (2400.0, 100.0, 22.0, 22.0, 30.0, 1.0)
                }
            });
            let found = find(&s).unwrap();
            assert_eq!(
                causes(&found),
                [Cause::ThrottleLimit],
                "every {step} s: {found:#?}"
            );
            let l = &found.limits[0];
            assert!((l.at - 20.0).abs() <= step, "every {step} s: {l:?}");
            assert!(l.seconds <= 6.0 && l.seconds >= 6.0 - 2.0 * step, "{l:?}");
            let text = line(l);
            assert!(
                text.contains(
                    ": looks like the engine computer holding the throttle back (traction or stability control, \
                     torque management, a fault mode): 35 mph (56 km/h) as the vehicle reports it at 2300 rpm; pedal \
                     70 %, throttle 20 %, held back in "
                ),
                "{text}"
            );
            assert!(!text.contains("highest"), "{text}");
        }
    }

    /// A touch of the speed limiter shorter than three seconds still shows where the rows allow: a second and a half
    /// with two rows a second, two and a half with a row every 1.2 s. One too short for the pace is not found, and the
    /// empty result says how long it would have had to last, not that there was none.
    #[test]
    fn a_short_touch_shows_where_the_rows_allow_and_an_empty_result_says_what_it_could_miss() {
        let touch = |step: f64, held: f64| {
            drive(step, 50.0, move |t| {
                if t < 6.0 {
                    IDLE
                } else if t < 24.0 {
                    let v = (t - 6.0) / 18.0 * 150.0;
                    (2000.0 + v * 18.0, v, 85.0, 90.0, 22.0, 0.88)
                } else if t < 24.0 + held {
                    (4700.0, 150.0, 85.0, 20.0, 30.0, 1.0)
                } else {
                    (3000.0, 130.0, 15.0, 15.0, 20.0, 1.0)
                }
            })
        };
        for (step, held) in [(0.05, 1.1), (0.5, 1.5), (1.2, 2.5)] {
            let found = find(&touch(step, held)).unwrap();
            assert_eq!(
                causes(&found),
                [Cause::SpeedLimiter],
                "{held} s with a row every {step} s: {found:#?}"
            );
            assert!(
                found.shows_after(Cause::SpeedLimiter) <= held + 0.11,
                "{} s is said to show",
                found.shows_after(Cause::SpeedLimiter)
            );
        }
        // one reading of it: nothing to judge by
        for (step, held) in [(0.5, 0.5), (1.2, 1.2)] {
            let found = find(&touch(step, held)).unwrap();
            assert_eq!(found.limits, vec![], "{held} s with a row every {step} s");
            assert!(found.shows_after(Cause::SpeedLimiter) > held);
        }
        let empty = lines(&find(&touch(1.2, 1.2)));
        assert_eq!(empty.len(), 2, "{empty:#?}");
        assert_eq!(
            empty[0],
            "What limited the vehicle: none found lasting 2.4 s or more (a row every 1.20 s; a rev limit would need \
             4.8 s, the throttle held back 3.6 s; a shorter touch would not show)."
        );
        assert_eq!(empty[1], judged_by());
        let empty = lines(&find(&touch(0.05, 0.5)));
        assert!(
            empty[0].starts_with(
                "What limited the vehicle: none found lasting 1.1 s or more (a row every 0.05 s; a rev limit would \
                 need 1.1 s, the throttle held back 2.0 s;"
            ),
            "{empty:#?}"
        );
        // the rules, with their numbers
        let rules = judged_by();
        for part in [
            "the pedal 30 points or more above its rest reading",
            "a third of the pedal's or less",
            "timing falling 4° or more between readings",
            "fuel cut: a front sensor at lambda 1.5 or more, or commanded lambda under 0.6",
            "this recording's highest speed (within 5 mph, 31 mph or more) over 2 readings and 1 s or more",
            "engine speed of 5000 rpm or more that comes within 300 rpm of this recording's highest and stays within \
             600, flat (under 100 rpm a second), over 4 readings and 1 s or more",
            "a bounce of 100 rpm",
            "over 3 readings and 2 s or more",
        ] {
            assert!(rules.contains(part), "{part:?} is missing from: {rules}");
        }
    }

    /// A limiter that hunts: the speed swinging 7 km/h peak to peak for eight seconds, the throttle shut on the way
    /// down and open again on the way up. One stretch, the speed limiter, not the throttle held back here and there.
    #[test]
    fn a_limiter_that_hunts_is_one_stretch() {
        for step in PACE {
            let s = drive(step, 50.0, |t| {
                if t < 6.0 {
                    IDLE
                } else if t < 24.0 {
                    let v = (t - 6.0) / 18.0 * 146.5;
                    (2000.0 + v * 18.0, v, 85.0, 90.0, 22.0, 0.88)
                } else if t < 32.0 {
                    // a swing every 2.6 s; the throttle shut over the upper half of each
                    let swing = ((t - 24.0) / 2.6 * std::f64::consts::TAU).sin();
                    (
                        4700.0 + swing * 100.0,
                        146.5 + swing * 3.5,
                        85.0,
                        if swing > 0.0 { 18.0 } else { 88.0 },
                        28.0,
                        1.0,
                    )
                } else {
                    (3000.0, 130.0, 15.0, 15.0, 20.0, 1.0)
                }
            });
            let found = find(&s).unwrap();
            assert_eq!(
                causes(&found),
                [Cause::SpeedLimiter],
                "every {step} s: {found:#?}"
            );
            let l = &found.limits[0];
            assert!(
                l.seconds >= 4.0,
                "every {step} s: one stretch over the swings: {l:?}"
            );
            assert!(l.held < l.readings && l.held * 3 >= l.readings, "{l:?}");
        }
    }

    /// One rule for fuel cut with the full-throttle summary (`wot`, ICA-114): the rows it sets apart as "in fuel cut
    /// (a limiter)" are the cuts here, by the sensor or by commanded lambda, and a sensor at 1.4 is a lean mixture to
    /// both, not a cut. So the two readings of one drive never say different things of a row.
    #[test]
    fn fuel_cut_is_what_the_full_throttle_summary_counts_as_fuel_cut() {
        for step in PACE {
            let mut text = format!("{HEAD},\"Commanded lambda [λ]\"");
            for i in 0..(40.0 / step).round() as usize {
                let t = i as f64 * step;
                // (rpm, km/h, pedal, throttle, sensor, commanded)
                let row = if t < 6.0 {
                    (700.0, 0.0, 15.0, 15.0, 1.0, 1.0)
                } else if t < 16.0 {
                    // the pull, with one lean reading in it
                    let v = (t - 6.0) / 10.0 * 150.0;
                    let lean = (t - 10.0).abs() < step / 2.0;
                    (
                        2500.0 + v * 14.0,
                        v,
                        85.0,
                        90.0,
                        if lean { 1.4 } else { 0.88 },
                        0.88,
                    )
                } else {
                    // 150 km/h held by fuel cut, four readings in ten: by the sensor, then by commanded lambda
                    match ((t - 16.0) / step).round() as usize % 5 {
                        0 => (4600.0, 150.0, 85.0, 90.0, 1.6, 0.88),
                        1 => (4600.0, 150.0, 85.0, 90.0, 0.9, 0.48),
                        _ => (4600.0, 150.0, 85.0, 90.0, 0.9, 0.88),
                    }
                };
                text.push_str(&format!(
                    "\n{t:.2},{:.0},{:.0},{:.1},{:.1},24.0,{:.2},{:.2}",
                    row.0, row.1, row.2, row.3, row.4, row.5
                ));
            }
            let s = crate::drivelog::series(&text).unwrap();
            let found = find(&s).unwrap();
            assert_eq!(
                causes(&found),
                [Cause::SpeedLimiter],
                "every {step} s: {found:#?}"
            );
            let full = crate::drivelog::wot::of_series(&s, Default::default());
            let in_fuel_cut: usize = full.stretches.iter().map(|s| s.fuel_cut).sum();
            assert!(in_fuel_cut >= CUTS_MIN, "every {step} s: {full:#?}");
            assert_eq!(
                found.limits[0].cuts, in_fuel_cut,
                "every {step} s: the same rows are fuel cut to both"
            );
        }
        assert_eq!(
            (FUEL_CUT_LAMBDA, FUEL_CUT_COMMANDED, GAP_S),
            (
                crate::drivelog::wot::FUEL_CUT_LAMBDA,
                crate::drivelog::wot::FUEL_CUT_COMMANDED,
                crate::drivelog::wot::GAP_S
            )
        );
    }

    /// A speed limiter that cuts fuel instead of closing the throttle shows in the front sensor. A recording with a
    /// pedal but no throttle, timing or lambda column says the speed limiter could not be judged; one with no pedal
    /// column says it cannot tell, in the summary too.
    #[test]
    fn a_cut_limiter_is_found_and_what_cannot_be_judged_is_said() {
        for step in PACE {
            let s = drive(step, 40.0, |t| {
                if t < 6.0 {
                    IDLE
                } else if t < 16.0 {
                    let v = (t - 6.0) / 10.0 * 150.0;
                    (2500.0 + v * 14.0, v, 85.0, 90.0, 24.0, 0.88)
                } else {
                    // 150 km/h held by fuel cut: lean four readings in ten
                    let cut = ((t - 16.0) / step).round() as usize % 5 < 2;
                    (
                        4600.0,
                        150.0 + wobble(t, 1.0),
                        85.0,
                        90.0,
                        24.0,
                        if cut { 2.0 } else { 0.9 },
                    )
                }
            });
            let found = find(&s).unwrap();
            assert_eq!(
                causes(&found),
                [Cause::SpeedLimiter],
                "every {step} s: {found:#?}"
            );
            assert!(found.limits[0].cuts >= CUTS_MIN && found.limits[0].held == 0);
        }
        let bare = |head: &str, row: &str| {
            let mut text = String::from(head);
            for i in 0..40 {
                text.push_str(&format!("\n{},{row}", i as f64 * 0.5));
            }
            crate::drivelog::series(&text).unwrap()
        };
        // a pedal, but nothing that shows the engine held back
        let pedal_only = bare(
            "time_s,\"Engine speed [rpm]\",\"Vehicle speed [km/h]\",\"Accelerator pedal position D [%]\"",
            "3000,100,20",
        );
        let found = find(&pedal_only).unwrap();
        assert!(!found.has_throttle && !found.has_cuts && found.limits.is_empty());
        let said = lines(&Ok(found));
        assert_eq!(said.len(), 3, "{said:#?}");
        assert_eq!(
            said[1],
            "The speed limiter and the throttle held back could not be judged: this recording has no throttle, \
             timing or wide-band lambda column to show the engine being held back."
        );
        let no_throttle = bare(
            "time_s,\"Engine speed [rpm]\",\"Vehicle speed [km/h]\",\"Accelerator pedal position D [%]\",\"Timing advance [° before TDC]\"",
            "3000,100,20,25",
        );
        assert_eq!(
            lines(&find(&no_throttle))[1],
            "The throttle held back could not be judged: this recording has no throttle column."
        );
        // no pedal: it cannot tell, and says so
        let no_pedal = bare(
            "time_s,\"Engine speed [rpm]\",\"Vehicle speed [km/h]\"",
            "6300,60",
        );
        assert!(find(&no_pedal).is_err());
        assert_eq!(
            lines(&find(&no_pedal)),
            ["What limited the vehicle: cannot be told from this recording: it has no accelerator pedal column, so \
              nothing shows what was asked of the engine."]
        );
        assert_eq!(
            crate::drivelog::notes(&no_pedal),
            lines(&find(&no_pedal)),
            "the summary says so too"
        );
        assert_eq!(clock(7.4), "0:07");
        assert_eq!(clock(725.0), "12:05");
        assert_eq!(clock(3729.0), "1:02:09");
    }

    /// ICA-270, as my truck's limiter shows: it eases the throttle shut over a second, holds, lets the vehicle slow a few
    /// mph with the throttle still held back, and holds again. One touch of the speed limiter, from where the throttle
    /// began to close, never "traction control" in the middle. With the pedal let go between them, two things.
    #[test]
    fn a_limiter_that_lets_go_and_holds_again_is_one_touch() {
        let run = |lift: bool| {
            drive(0.5, 40.0, |t| {
                let (rpm, kmh, throttle) = match t {
                    t if t < 6.0 => return IDLE,
                    t if t < 16.0 => (4600.0, (t - 6.0) / 10.0 * 147.0, 60.0),
                    // easing shut: 50, 40, 30
                    t if t < 17.5 => (4900.0, 147.0, 50.0 - (t - 16.0) * 20.0),
                    t if t < 21.0 => (4900.0, 147.0, 20.0),
                    t if t < 26.0 => (4700.0, 137.0, 20.0),
                    _ => (4900.0, 146.0, 20.0),
                };
                let pedal = if lift && (22.0..24.0).contains(&t) {
                    15.0
                } else {
                    85.0
                };
                (rpm, kmh, pedal, throttle, 24.0, 0.88)
            })
        };
        let found = find(&run(false)).unwrap();
        assert_eq!(causes(&found), [Cause::SpeedLimiter], "{found:#?}");
        assert_eq!(found.limits[0].at, 16.0, "{found:#?}");
        assert!(find(&run(true)).unwrap().limits.len() > 1);
    }

    /// The summary of a recording's file (what the Logs page and `drive_logs` show) carries the verdict under the fuel
    /// trims, the speed in mph first, before the adapter's line; and for a recording with GPS the speed check after it.
    #[test]
    fn a_files_summary_carries_the_verdict() {
        let mut text = String::from(
            "# adapter: made-up adapter\ntime_s,\"Engine speed [rpm]\",\"Vehicle speed [km/h]\",\"Accelerator pedal position D [%]\",\"Throttle position [%]\",\"Short-term fuel trim, bank 1 [%]\",\"Long-term fuel trim, bank 1 [%]\",\"GPS latitude [°]\",\"GPS longitude [°]\",\"GPS speed [km/h]\"",
        );
        for i in 0..=60 {
            let t = i as f64 / 2.0;
            // a pull to 150 km/h, held there by the closed throttle from 20 s to 30 s; a GPS fix a second
            let (kmh, pedal, throttle) = if t < 2.0 {
                (0.0, 15.0, 15.0)
            } else if t < 20.0 {
                ((t - 2.0) / 18.0 * 150.0, 85.0, 90.0)
            } else {
                (150.0, 85.0, 20.0)
            };
            text.push_str(&format!(
                "\n{t:.2},3000,{kmh:.0},{pedal},{throttle},1.0,-4.0,{:.6},-110.0,{:.2}",
                45.0 + t.floor() * 1e-5,
                kmh / 0.95
            ));
        }
        let dir = crate::TestDir::new("limits");
        let file = dir.join("drive-made-up.csv");
        std::fs::write(&file, &text).unwrap();
        let out = crate::drivelog::summarize_file(&file).unwrap();
        let at = |part: &str| {
            out.find(part)
                .unwrap_or_else(|| panic!("{part:?} is missing from:\n{out}"))
        };
        let limit = at(
            "\nWhat limited the vehicle (pedal held open; a row every 0.50 s, so each lasted as long as said or up to \
             two rows longer):\n- at 0:20 for 10 s: looks like the vehicle speed limiter: 93 mph (150 km/h) as the \
             vehicle reports it, this recording's highest, at 3000 rpm; pedal 85 %, throttle 20 %, held back in 21 of \
             21 readings\nJudged by, with the pedal 30 points",
        );
        let speedo = at("\nVehicle speed against GPS over the whole drive: ");
        assert!(at("Long-term trims from start to end") < limit, "{out}");
        assert!(
            limit < speedo && speedo < at("\nRecorded through: made-up adapter."),
            "{out}"
        );
        assert_eq!(
            crate::drivelog::notes(&crate::drivelog::series(&text).unwrap()).len(),
            4,
            "a heading, a stretch and the rules, then the speed check"
        );
    }
}
