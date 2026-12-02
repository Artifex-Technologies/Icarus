//! How far the speed the vehicle reports (PID 0D) is off, from a whole drive recorded with GPS (ICA-116). The needle on
//! the dash is driven separately and may read otherwise; it is the reported speed the engine computer shifts and
//! limits by. `icarus gps speed` averages while a steady speed is held; this takes every GPS fix of a recording
//! instead, speeding up and slowing down included, by fitting
//!
//! ```text
//! vehicle speed(t) = k x GPS speed(t - lag)
//! ```
//!
//! The lag is scanned from `LAG_FROM` to `LAG_TO` in steps of `LAG_STEP`; at each, `k` is the least-squares slope
//! through zero over the fixes above `MIN_KMH` (19 mph), and the lag with the lowest residual (RMS) wins. A recording
//! repeats a fix in its rows for up to 3 s (`gps::Follower`), so only a row whose GPS cells changed since the row just
//! before counts as a fix; the vehicle's speed (PID 0D, whole km/h) is read off its own rows by a straight line between
//! them. The same fixes are used at every lag (one that the vehicle's rows do not cover over the whole range is left
//! out), so the residuals compare.
//!
//! When a fix came is known only to within a sweep. The recorder (`drive::Recorder::sweep`) stamps a row when its sweep
//! begins, reads the vehicle's speed first, and takes the GPS cells when the sweep ends, about when the next row
//! begins: so a fix that a row is the first to show is timed halfway between that row and the next. Through a slow
//! adapter (a row a second) that leaves each fix half a second uncertain either way. The lag is then good to half a
//! row and no better (`Fit::lag_within_s`, said with it): a receiver's fix a second and a row a second fall at much
//! the same place in every row, so the fixes do not even it out. The error `k` feels it little: with a row a second
//! and the speed changing hard throughout, it came out about 0.2 points low in the tests (straight lines between rows
//! a second apart cut the corners of the speed), with two rows a second or more within 0.05. A file from
//! `icarus obd live --csv`, which stamps a row when its sweep ends and may pause between sweeps (`--every`), reads its
//! lag short by that pause.
//!
//! What it gives: the error in percent (`k` - 1: negative reads low, as taller tires make it), the lag as recorded
//! (the vehicle's own delay less the receiver's), and the spread left after the fit. For checking a tire and gear
//! correction against the road (`icarus tires`), and later a tuner's speed calibration. Positions are not used beyond
//! telling one fix from the next, and nothing is written. Ordinary least squares, written for Icarus.

use super::Series;

/// Fixes at or below this GPS speed are left out (km/h: 19 mph), where a few km/h of noise is a large share.
pub const MIN_KMH: f64 = 19.0 * 1.609_344;
/// The lags tried, seconds: how long the vehicle's reading trails GPS (negative: GPS trails).
pub const LAG_FROM: f64 = -0.5;
pub const LAG_TO: f64 = 1.5;
pub const LAG_STEP: f64 = 0.01;
/// Fewer fixes than this above `MIN_KMH`: no figure, a message.
pub const MIN_FIXES: usize = 30;
/// The vehicle's speed is not read between two of its rows further apart than this (seconds: the adapter dropped, or
/// the recording paused), and a fix counts as new only when the rows before and after it are no further away. A
/// recording through a slow adapter has a row a second or so.
pub const GAP_S: f64 = 3.0;
/// The lag is told only when the worst lag tried fits this much worse than the best (km/h, RMS): at one steady speed
/// every lag fits alike.
pub const LAG_SEEN_KMH: f64 = 0.1;

/// The fit over one recording.
#[derive(Clone, Debug, PartialEq)]
pub struct Fit {
    /// The vehicle's speed over GPS speed: 0.945 reads 5.5 % low.
    pub k: f64,
    /// How long the vehicle's reading trails GPS, seconds; None when the speed never changed enough to tell.
    pub lag_s: Option<f64>,
    /// How far off the lag may be either way, seconds: half the usual time from one row to the next, since a fix is timed
    /// only to within a row. (Where rows and fixes come at nearly the same pace, a fix falls at much the same place in
    /// every row, and the fixes do not even it out.)
    pub lag_within_s: f64,
    /// The lag sits at an end of the range tried: the real one may lie outside it.
    pub lag_at_edge: bool,
    /// What is left after the fit (RMS), km/h.
    pub spread_kmh: f64,
    /// The GPS fixes it is fitted over.
    pub fixes: usize,
}

impl Fit {
    /// The error in percent: negative reads low.
    pub fn percent(&self) -> f64 {
        (self.k - 1.0) * 100.0
    }
}

