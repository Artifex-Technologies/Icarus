//! What the Tasks home's definition-free tasks run on a connected vehicle (ICA-144). Reads only: each asks service 09
//! (and the adapter's battery reading), nothing that `lock::changes_vehicle` counts as a change, and each answers in
//! lines of words. The tasks that only point to another page (Check my speedometer, Fuel trims by airflow) have nothing
//! to run here.

use crate::extflash;
use crate::link::Link;
use crate::preflight::Reading;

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

/// Before an outside tool's flash: the battery sampled `seconds` + 1 times a second apart (`sleep` waits), the
/// calibration read, and the report in words (ICA-117).
pub fn flash_before(
    link: &mut dyn Link,
    seconds: usize,
    sleep: &mut dyn FnMut(u64),
    now_ms: &mut dyn FnMut() -> u64,
) -> Vec<String> {
    let window = {
        let mut read = || -> Reading<f64> { extflash::adapter_volts(link) };
        extflash::sample_supply(&mut read, seconds + 1, 1000, sleep, now_ms)
    };
    extflash::before(link, &window, None, None).report.lines()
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
