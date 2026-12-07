//! What the Tasks home's definition-free tasks run on a connected vehicle (ICA-144). Reads only: each asks service 09
//! (and the adapter's battery reading), nothing that `lock::changes_vehicle` counts as a change, and each answers in
//! lines of words. The tasks that only point to another page (Check my speedometer, Fuel trims by airflow) have nothing
//! to run here.

use crate::extflash;
use crate::link::Link;
use crate::preflight::{Reading, VoltSample};

/// The VIN as a line shows it: its last six characters only.
fn masked(vin: &str) -> String {
    let t: Vec<char> = vin.chars().collect();
    format!(
        "VIN ending {}",
        t[t.len().saturating_sub(6)..].iter().collect::<String>()
    )
}

/// Read my ECU's identity: the VIN (its end), each module's name, and its calibration ID and CVN.
pub fn identity(link: &mut dyn Link) -> Vec<String> {
    let mut v = Vec::new();
    match crate::j1979::vin(link) {
        Ok(Some(vin)) => v.push(masked(&vin)),
        Ok(None) => v.push("The vehicle gave no VIN.".into()),
        Err(e) => v.push(format!("The VIN was not read: {e}")),
    }
    if let Ok(names) = crate::j1979::ecu_names(link) {
        for (from, _, names) in names {
            v.push(format!("{from}: {}", names.join(", ")));
        }
    }
    let cal = crate::calibration::read(link);
    match cal.line() {
        Some(_) => v.push(format!(
            "Calibration: {}",
            crate::calibration::label(&cal.modules)
        )),
        None => v.push("The vehicle gave no calibration ID or CVN.".into()),
    }
    v
}

/// Before an outside tool's flash, one step at a time (ICA-258): the battery sampled `seconds` + 1 times a second
/// apart, then the calibration read and the report in words (ICA-117). A caller that must stay free between the
/// samples (the window's worker, which has other reads to answer) takes a reading when `due` says so and calls `finish`
/// once `done`; `flash_before` is the same run with the waiting done in place.
pub struct FlashBefore {
    count: usize,
    start_ms: Option<u64>,
    samples: Vec<VoltSample>,
    failed: Option<String>,
}

/// The gap between the battery readings.
pub const SAMPLE_GAP_MS: u64 = 1000;

impl FlashBefore {
    /// A run that will take `seconds` + 1 readings.
    pub fn new(seconds: usize) -> FlashBefore {
        FlashBefore {
            count: seconds + 1,
            start_ms: None,
            samples: Vec::new(),
            failed: None,
        }
    }

    /// Whether every reading is in, or one could not be taken (the window is then unreadable, as `sample_supply` has it).
    pub fn done(&self) -> bool {
        self.failed.is_some() || self.samples.len() >= self.count
    }

    /// How long until the next reading is due, at `now_ms` (0: now).
    pub fn wait_ms(&self, now_ms: u64) -> u64 {
        match (self.start_ms, self.samples.last()) {
            (Some(start), Some(last)) => {
                (start + last.at_ms + SAMPLE_GAP_MS).saturating_sub(now_ms)
            }
            _ => 0,
        }
    }

    /// Takes the next reading through `link` when it is due at `now_ms`; says whether it took one.
    pub fn step(&mut self, link: &mut dyn Link, now_ms: u64) -> bool {
        if self.done() || self.wait_ms(now_ms) > 0 {
            return false;
        }
        let start = *self.start_ms.get_or_insert(now_ms);
        match extflash::adapter_volts(link) {
            Reading::Got(volts) => self.samples.push(VoltSample {
                at_ms: now_ms.saturating_sub(start),
                volts,
            }),
            Reading::Unreadable(why) => {
                self.failed = Some(format!("reading {} failed: {why}", self.samples.len() + 1))
            }
        }
        true
    }

    /// The report: the battery over its window, the calibration read through `link`, the rest left to confirm.
    pub fn finish(self, link: &mut dyn Link) -> Vec<String> {
        let window = match self.failed {
            Some(why) => Reading::Unreadable(why),
            None => Reading::Got(self.samples),
        };
        extflash::before(link, &window, None, None).report.lines()
    }
}

/// Before an outside tool's flash: the battery sampled `seconds` + 1 times a second apart (`sleep` waits), the
/// calibration read, and the report in words (ICA-117).
pub fn flash_before(
    link: &mut dyn Link,
    seconds: usize,
    sleep: &mut dyn FnMut(u64),
    now_ms: &mut dyn FnMut() -> u64,
) -> Vec<String> {
    let mut run = FlashBefore::new(seconds);
    while !run.done() {
        let now = now_ms();
        match run.wait_ms(now) {
            0 => {
                run.step(link, now);
            }
            wait => sleep(wait),
        }
    }
    run.finish(link)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ecuswap::ReadLink;
    use crate::elm::Elm;
    use crate::sim::SimCar;

    fn guarded() -> ReadLink {
        ReadLink::new(
            Box::new(Elm::connect(Box::new(SimCar::new())).unwrap()),
            &[],
        )
    }

    #[test]
    fn the_identity_task_reads_the_simulated_ecu_and_sends_no_change() {
        let mut link = guarded();
        let said = identity(&mut link).join("\n");
        assert!(
            said.contains("7E8 ICARUS-SIM-CAL01 (CVN 1CA50F3E)"),
            "{said}"
        );
        assert!(said.contains("VIN ending"), "{said}");
        assert!(!link.sent().is_empty());
        assert!(link
            .sent()
            .iter()
            .all(|(_, d)| !crate::lock::changes_vehicle(d)));
    }

    /// ICA-258: the check taken a step at a time (the window's worker): one reading when one is due, none before, the
    /// report only after the last, and the same words the in-place run gives.
    #[test]
    fn the_flash_check_can_be_taken_a_reading_at_a_time() {
        let mut link = guarded();
        let mut run = FlashBefore::new(2);
        assert_eq!(run.wait_ms(0), 0, "the first reading is due at once");
        assert!(run.step(&mut link, 100));
        assert!(!run.step(&mut link, 600), "not due for another second");
        assert_eq!(run.wait_ms(600), 500);
        assert!(!run.done());
        assert!(run.step(&mut link, 1100));
        assert!(run.step(&mut link, 2100));
        assert!(run.done());
        assert!(!run.step(&mut link, 3100), "nothing after the last");
        let said = run.finish(&mut link).join("\n");
        assert!(said.contains("battery level and steadiness"), "{said}");
        assert!(said.contains("pass    calibration ID and CVN"), "{said}");
    }

    #[test]
    fn the_flash_task_reports_each_measured_item_and_the_rest_as_confirm() {
        let mut link = guarded();
        let clock = std::cell::Cell::new(0u64);
        let said = flash_before(
            &mut link,
            5,
            &mut |ms| clock.set(clock.get() + ms),
            &mut || clock.get(),
        )
        .join("\n");
        assert_eq!(clock.get(), 5000);
        // the simulated battery is 12.6 V, not the flash-rated supply: a fail, in words
        assert!(
            said.contains("FAIL    battery level and steadiness"),
            "{said}"
        );
        assert!(said.contains("pass    calibration ID and CVN"), "{said}");
        assert_eq!(said.matches("confirm ").count(), extflash::CONFIRM.len());
        assert!(link
            .sent()
            .iter()
            .all(|(_, d)| !crate::lock::changes_vehicle(d)));
    }
}