/// Whether the recording was made with GPS (it has a GPS speed column).
pub fn has_gps(s: &Series) -> bool {
    s.find(&["gps speed"]).is_some()
}

/// The GPS fixes of a recording: (when, GPS speed in km/h), one per change of the GPS cells.
fn fixes(s: &Series, speed: usize) -> Vec<(f64, f64)> {
    let cols = [
        Some(speed),
        s.find(&["gps latitude"]),
        s.find(&["gps longitude"]),
    ];
    let cells = |i: usize| cols.map(|c| c.and_then(|c| s.cols[c][i]));
    let near = |a: usize, b: usize| (0.0..=GAP_S).contains(&(s.t[b] - s.t[a]));
    let mut out = Vec::new();
    for i in 1..s.t.len().saturating_sub(1) {
        let (before, now) = (cells(i - 1), cells(i));
        if let Some(g) = now[0].filter(|g| g.is_finite()) {
            if now != before && near(i - 1, i) && near(i, i + 1) {
                // a row's time is its sweep's start, and its GPS cells are taken when the sweep ends, which is about
                // when the next begins: a fix this row is the first to show came between this row's time and the
                // next's, halfway on average
                out.push(((s.t[i] + s.t[i + 1]) / 2.0, g));
            }
        }
    }
    out
}

/// The fit for a recording as columns. An error in words when it has no GPS or vehicle speed, too few fixes above
/// 19 mph, or a vehicle that reports no speed while GPS has it moving.
pub fn fit(s: &Series) -> Result<Fit, String> {
    let gps = s
        .find(&["gps speed"])
        .ok_or("this recording has no GPS speed (record with GPS: the window's GPS setting, or --gps SOURCE)")?;
    let own = s
        .find(&["vehicle speed"])
        .ok_or("this recording has no vehicle speed")?;
    // the vehicle's speed as points in time
    let pts: Vec<(f64, f64)> = (0..s.t.len())
        .filter_map(|i| Some((s.t[i], s.cols[own][i].filter(|v| v.is_finite())?)))
        .collect();
    // the fixes above 19 mph that the vehicle's rows cover over every lag tried: (when, GPS speed, the point at or
    // before the earliest moment asked of it)
    let mut fixes: Vec<(f64, f64, usize)> = Vec::new();
    for (t, g) in fixes_above(s, gps) {
        let (from, to) = (t + LAG_FROM, t + LAG_TO);
        let after = pts.partition_point(|p| p.0 <= from);
        let Some(first) = after.checked_sub(1) else {
            continue;
        };
        let last = pts.partition_point(|p| p.0 < to);
        if last >= pts.len() {
            continue;
        }
        if pts[first..=last]
            .windows(2)
            .all(|w| w[1].0 - w[0].0 <= GAP_S)
        {
            fixes.push((t, g, first));
        }
    }
    if fixes.len() < MIN_FIXES {
        return Err(format!(
            "only {} GPS fix{} above 19 mph ({MIN_KMH:.0} km/h) with the vehicle's speed around {}: {MIN_FIXES} or more are needed",
            fixes.len(),
            if fixes.len() == 1 { "" } else { "es" },
            if fixes.len() == 1 { "it" } else { "them" },
        ));
    }
    let sgg: f64 = fixes.iter().map(|f| f.1 * f.1).sum();
    let steps = ((LAG_TO - LAG_FROM) / LAG_STEP).round() as usize;
    // (lag, k, residual RMS) at each lag; each fix's place among the points only moves forward as the lag grows
    let mut at: Vec<usize> = fixes.iter().map(|f| f.2).collect();
    let mut tried: Vec<(f64, f64, f64)> = Vec::with_capacity(steps + 1);
    for j in 0..=steps {
        let lag = LAG_FROM + j as f64 * LAG_STEP;
        let (mut sog, mut soo) = (0.0, 0.0);
        for (f, i) in fixes.iter().zip(at.iter_mut()) {
            let x = f.0 + lag;
            while *i + 2 < pts.len() && pts[*i + 1].0 <= x {
                *i += 1;
            }
            let (a, b) = (pts[*i], pts[(*i + 1).min(pts.len() - 1)]);
            let o = if b.0 > a.0 {
                a.1 + (b.1 - a.1) * ((x - a.0) / (b.0 - a.0)).clamp(0.0, 1.0)
            } else {
                a.1
            };
            sog += o * f.1;
            soo += o * o;
        }
        let k = sog / sgg;
        let rms = ((soo - k * sog).max(0.0) / fixes.len() as f64).sqrt();
        tried.push((lag, k, rms));
    }
    let best = tried
        .iter()
        .copied()
        .min_by(|a, b| a.2.total_cmp(&b.2))
        .ok_or("no lag tried")?;
    let worst = tried.iter().map(|t| t.2).fold(0.0, f64::max);
    let seen = worst - best.2 >= LAG_SEEN_KMH;
    // no lag to tell (one steady speed): the figures at no lag
    let (lag, k, rms) = if seen {
        best
    } else {
        tried
            .iter()
            .copied()
            .min_by(|a, b| a.0.abs().total_cmp(&b.0.abs()))
            .unwrap_or(best)
    };
    if k < 0.1 {
        return Err(
            "the vehicle reported next to no speed while GPS had it moving: its speed signal is missing, which is a \
             fault and not an error of its reading"
                .into(),
        );
    }
    // the usual time from one row to the next (the median)
    let mut steps: Vec<f64> =
        s.t.windows(2)
            .map(|w| w[1] - w[0])
            .filter(|d| (0.0..=GAP_S).contains(d))
            .collect();
    steps.sort_by(f64::total_cmp);
    let row_s = steps.get(steps.len() / 2).copied().unwrap_or(0.0);
    Ok(Fit {
        k,
        lag_s: seen.then_some(lag),
        lag_within_s: row_s / 2.0,
        lag_at_edge: seen && (lag <= LAG_FROM + LAG_STEP / 2.0 || lag >= LAG_TO - LAG_STEP / 2.0),
        spread_kmh: rms,
        fixes: fixes.len(),
    })
}

fn fixes_above(s: &Series, gps: usize) -> impl Iterator<Item = (f64, f64)> {
    fixes(s, gps).into_iter().filter(|f| f.1 > MIN_KMH)
}

/// The fit in words, mph first: the error, what the vehicle reports at a true 65 mph, the lag and the spread. The speed
/// is the one the vehicle reports (PID 0D); the needle on the dash is driven separately and may read otherwise.
pub fn words(f: &Fit) -> String {
    let pct = f.percent();
    let reads = if pct.abs() < 0.05 {
        "matches GPS (within 0.1 %)".to_string()
    } else {
        format!(
            "reads {:.1} % {} against GPS",
            pct.abs(),
            if pct < 0.0 { "low" } else { "high" }
        )
    };
    let mut o = format!(
        "Vehicle speed against GPS over the whole drive: the speed the vehicle reports (PID 0D; the dash needle may \
         differ) {reads} ({} GPS fixes above 19 mph). At a true 65 mph (105 km/h) it reports {:.1} mph ({:.1} km/h); the \
         real speed is the reported one x {:.3}.",
        f.fixes,
        65.0 * f.k,
        65.0 * 1.609_344 * f.k,
        1.0 / f.k
    );
    match f.lag_s {
        Some(l) if l >= 0.0 => o.push_str(&format!(
            " The vehicle's reading trails GPS by {:.0} ms",
            l * 1000.0
        )),
        Some(l) => o.push_str(&format!(
            " GPS trails the vehicle's reading by {:.0} ms",
            -l * 1000.0
        )),
        None => o.push_str(" The speed never changed enough to time one against the other"),
    }
    if f.lag_s.is_some() {
        // a fix is timed only to within a row
        o.push_str(&format!(
            ", give or take {:.0} ms (a row every {:.2} s)",
            (f.lag_within_s * 1000.0).max(LAG_STEP * 1000.0),
            f.lag_within_s * 2.0
        ));
    }
    o.push_str(&format!(
        "; spread after the fit {}.",
        crate::units::both("km/h", f.spread_kmh, 1)
    ));
    if f.lag_at_edge {
        o.push_str(&format!(
            " That lag is the end of the range tried ({LAG_FROM} to {LAG_TO} s): the two may be further apart in this \
             recording, so take the figures with care."
        ));
    }
    o
}

/// The summary's line for a recording: the fit in words, or why there is none; nothing for a recording without GPS.
pub fn lines(s: &Series) -> Vec<String> {
    if !has_gps(s) {
        return Vec::new();
    }
    vec![match fit(s) {
        Ok(f) => words(&f),
        Err(e) => format!("Vehicle speed against GPS over the whole drive: no figure, {e}."),
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up drive recorded with GPS at 20 rows a second (`drive_at` with a sweep of 50 ms).
    fn drive(secs: f64, k: f64, lag: f64, true_kmh: impl Fn(f64) -> f64) -> Series {
        drive_at(secs, 0.05, k, lag, true_kmh)
    }

    /// A made-up drive as the recorder writes one, a sweep (and so a row) every `sweep` seconds or so: `true_kmh(t)` is
    /// the real speed; the vehicle reports `k` times what it was `lag` seconds ago in whole km/h, read as the sweep
    /// begins (the row's time); the receiver gives a fix a second (0.37 s into each), and a row holds the latest one
    /// when its sweep ends, which is when the next row begins.
    fn drive_at(secs: f64, sweep: f64, k: f64, lag: f64, true_kmh: impl Fn(f64) -> f64) -> Series {
        let mut text = String::from(
            "time_s,\"Engine speed [rpm]\",\"Vehicle speed [km/h]\",\"GPS latitude [°]\",\"GPS longitude [°]\",\"GPS speed [km/h]\"",
        );
        // the sweeps do not all take the same time
        let at = |i: usize| i as f64 * sweep + 0.2 * sweep * (i as f64).sin();
        for i in 0..(secs / sweep) as usize {
            let t = at(i);
            let own = (k * true_kmh(t - lag)).max(0.0).round();
            let fix = (at(i + 1) - 0.37).floor() + 0.37;
            if fix < 0.0 {
                text.push_str(&format!("\n{t:.2},2000,{own:.0},,,"));
                continue;
            }
            text.push_str(&format!(
                "\n{t:.2},2000,{own:.0},{:.6},{:.6},{:.6}",
                45.0 + fix * 1e-5,
                -110.0,
                true_kmh(fix).max(0.0)
            ));
        }
        crate::drivelog::series(&text).unwrap()
    }

    /// Town and highway: 40 to 120 km/h, speeding up and slowing down all the time.
    fn mixed(t: f64) -> f64 {
        80.0 + 30.0 * (t / 40.0 * std::f64::consts::TAU).sin()
            + 10.0 * (t / 7.0 * std::f64::consts::TAU).sin()
    }

    /// ICA-116's done: a recording that reads 5.5 % low and trails GPS by 300 ms gives both back, within 0.2 % and
    /// 50 ms.
    #[test]
    fn a_low_reading_with_a_lag_is_recovered() {
        let s = drive(300.0, 0.945, 0.3, mixed);
        let f = fit(&s).unwrap();
        assert!((f.percent() + 5.5).abs() < 0.2, "{} %", f.percent());
        let lag = f.lag_s.unwrap();
        assert!((lag - 0.3).abs() <= 0.05, "{lag} s");
        assert!(!f.lag_at_edge);
        assert!(f.fixes > 250, "{}", f.fixes);
        assert!(
            f.spread_kmh < 0.6,
            "whole km/h and a fix a second leave little: {}",
            f.spread_kmh
        );
        let w = words(&f);
        assert!(w.contains("reads 5.5 % low against GPS"), "{w}");
        assert!(
            w.starts_with(
                "Vehicle speed against GPS over the whole drive: the speed the vehicle reports (PID 0D; the dash \
                 needle may differ) reads 5.5 % low against GPS ("
            ),
            "{w}"
        );
        assert!(
            w.contains("At a true 65 mph (105 km/h) it reports 61.4 mph"),
            "{w}"
        );
        assert!(
            w.contains("the real speed is the reported one x 1.058"),
            "{w}"
        );
        assert!(w.contains("trails GPS by 3"), "{w}");
        assert_eq!(lines(&s), vec![w]);
        // a reading that runs high and ahead of the receiver, as shorter gearing and a slow receiver give
        let f = fit(&drive(300.0, 1.1, -0.2, mixed)).unwrap();
        assert!((f.percent() - 10.0).abs() < 0.2, "{} %", f.percent());
        assert!((f.lag_s.unwrap() + 0.2).abs() <= 0.05, "{:?}", f.lag_s);
        assert!(
            words(&f).contains("GPS trails the vehicle's reading by"),
            "{}",
            words(&f)
        );
        // exact, no lag
        let f = fit(&drive(300.0, 1.0, 0.0, mixed)).unwrap();
        assert!(f.percent().abs() < 0.2 && f.lag_s.unwrap().abs() <= 0.05);
    }

    /// Through a slow adapter a recording's rows are half a second to over a second apart: when each fix came is known
    /// only to within that row, so the lag is good to half a row either way and says so, and over a 20-minute drive
    /// of hard speed changes the error still comes back within 0.3 points (a little low: straight lines between rows
    /// a second apart cut the corners of the speed).
    #[test]
    fn a_row_a_second_still_gives_the_error() {
        for (sweep, k, lag) in [(1.0, 0.945, 0.3), (0.5, 0.945, 0.3), (1.2, 1.1, 0.1)] {
            let f = fit(&drive_at(1200.0, sweep, k, lag, mixed)).unwrap();
            let want = (k - 1.0) * 100.0;
            assert!(
                (f.percent() - want).abs() < if sweep <= 0.5 { 0.05 } else { 0.3 },
                "a row every {sweep} s: {} %, {want} wanted",
                f.percent()
            );
            assert!(
                (f.lag_within_s - sweep / 2.0).abs() < 0.02,
                "half a row of {sweep} s: {}",
                f.lag_within_s
            );
            let got = f.lag_s.unwrap();
            assert!(
                (got - lag).abs() <= f.lag_within_s,
                "a row every {sweep} s: lag {got} s, {lag} wanted within {}",
                f.lag_within_s
            );
            assert!(!f.lag_at_edge);
            assert!(f.fixes > 800, "{}", f.fixes);
        }
        let w = words(&fit(&drive_at(1200.0, 1.0, 0.945, 0.3, mixed)).unwrap());
        assert!(
            w.contains(", give or take 500 ms (a row every 1.00 s)"),
            "{w}"
        );
    }

    /// ICA-116's done: too few fixes above 19 mph give a message, never a number. So does a recording without GPS,
    /// and the summary says nothing for that one.
    #[test]
    fn too_little_to_fit_is_said() {
        // a crawl through a parking lot: never above 19 mph
        let slow = drive(120.0, 0.945, 0.3, |t| 15.0 + 8.0 * (t / 9.0).sin());
        let e = fit(&slow).unwrap_err();
        assert!(e.contains("only 0 GPS fixes above 19 mph"), "{e}");
        assert!(e.contains("30 or more are needed"), "{e}");
        assert_eq!(
            lines(&slow),
            vec![format!(
                "Vehicle speed against GPS over the whole drive: no figure, {e}."
            )]
        );
        // twenty seconds of highway: 20 fixes at most
        let short = drive(20.0, 0.945, 0.3, mixed);
        let e = fit(&short).unwrap_err();
        assert!(
            e.contains("GPS fixes above 19 mph") && !e.contains("only 0"),
            "{e}"
        );
        // no GPS at all
        let bare = crate::drivelog::series(
            "time_s,\"Engine speed [rpm]\",\"Vehicle speed [km/h]\"\n0,2000,100\n1,2000,100\n",
        )
        .unwrap();
        assert!(fit(&bare).unwrap_err().contains("no GPS speed"));
        assert!(lines(&bare).is_empty() && !has_gps(&bare));
    }

    /// One steady speed gives the error but no lag (every lag fits alike), and says so; a repeated fix is counted once
    /// (a fix a second for 200 s is 200 fixes, not 4000 rows); a vehicle that reports no speed is a fault, not an
    /// error of 100 %.
    #[test]
    fn a_steady_speed_gives_the_error_without_a_lag() {
        let s = drive(200.0, 0.945, 0.3, |_| 100.0);
        let f = fit(&s).unwrap();
        // 94.5 rounds to 95 (or 94) in whole km/h: half a percent is all one steady speed can tell
        assert!((f.percent() + 5.5).abs() < 0.6, "{} %", f.percent());
        assert_eq!(f.lag_s, None);
        assert!(!f.lag_at_edge);
        assert!((190..=200).contains(&f.fixes), "{}", f.fixes);
        assert!(
            words(&f).contains("The speed never changed enough to time one against the other"),
            "{}",
            words(&f)
        );
        let dead = drive(200.0, 0.0, 0.0, mixed);
        assert!(fit(&dead)
            .unwrap_err()
            .contains("its speed signal is missing"));
    }

    /// A gap in the recording (the adapter dropped for ten seconds) is not bridged: the fixes beside it are left out,
    /// and the rest still fit.
    #[test]
    fn a_gap_in_the_rows_is_not_bridged() {
        let whole = drive(300.0, 0.945, 0.3, mixed);
        let mut gapped = whole.clone();
        let keep: Vec<bool> = whole
            .t
            .iter()
            .map(|t| !(100.0..110.0).contains(t))
            .collect();
        let mut i = 0;
        gapped.t.retain(|_| {
            i += 1;
            keep[i - 1]
        });
        for c in gapped.cols.iter_mut() {
            let mut i = 0;
            c.retain(|_| {
                i += 1;
                keep[i - 1]
            });
        }
        let (a, b) = (fit(&whole).unwrap(), fit(&gapped).unwrap());
        assert!(
            b.fixes < a.fixes - 9 && b.fixes > a.fixes - 16,
            "{} of {}",
            b.fixes,
            a.fixes
        );
        assert!((b.percent() + 5.5).abs() < 0.2 && (b.lag_s.unwrap() - 0.3).abs() <= 0.05);
    }
}
