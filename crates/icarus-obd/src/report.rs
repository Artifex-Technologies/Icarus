//! A diagnostic report: everything a code read found, in one Markdown file to keep, print or show a mechanic: the vehicle
//! (the OBD standard it meets), the check-engine light and monitors (since codes were cleared, and this drive cycle),
//! whether the codes were cleared recently, the monitors' in-use counters, every code with its meaning, where to start
//! and the parts usually involved (with search and parts links), the freeze frame, a misfire summary, the modules (each
//! code with the module's own snapshot records beside it) and a snapshot of live values. Reports hold the VIN: they are
//! saved on this computer (`~/Documents/Icarus/reports` by default) and never sent anywhere.

use crate::dtc;
use crate::elm::ObdError;
use crate::garage::{self, Described};
use crate::j1979::{self, DtcKind, FreezeFrame, Monitors};
use crate::link::Link;
use crate::lookup;
use crate::uds;
use crate::vehicles::{self, ModuleAddr, Profile};
use crate::vin::{self, VinInfo};
use std::fmt::Write;
use std::path::PathBuf;

/// A module that answered: where, its identity values, and its codes.
pub type ModuleFound = (
    ModuleAddr,
    Vec<(&'static str, String)>,
    crate::uds::CodesRead,
);

#[derive(Clone, Default)]
pub struct Diagnosis {
    pub when: String,
    pub vin: Option<String>,
    /// The VIN each module answering 09 02 gave, by its answer ID (`j1979::vins`; `vin` is the first).
    pub vins: Vec<(String, String)>,
    pub vin_info: Option<VinInfo>,
    pub vehicle: Option<Described>,
    pub profile: Option<Profile>,
    pub adapter: String,
    pub protocol: String,
    pub voltage: Option<f64>,
    /// Why the read stopped before it was whole (a battery that fell, `lowbattery`), if it did.
    pub stopped: Option<String>,
    pub monitors: Vec<(String, Monitors)>,
    /// This drive cycle's monitors (01 PID 41), per module as `monitors` names it; none from a vehicle without it.
    pub cycle: Vec<(String, j1979::CycleMonitors)>,
    /// The OBD standard each module says the vehicle meets (01 PID 1C; `j1979::obd_standard` names it).
    pub standards: Vec<(String, u8)>,
    /// The monitors' in-use performance counters (09 PID 08, or 0B on a diesel).
    pub in_use: Vec<j1979::InUse>,
    /// Whether the codes were cleared recently (ICA-174), when the counters could be asked.
    pub cleared: Option<crate::cleared::Cleared>,
    pub fuel_system: Option<&'static str>,
    /// (kind, module, codes) from the standard OBD-II services.
    pub codes: Vec<(&'static str, String, Vec<String>)>,
    pub freeze: Vec<FreezeFrame>,
    pub modules: Vec<ModuleFound>,
    /// Per module (by request ID), the identification values it refused (and why) or did not answer
    /// (`uds::module_identity_notes`): what a vehicle does not give is as telling as what it gives.
    pub module_notes: Vec<(u32, Vec<String>)>,
    /// Per module (its request ID and address byte), the snapshot records it keeps with the codes it shows, and why
    /// there are none where that is worth saying (`snapshot`, ICA-176).
    pub snapshots: Vec<(u32, Option<u8>, crate::snapshot::ModuleSnapshots)>,
    pub snapshot: Vec<(u8, f64)>,
    /// What else the answers behind the snapshot held (targets, bank 2, turbo B), and the fuel in words (ICA-300).
    pub parts: Vec<crate::j1979_parts::Value>,
    pub fuel: Option<&'static str>,
    /// On-board test results (service 06; CAN vehicles).
    pub selftests: Vec<crate::mode06::TestResult>,
    /// Why Mode 06 was not read, when it was not (a vehicle not on CAN): the misfire summary then says so, instead of
    /// saying the vehicle keeps no misfire tests.
    pub selftests_unread: Option<String>,
    /// Each module's calibration IDs and verification numbers (service 09 PIDs 04 and 06): which software it runs, and
    /// whether it has been changed (a tune changes the CVN).
    pub calibrations: Vec<(String, Vec<String>, Vec<String>)>,
}

/// The local date and time, "2026-11-07 19:40".
pub fn now() -> String {
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}",
            tm.tm_year + 1900,
            tm.tm_mon + 1,
            tm.tm_mday,
            tm.tm_hour,
            tm.tm_min
        )
    }
}

/// Everything the standard services give (and, with `scan`, every module of the profile), read-only.
pub fn collect(
    elm: &mut dyn Link,
    profiles: &[Profile],
    scan: bool,
) -> Result<Diagnosis, ObdError> {
    collect_watched(elm, profiles, scan, &mut crate::lowbattery::Watch::off())
}

/// `collect`, stopped when the battery falls too low (ICA-306): what was read until then is given, with why it stopped.
pub fn collect_watched(
    elm: &mut dyn Link,
    profiles: &[Profile],
    scan: bool,
    battery: &mut crate::lowbattery::Watch,
) -> Result<Diagnosis, ObdError> {
    let mut d = Diagnosis {
        when: now(),
        adapter: elm.adapter(),
        protocol: elm.protocol().describe().to_string(),
        voltage: elm.voltage(),
        ..Default::default()
    };
    // each module's 09 02 answer: the first names the vehicle, all count toward the modules' VIN check (ICA-178)
    d.vins = j1979::vins(elm)?;
    d.vin = d.vins.first().map(|v| v.1.clone());
    if let Some(v) = &d.vin {
        d.vin_info = vin::decode(v).ok();
        d.profile = vehicles::for_vin(profiles, v).cloned();
        d.vehicle = garage::get(v);
    }
    if let Ok(a) = elm.request(&[0x01, 0x01]) {
        for x in a
            .iter()
            .filter(|x| x.data.len() >= 6 && x.data[..2] == [0x41, 0x01])
        {
            if let Some(m) = j1979::monitors(&x.data[2..]) {
                d.monitors.push((format!("{} ({})", x.module(), x.from), m));
            }
        }
    }
    d.fuel_system = elm
        .request(&[0x01, 0x03])
        .ok()
        .and_then(|a| {
            a.into_iter()
                .find(|x| x.data.len() >= 3 && x.data[..2] == [0x41, 0x03])
        })
        .map(|x| j1979::fuel_system(x.data[2]));
    // ICA-173 and ICA-174: the standard the vehicle meets, this drive cycle's monitors, the in-use counters, and whether
    // the codes were cleared recently. A vehicle that gives none of them leaves each empty.
    let extras = Extras::read(elm, &d.monitors);
    d.standards = extras.standards;
    d.cycle = extras.cycle;
    d.in_use = extras.in_use;
    d.cleared = extras.cleared;
    let cvns = j1979::cvns(elm).unwrap_or_default();
    d.calibrations = j1979::calibration_ids(elm)
        .unwrap_or_default()
        .into_iter()
        .map(|(from, module, ids)| {
            // every CVN from that module (older buses send each in its own message)
            let cvn = cvns
                .iter()
                .filter(|c| c.0 == from)
                .flat_map(|c| c.1.iter().cloned())
                .collect();
            (format!("{module} ({from})"), ids, cvn)
        })
        .collect();
    for (kind, label) in [
        (DtcKind::Stored, "stored"),
        (DtcKind::Pending, "pending"),
        (DtcKind::Permanent, "permanent"),
    ] {
        for (from, module, list) in j1979::dtcs(elm, kind)? {
            if !list.is_empty() {
                d.codes.push((label, format!("{module} ({from})"), list));
            }
        }
    }
    d.freeze = j1979::freeze_frame(elm)?;
    d.stopped = battery.stops(elm);
    if d.stopped.is_some() {
        return Ok(d);
    }
    (d.selftests, d.selftests_unread) = selftests(elm);
    for p in [0x05, 0x0C, 0x04, 0x06, 0x07, 0x08, 0x09, 0x0F, 0x42, 0x44] {
        if let Ok(r) = j1979::read(elm, p) {
            if let Some(x) = r.iter().find(|x| x.from == "7E8").or(r.first()) {
                d.snapshot.push((p, x.value));
            }
        }
    }
    // then every other value the engine offers and Icarus knows (ICA-300)
    let offered = j1979::supported(elm).unwrap_or_default();
    if let Some((_, _, pids)) = offered.iter().find(|o| o.0 == "7E8").or(offered.first()) {
        let rest: Vec<u8> = pids
            .iter()
            .copied()
            .filter(|p| j1979::pid(*p).is_some() && !d.snapshot.iter().any(|s| s.0 == *p))
            .collect();
        for group in rest.chunks(j1979::PIDS_PER_REQUEST) {
            for (p, r) in j1979::read_many(elm, group).unwrap_or_default() {
                if let Some(x) = r.iter().find(|x| x.from == "7E8").or(r.first()) {
                    d.snapshot.push((p, x.value));
                }
            }
        }
        (d.parts, d.fuel) = crate::j1979_parts::read(elm, pids);
    }
    if scan {
        let profile = d
            .profile
            .clone()
            .or_else(|| vehicles::find(profiles, "generic").ok().cloned());
        let protocol = elm.protocol();
        // what the modules' snapshot records are gated and decoded by (ICA-176), found once
        let snapshots =
            crate::snapshot::Context::for_vehicle(elm, profiles, crate::fence::current());
        for m in profile
            .as_ref()
            .map(|p| vehicles::candidates_on(p, protocol))
            .unwrap_or_default()
        {
            if m.unreachable(elm.reach()).is_some() {
                continue;
            }
            d.stopped = battery.stops(elm);
            if d.stopped.is_some() {
                break;
            }
            let (tx, rx) = (m.tx, m.rx());
            let found = match uds::at_module(elm, &m, |l| {
                if !uds::present(l, tx, rx)? {
                    return Ok(None);
                }
                Ok(Some((
                    uds::module_identity_notes(l, tx, rx)?,
                    uds::module_dtcs(l, tx, rx)?,
                )))
            }) {
                // the adapter refused to switch to that module's bus
                Err(crate::elm::ObdError::Adapter(_)) if m.on_ms_can() => continue,
                r => r?,
            };
            if let Some(((id, notes), codes)) = found {
                if !notes.is_empty() {
                    d.module_notes.push((m.tx, notes));
                }
                if let Ok(read) = &codes {
                    let s = snapshots.read_or_note(elm, &m, read);
                    if !s.is_empty() {
                        d.snapshots.push((m.tx, m.ext, s));
                    }
                }
                d.modules.push((m, id, codes));
            }
        }
    }
    Ok(d)
}

/// Mode 06's results, or why they were not read (a failure on the way): the reason is kept, so
/// the misfire summary says Mode 06 was not read instead of saying the vehicle keeps no misfire tests.
fn selftests(link: &mut dyn Link) -> (Vec<crate::mode06::TestResult>, Option<String>) {
    match crate::mode06::read(link) {
        Ok(results) => (results, None),
        // the reason as it is, not as something the adapter said
        Err(ObdError::Adapter(why)) => (Vec::new(), Some(why)),
        Err(e) => (Vec::new(), Some(e.to_string())),
    }
}

/// What ICA-173 and ICA-174 read beside the monitors: the report, `icarus obd info` and the window's Vehicle page all
/// show them, so they are read in one place. Reads only; a vehicle that gives none of a thing leaves it empty.
#[derive(Clone, Debug, Default)]
pub struct Extras {
    /// The OBD standard each module says the vehicle meets (01 PID 1C): (module as `monitors` names it, the value).
    pub standards: Vec<(String, u8)>,
    /// This drive cycle's monitors (01 PID 41) per module.
    pub cycle: Vec<(String, j1979::CycleMonitors)>,
    /// In-use performance tracking (09 PID 08, or 0B).
    pub in_use: Vec<j1979::InUse>,
    /// Whether the codes were cleared recently, when the counters could be asked.
    pub cleared: Option<crate::cleared::Cleared>,
}

impl Extras {
    /// Read from the vehicle on `link`, with its `monitors` (01 PID 01, each named "module (ID)") as already read: the
    /// engine's give the cleared verdict its check-engine light and the monitors not yet run.
    pub fn read(link: &mut dyn Link, monitors: &[(String, Monitors)]) -> Extras {
        let label = |module: &str, from: &str| format!("{module} ({from})");
        Extras {
            standards: j1979::obd_standards(link)
                .unwrap_or_default()
                .into_iter()
                .map(|(from, module, v)| (label(module, &from), v))
                .collect(),
            cycle: j1979::cycle_monitors(link, &|from| {
                monitors
                    .iter()
                    .find(|m| m.0.ends_with(&format!("({from})")))
                    .map(|m| m.1.diesel)
            })
            .unwrap_or_default()
            .into_iter()
            .map(|(from, module, t)| (label(module, &from), t))
            .collect(),
            in_use: j1979::in_use(link).unwrap_or_default(),
            cleared: crate::cleared::check(link, crate::cleared::engine_monitors(monitors)).ok(),
        }
    }

    /// The OBD standard in words: one module's, or each module's when they differ ("..., engine (ECM/PCM) (7E8)").
    pub fn standard_words(standards: &[(String, u8)]) -> Option<String> {
        let (_, first) = standards.first()?;
        if standards.iter().all(|s| s.1 == *first) {
            return Some(j1979::obd_standard(*first));
        }
        Some(
            standards
                .iter()
                .map(|(module, v)| format!("{} ({module})", j1979::obd_standard(*v)))
                .collect::<Vec<_>>()
                .join("; "),
        )
    }
}

/// Text with its first letter a capital, for a line or a sentence of its own ("Recently cleared: ...").
pub fn capital(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

fn code_block(out: &mut String, code: &str, states: &str, d: &Diagnosis) {
    // a maker's code by its meaning for this vehicle (ICA-177)
    let fit = vehicles::VehicleFit::with(d.vin.as_deref(), d.vehicle.as_ref());
    let info = dtc::explain_for(code, d.profile.as_ref(), &fit);
    let text = info.as_ref().ok().and_then(|i| i.text.clone());
    let _ = writeln!(
        out,
        "- **{code}**{} {}{}",
        if states.is_empty() {
            String::new()
        } else {
            format!(" ({states})")
        },
        text.as_deref().unwrap_or(match &info {
            Ok(i) if !i.standard => "the maker's own code: look it up for this make",
            _ => "(Icarus has no words for this code yet)",
        }),
        info.as_ref()
            .ok()
            .filter(|i| !i.source.is_empty() && i.source != "standard")
            .map(|i| match &i.reference {
                Some(r) => format!(" _(from {}; source: {r})_", i.source),
                None => format!(" _(from {})_", i.source),
            })
            .unwrap_or_default()
    );
    if let Some(h) = info.as_ref().ok().and_then(|i| i.hint) {
        let _ = writeln!(out, "  - Where to start: {h}");
    }
    if let Ok(i) = &info {
        for (label, t) in dtc::depth(i) {
            let _ = writeln!(out, "  - {label}: {t}");
        }
    }
    let v = d.vehicle.as_ref();
    let mut links = vec![format!(
        "[look it up]({})",
        lookup::code_search(code, text.as_deref(), v)
    )];
    for p in dtc::parts(code) {
        links.push(format!("[{p}]({})", lookup::part_search(p, v)));
    }
    let _ = writeln!(out, "  - Links: {}", links.join(" · "));
}

pub fn markdown(d: &Diagnosis) -> String {
    let mut o = String::new();
    let name = d
        .vehicle
        .as_ref()
        .map(|v| v.name())
        .filter(|n| !n.is_empty());
    let _ = writeln!(o, "# Icarus diagnostic report\n");
    let _ = writeln!(
        o,
        "{}{}\n",
        d.when,
        name.as_ref().map(|n| format!(", {n}")).unwrap_or_default()
    );
    if let Some(why) = &d.stopped {
        let _ = writeln!(o, "**This report is not whole: {why}.**\n");
    }
    let _ = writeln!(o, "## Vehicle\n");
    let _ = writeln!(o, "| | |\n| --- | --- |");
    // which VIN the modules keep (ICA-178): the vehicle's is the one most modules keep, a module keeping another is
    // flagged below, and that VIN is never shown in full
    let rows: Vec<_> = d
        .modules
        .iter()
        .map(|(m, id, _)| (m.rx(), m.ext, id.as_slice()))
        .collect();
    let vins = crate::vincheck::of_scan(&d.vins, &rows, d.profile.as_ref());
    let _ = writeln!(
        o,
        "| VIN | {} |",
        vins.vehicle_vin(d.vin.as_deref())
            .as_deref()
            .unwrap_or("(not given)")
    );
    if let Some(v) = &d.vin_info {
        let _ = writeln!(o, "| Built in | {} |", v.region);
        if let Some(y) = v.year {
            let _ = writeln!(o, "| Model year | {y} |");
            if let Some(m) = crate::vinmodel::model(&v.vin, y) {
                let _ = writeln!(o, "| Model, by the VIN | {m} |");
            }
            let spec = crate::vinmodel::spec(&v.vin, y);
            for (what, is) in [
                ("Engine, by the VIN", spec.engine()),
                ("Body and drive, by the VIN", spec.body_and_drive()),
            ] {
                if !is.is_empty() {
                    let _ = writeln!(o, "| {what} | {is} |");
                }
            }
        }
    }
    if let Some(p) = &d.profile {
        let _ = writeln!(o, "| Make profile | {} |", p.name);
    }
    let _ = writeln!(o, "| Adapter | {} |", d.adapter);
    let _ = writeln!(o, "| Protocol | {} |", d.protocol);
    if let Some(v) = d.voltage {
        let _ = writeln!(o, "| Battery | {v:.1} V |");
    }
    if let Some(f) = d.fuel_system {
        let _ = writeln!(o, "| Fuel system | {f} |");
    }
    if let Some(s) = Extras::standard_words(&d.standards) {
        let _ = writeln!(o, "| OBD standard | {s} |");
    }
    for (module, ids, cvn) in &d.calibrations {
        let cvn = if cvn.is_empty() {
            String::new()
        } else {
            format!(" (CVN {})", cvn.join(", "))
        };
        let _ = writeln!(o, "| Calibration, {module} | {}{cvn} |", ids.join(", "));
    }
    if let Some(v) = &d.vehicle {
        if let Some(url) = lookup::parts_catalog(v) {
            let _ = writeln!(o, "\nParts catalog for this vehicle: [RockAuto]({url})");
        }
    }
    let _ = writeln!(o, "\n## Check-engine light and readiness monitors\n");
    for (module, m) in &d.monitors {
        let _ = writeln!(
            o,
            "{module}: check-engine light **{}**, {} confirmed code(s).\n",
            if m.mil { "ON" } else { "off" },
            m.codes
        );
        let cycle = d.cycle.iter().find(|c| &c.0 == module).map(|c| &c.1[..]);
        for (t, done) in &m.tests {
            let _ = writeln!(o, "- {t}: {}", j1979::monitor_words(t, *done, cycle));
        }
        let _ = writeln!(o);
    }
    if let Some(c) = &d.cleared {
        let _ = writeln!(
            o,
            "## Codes recently cleared?\n\n{}.\n",
            capital(&c.headline())
        );
        for n in c.notes() {
            let _ = writeln!(o, "- {}", capital(&n));
        }
        let _ = writeln!(o);
    }
    if !d.in_use.is_empty() {
        let _ = writeln!(
            o,
            "## How often the monitors have run\n\nThe engine module's in-use counters (service 09): how often each \
             monitor ran to a result, and how often the driving conditions set for it were counted. The two are \
             counted by different rules, so the first can be the larger.\n"
        );
        for u in &d.in_use {
            let _ = writeln!(o, "{} ({}):\n", u.module, u.from);
            for line in j1979::in_use_lines(u) {
                let _ = writeln!(o, "- {line}");
            }
            let _ = writeln!(o);
        }
    }
    let _ = writeln!(o, "## Trouble codes (OBD-II)\n");
    if d.codes.is_empty() {
        let _ = writeln!(o, "None stored, pending or permanent.\n");
    }
    for (kind, module, codes) in &d.codes {
        let _ = writeln!(
            o,
            "{} codes, {module}:\n",
            kind[..1].to_uppercase() + &kind[1..]
        );
        for c in codes {
            code_block(&mut o, c, "", d);
        }
        let _ = writeln!(o);
    }
    if !d.freeze.is_empty() {
        let _ = writeln!(
            o,
            "## Freeze frame\n\nWhat the engine was doing when the code set:\n"
        );
        for f in &d.freeze {
            let _ = writeln!(
                o,
                "{} ({}){}:\n",
                f.module,
                f.from,
                f.code
                    .as_ref()
                    .map(|c| format!(", stored by {c}"))
                    .unwrap_or_default()
            );
            for (p, v) in &f.values {
                if let Some(x) = j1979::pid(*p) {
                    let _ = writeln!(
                        o,
                        "- {}: {}",
                        x.name,
                        crate::units::both_pid(*p, x.unit, *v, 1)
                    );
                }
            }
            let _ = writeln!(o);
        }
    }
    let misfire = crate::misfire::of_diagnosis(d);
    let _ = writeln!(
        o,
        "## Misfire summary\n\n{}.\n",
        capital(&misfire.headline())
    );
    for line in misfire.details() {
        let _ = writeln!(o, "- {}", capital(&line));
    }
    let _ = writeln!(o);
    if !d.selftests.is_empty() {
        let _ = writeln!(o, "## On-board test results\n\nThe engine module's own measurements and their limits (service 06):\n");
        let mut last = None;
        for t in &d.selftests {
            if last != Some(t.mid) {
                let _ = writeln!(
                    o,
                    "{}{}:\n",
                    if last.is_some() { "\n" } else { "" },
                    t.monitor_label()
                );
                last = Some(t.mid);
            }
            let _ = writeln!(
                o,
                "- {}: **{}**, {}",
                t.test_label(),
                if t.passed() { "pass" } else { "FAIL" },
                selftest_values(t)
            );
        }
        let _ = writeln!(o);
    }
    if !d.modules.is_empty() {
        let _ = writeln!(o, "## Modules\n");
        for n in &vins.notes {
            let _ = writeln!(o, "VINs: {n}.\n");
        }
        for (m, id, codes) in &d.modules {
            let _ = writeln!(o, "### {:03X} {}\n", m.tx, m.name);
            if let Some(flag) = vins.flag((m.rx(), m.ext)) {
                let _ = writeln!(o, "- **{}**", capital(flag));
            }
            for (what, v) in &vins.identity_shown(id) {
                let _ = writeln!(o, "- {what}: {v}");
            }
            for (_, notes) in d.module_notes.iter().filter(|(tx, _)| *tx == m.tx) {
                for n in notes {
                    let _ = writeln!(o, "- identification: {n}");
                }
            }
            match codes {
                Err(why) => {
                    let _ = writeln!(
                        o,
                        "- trouble codes: none of Icarus's requests gave them ({why})"
                    );
                }
                Ok(read) => match read.none_failed() {
                    // a module listing every code it can set (UDS 19 02 FF), none failed, is clean (ICA-207)
                    Some(clean) => {
                        let _ = writeln!(o, "- {clean}");
                    }
                    None => {
                        let _ = writeln!(o);
                        let kept = d
                            .snapshots
                            .iter()
                            .find(|s| s.0 == m.tx && s.1 == m.ext)
                            .map(|s| &s.2);
                        for c in &read.codes {
                            code_block(&mut o, &c.code, &c.states.join(", "), d);
                            // the module's own freeze frame for this code, beside it (ICA-176)
                            if let Some(s) = kept.and_then(|k| k.of(&c.code, c.failure_type)) {
                                let _ = writeln!(
                                    o,
                                    "  - What the module kept when the code set (its snapshot records):"
                                );
                                for line in s.lines() {
                                    let _ = match line.strip_prefix("  ") {
                                        Some(value) => writeln!(o, "      - {value}"),
                                        None => writeln!(o, "    - {}", capital(&line)),
                                    };
                                }
                            }
                        }
                        if let Some(more) = read.others() {
                            let _ = writeln!(o, "- {more}");
                        }
                        for n in kept.map(|k| &k.notes[..]).unwrap_or_default() {
                            let _ = writeln!(o, "- {}", capital(n));
                        }
                    }
                },
            }
            let _ = writeln!(o);
        }
    }
    if !d.snapshot.is_empty() {
        let _ = writeln!(o, "## Live values when the report was made\n");
        for (p, v) in &d.snapshot {
            if let Some(x) = j1979::pid(*p) {
                let _ = writeln!(
                    o,
                    "- {}: {}",
                    x.name,
                    crate::units::both_pid(*p, x.unit, *v, 2)
                );
            }
        }
        for x in &d.parts {
            let _ = writeln!(
                o,
                "- {}: {}",
                x.name,
                crate::units::both(x.unit, x.value, 2)
            );
        }
        if let Some(f) = d.fuel {
            let _ = writeln!(o, "- Fuel in use: {f}");
        }
        let _ = writeln!(o);
    }
    let _ = writeln!(o, "---\nMade by Icarus, read-only: nothing on the vehicle was changed. The parts listed are where faults usually lie, a starting point for testing, not a diagnosis.");
    o
}

/// "288 (limits 0 to 672)" or with units.
pub fn selftest_values(t: &crate::mode06::TestResult) -> String {
    match t.scaled() {
        Some((v, lo, hi, unit)) => {
            let f = |x: f64| {
                if x.fract() == 0.0 {
                    format!("{x:.0}")
                } else {
                    format!("{x:.3}")
                }
            };
            format!(
                "{}{}{unit} (limits {} to {})",
                f(v),
                if unit.is_empty() { "" } else { " " },
                f(lo),
                f(hi)
            )
        }
        None => format!(
            "{} (limits {} to {}, unit code {:02X})",
            t.value, t.min, t.max, t.uasid
        ),
    }
}

/// In the vehicle's own folder (`~/Documents/Icarus/Vehicles/<vehicle>/Reports/report-2026-11-07-19-40.md`), or
/// `~/Documents/Icarus/reports` when the vehicle gave no VIN (or is the simulation, or a replayed capture).
pub fn default_path(d: &Diagnosis) -> PathBuf {
    let home = crate::env("HOME").map(PathBuf::from).unwrap_or_default();
    let stamp: String = d
        .when
        .chars()
        .map(|c| if c == ' ' || c == ':' { '-' } else { c })
        .collect();
    // a bench session's report goes under its label (ICA-194)
    if let Some(Ok(dir)) = crate::bench::session_folder() {
        return dir.join(format!("report-{stamp}.md"));
    }
    if let Some(v) = d.vin.as_deref().filter(|v| !garage::no_vehicle(v)) {
        let names = garage::load();
        return garage::folder_in(&garage::library(), v, names.get(v).map(String::as_str))
            .join("Reports")
            .join(format!("report-{stamp}.md"));
    }
    home.join("Documents/Icarus/reports")
        .join(format!("icarus-report-{stamp}.md"))
}

/// The default path, or the same with -2, -3... when a report of the same minute exists: a report never replaces another.
pub fn free_path(d: &Diagnosis) -> PathBuf {
    let first = default_path(d);
    if !first.exists() {
        return first;
    }
    let stem = first
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("icarus-report")
        .to_string();
    (2..)
        .map(|n| first.with_file_name(format!("{stem}-{n}.md")))
        .find(|p| !p.exists())
        .unwrap()
}

/// Writes the report and returns where (never over another report unless `path` names it).
pub fn save(d: &Diagnosis, path: Option<PathBuf>) -> std::io::Result<PathBuf> {
    // a guest's report is shown (`markdown`), and saved only where I say by hand (ICA-172): never by itself
    if path.is_none() {
        crate::guest::writes_io("a report")?;
    }
    if let Some(v) = d.vin.as_deref() {
        // the vehicle's folder, with its Reports folder (not for the simulation or a replayed capture)
        let _ = garage::ensure(v);
    }
    let p = path.unwrap_or_else(|| free_path(d));
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // a bench session's report keeps no VIN whole (ICA-194)
    let text = if crate::bench::on() {
        crate::bench::mask_vins(&markdown(d))
    } else {
        markdown(d)
    };
    std::fs::write(&p, text)?;
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::elm::Elm;
    use crate::sim::SimCar;

    #[test]
    fn a_report_of_the_simulated_vehicle() {
        let mut elm = Elm::connect(Box::new(SimCar::new())).unwrap();
        let d = collect(&mut elm, &vehicles::builtin(), true).unwrap();
        let md = markdown(&d);
        assert!(
            md.contains(
                "| Calibration, engine (ECM/PCM) (7E8) | ICARUS-SIM-CAL01 (CVN 1CA50F3E) |"
            ),
            "the calibration ID and CVN are in the report"
        );
        for want in [
            "## Vehicle",
            "5TFICARUSSIM00001",
            "Toyota / Lexus / Scion",
            "check-engine light **ON**",
            "**P0171** System too lean (bank 1)",
            "Where to start: Too much air",
            "[look it up](https://duckduckgo.com/?q=P0171+System+too+lean+%28bank+1%29)",
            "[mass air flow (MAF) sensor](https://",
            "## Freeze frame",
            "stored by P0171",
            "Vehicle speed: 44.7 mph (72.0 km/h)",
            "Intake manifold pressure (MAP): 7.0 psi absolute (48.0 kPa)",
            "### 7B0 ABS / VSC / TRC",
            "**C1241** (stored, present now) Low battery voltage",
            "_(from Toyota / Lexus / Scion; source: public sources)_",
            "## Live values",
        ] {
            assert!(md.contains(want), "missing {want:?} in\n{md}");
        }
        // ICA-207: the engine and transmission at 700/701 list every code they can set (19 02 FF), none failed: clean,
        // not a list of findings
        for (head, n) in [
            ("### 700 engine (UDS)\n", 6),
            ("### 701 transmission (UDS)\n", 4),
        ] {
            let at = md.find(head).unwrap_or_else(|| panic!("{head:?} in\n{md}"));
            let rest = at + head.len();
            let section = &md[at..md[rest..].find("### ").map_or(md.len(), |e| rest + e)];
            assert!(
                section.contains(&format!("- no trouble codes ({n} it can set, none failed)")),
                "{section}"
            );
            assert!(!section.contains("**P0"), "{section}");
        }
        for listed in ["P0100", "P0300", "P0705", "P0750", "not tested this cycle"] {
            assert!(!md.contains(listed), "{listed} listed in\n{md}");
        }
        // a code with a failure bit is still listed, beside the count of the rest
        let mixed = [
            0x01, 0x00, 0x00, 0x50, // P0100 not tested: not listed
            0x03, 0x01, 0x00, 0x24, // P0301 pending, failed since cleared: listed
            0x01, 0x15, 0x00, 0x10, // P0115 not tested: not listed
        ];
        let mut elm = Elm::connect(Box::new(SimCar::new().with_codes(0x700, &mixed))).unwrap();
        let md = markdown(&collect(&mut elm, &vehicles::builtin(), true).unwrap());
        let at = md.find("### 700 engine (UDS)\n").unwrap();
        let section = &md[at..md[at..].find("### 701").map_or(md.len(), |e| at + e)];
        assert!(
            section.contains("**P0301** (pending, failed since codes were cleared)")
                && section.contains("- and 2 more it can set, none failed")
                && !section.contains("P0100")
                && !section.contains("no trouble codes"),
            "{section}"
        );
        let p = default_path(&Diagnosis {
            when: "2026-11-07 19:40".into(),
            ..Default::default()
        });
        assert!(
            p.ends_with("Documents/Icarus/reports/icarus-report-2026-11-07-19-40.md"),
            "{}",
            p.display()
        );
    }

    /// ICA-178: in the report's module list, made-up VINs throughout. A used engine computer answering 09 02 and F190 with
    /// its donor's VIN is flagged against the VIN most modules keep, its UDS side too, and not the modules keeping the
    /// vehicle's own; a used cluster among modules keeping the vehicle's VIN is flagged; a blank VIN flags nothing. The
    /// other vehicle's VIN is never in the report in full.
    #[test]
    fn a_report_flags_a_module_from_another_vehicle() {
        const DONOR: &str = "5TFICARUSSIM04321";
        let report = |car: SimCar| {
            let mut elm = Elm::connect(Box::new(car)).unwrap();
            let md = markdown(&collect(&mut elm, &vehicles::builtin(), true).unwrap());
            assert!(!md.contains(DONOR), "another vehicle's VIN in full:\n{md}");
            md
        };
        let module = |md: &str, head: &str| {
            let at = md.find(head).unwrap_or_else(|| panic!("{head:?} in\n{md}"));
            let rest = at + head.len();
            md[at..md[rest..].find("### ").map_or(md.len(), |e| rest + e)].to_string()
        };
        let md = report(SimCar::new().with_donor_engine(DONOR));
        let ecm = module(&md, "### 7E0 ");
        assert!(
            ecm.contains(
                "- **Possibly from another vehicle (a swapped or used module): it answers 09 02"
            ) && ecm.contains("- VIN: 5TFICARUSSI******"),
            "{ecm}"
        );
        assert!(module(&md, "### 700 ").contains("**Possibly from another vehicle"));
        for clean in ["### 701 ", "### 7C0 ", "### 780 "] {
            let m = module(&md, clean);
            assert!(
                !m.contains("another vehicle") && m.contains(crate::sim::VIN),
                "{m}"
            );
        }
        assert!(md.contains("VINs: the VIN this vehicle answers 09 02 with is not the one most"));
        // the Vehicle table gives the VIN most modules keep, the 09 02 answer (the donor's) masked
        assert!(
            md.contains("| VIN | 5TFICARUSSIM00001 (the VIN most modules keep; the 09 02 answer is 5TFICARUSSI******: see VINs below) |"),
            "{md}"
        );
        let md = report(
            SimCar::new()
                .with_module_vin(0x701, crate::sim::VIN)
                .with_module_vin(0x7C0, DONOR)
                .with_module_vin(0x780, "00000000000000000"),
        );
        let cluster = module(&md, "### 7C0 ");
        assert!(
            cluster.contains(
                "it keeps 5TFICARUSSI******, not the VIN 2 of the 3 modules that give one keep"
            ) && cluster.contains("- VIN: 5TFICARUSSI******"),
            "{cluster}"
        );
        for clean in ["### 7E0 ", "### 780 "] {
            assert!(!module(&md, clean).contains("another vehicle"));
        }
        assert!(module(&md, "### 7E0 ").contains("- VIN: 5TFICARUSSIM00001"));
    }

    /// One `### ` section of a report, from its heading to the next.
    fn section<'m>(md: &'m str, head: &str) -> &'m str {
        let at = md.find(head).unwrap_or_else(|| panic!("{head:?} in\n{md}"));
        let rest = at + head.len();
        &md[at..md[rest..].find("\n##").map_or(md.len(), |e| rest + e)]
    }

    /// ICA-173, ICA-174 and ICA-175 in the report: the OBD standard by name, each monitor this drive cycle beside its
    /// state since the clear, the in-use counters, whether the codes were cleared recently (miles first), and the
    /// misfire summary.
    #[test]
    fn a_report_says_the_standard_the_counters_a_recent_clear_and_the_misfires() {
        let report = |car: SimCar| {
            let mut elm = Elm::connect(Box::new(car)).unwrap();
            markdown(&collect(&mut elm, &vehicles::builtin(), false).unwrap())
        };
        let md = report(SimCar::new().since_clear(20, 2, 25));
        for want in [
            "| OBD standard | OBD-II as defined by CARB (California) |",
            "- catalyst: complete; this drive cycle: not complete yet",
            "- evaporative system: not yet run since codes were cleared; this drive cycle: not complete yet",
            "- misfire: complete; this drive cycle: complete",
            "## Codes recently cleared?\n\nCounters recently reset: codes cleared, the battery disconnected, or the \
             engine computer replaced. 12 mi (20 km), 2 warm-ups and 25 min of engine running since (recent by \
             distance, under 100 mi; warm-ups, under 10; engine time, under 3 h).\n\n- 1 monitor not yet run since: \
             evaporative system",
            "- The counters cannot say which of the three it was: a reason to ask, not proof a fault was hidden",
            "## How often the monitors have run\n",
            "engine (ECM/PCM) (7E8):\n\n- ignition cycles: 1,482; drives that met the conditions for monitoring: 1,105\n",
            "- EGR / VVT: ran to a result 842 times; driving conditions counted 1,105 times (ratio 0.76)",
            "- catalyst, bank 2: ran to a result 0 times; driving conditions counted 0 times (no ratio yet)",
            "## Misfire summary\n\nMisfire on cylinder 3 (likely).\n\n- Cylinder 3: likely. Mode 06 counts 7 this or \
             the last drive cycle and an average of 3 over the last 10 (a few); no misfire code yet",
            "- Long-term fuel trim: bank 1 +11.7 %. Bank 1 is adding a lot of fuel: a lean misfire fits",
        ] {
            assert!(md.contains(want), "missing {want:?} in\n{md}");
        }
        // the sections in reading order: the monitors, the clear, the counters, the codes, the misfires, the tests
        let at = |head: &str| md.find(head).unwrap_or_else(|| panic!("{head:?} in\n{md}"));
        let order = [
            "## Check-engine light and readiness monitors",
            "## Codes recently cleared?",
            "## How often the monitors have run",
            "## Trouble codes (OBD-II)",
            "## Freeze frame",
            "## Misfire summary",
            "## On-board test results",
        ];
        assert!(order.windows(2).all(|w| at(w[0]) < at(w[1])), "{md}");
        let md = report(SimCar::new().since_clear(4000, 180, 5200));
        assert!(
            md.contains(
                "## Codes recently cleared?\n\nNo sign of a recent clear: 2485 mi (4000 km), 180 warm-ups and 87 h of \
                 engine running since the counters were last reset.\n"
            ),
            "{md}"
        );
        // a vehicle that gives no counters, a standard my table lacks, and no misfire tests: each said, none guessed
        let md = report(
            SimCar::new()
                .with_obd_standard(0x2A)
                .without_misfire_tests(),
        );
        for want in [
            "| OBD standard | standard number 42 (0x2A), which Icarus's table does not list |",
            "## Codes recently cleared?\n\nCannot tell: this vehicle gives none of the three counters",
            "## Misfire summary\n\nNot enough to tell: this vehicle's on-board test results (Mode 06) hold no misfire \
             tests.\n\n- No misfire code is set (P0300-P0312, stored or pending)",
        ] {
            assert!(md.contains(want), "missing {want:?} in\n{md}");
        }
        // with P0303 stored: the code and the counts agree
        let md = report(SimCar::new().with_obd_codes(&[[0x03, 0x03]], &[]));
        assert!(
            md.contains(
                "## Misfire summary\n\nMisfire on cylinder 3 (sure).\n\n- Cylinder 3: sure. P0303 stored, and Mode 06 \
                 counts 7 this or the last drive cycle and an average of 3 over the last 10 (a few): the code and the \
                 counts agree"
            ),
            "{md}"
        );
        // a vehicle older than CAN is read in the form it has (ICA-11): its results come, nothing is unread
        let mut elm = Elm::connect(Box::new(SimCar::pre_can(3))).unwrap();
        let (results, unread) = selftests(&mut elm);
        assert!(!results.is_empty() && unread.is_none());
        // Mode 06 that could not be read, whatever the reason: the reason is kept, and the report says that, not that
        // the vehicle holds no misfire tests
        let unread = Some("the vehicle did not answer service 06".to_string());
        let md = markdown(&Diagnosis {
            selftests_unread: unread,
            ..Default::default()
        });
        assert!(
            md.contains(
                "## Misfire summary\n\nNot enough to tell: Mode 06 was not read (the vehicle did not answer service \
                 06).\n"
            ) && !md.contains("hold no misfire tests"),
            "{md}"
        );
    }

    /// ICA-176's done: the simulated UDS module's snapshot is beside its code in the report, decoded up to the first
    /// identifier its module-data file does not have; the gated modules are not asked and say why.
    #[test]
    fn a_report_shows_a_modules_snapshot_beside_its_code() {
        // P0301 at the engine's UDS side, whose module-data file gives 1F01 a sample answer (a length), has 1F06
        // without one, and does not have 1F30
        let p0301 = [0x01, 0x00, 0x00, 0x50, 0x03, 0x01, 0x00, 0x24];
        let mut elm = Elm::connect(Box::new(SimCar::new().with_codes(0x700, &p0301))).unwrap();
        let d = collect(&mut elm, &vehicles::builtin(), true).unwrap();
        let md = markdown(&d);
        let engine = section(&md, "### 700 engine (UDS)\n");
        let code = engine
            .find("- **P0301** (pending, failed since codes were cleared)")
            .unwrap();
        let kept = engine
            .find("  - What the module kept when the code set (its snapshot records):")
            .unwrap_or_else(|| panic!("{engine}"));
        let more = engine.find("- and 1 more it can set, none failed").unwrap();
        assert!(code < kept && kept < more, "beside its code:\n{engine}");
        for want in [
            "    - Snapshot record 01 (1 identifier):\n      - coolant temperature: 185 °F (85 °C)\n      - intake air \
             temperature: 68 °F (20 °C)\n",
            "      - vehicle speed: 37.28 mph (60 km/h)\n",
            "    - Snapshot record 02 (3 identifiers, 1 decoded):\n      - coolant temperature: 194 °F (90 °C)\n",
            "      - vehicle speed: 44.74 mph (72 km/h)\n",
            "      - calibration tag: ICARUS\n    - The rest, raw: 1F 30 12 34 56 1F 06 01 10 CC 5A (identifier 1F30 is \
             in no module-data definition for this module, so its length is not known: from it on the answer is raw)\n",
        ] {
            assert!(engine.contains(want), "missing {want:?} in\n{engine}");
        }
        // 1F06 comes after the unknown identifier: its bytes are in the raw rest and it is not among the identifiers
        // decoded, though the file has it (decoded, its value would print by its name, "22 1F06 (4 bytes)")
        let kept = &d.snapshots.iter().find(|s| s.0 == 0x700).unwrap().2;
        let snapshot = kept.of("P0301", Some(0x00)).unwrap();
        let decoded: Vec<Vec<u16>> = snapshot
            .records
            .iter()
            .map(|r| r.identifiers.iter().map(|i| i.did).collect())
            .collect();
        assert_eq!(decoded, [vec![0x1F01], vec![0x1F01]]);
        assert!(snapshot
            .raw
            .ends_with(&[0x1F, 0x06, 0x01, 0x10, 0xCC, 0x5A]));
        assert!(!engine.contains("22 1F06"), "{engine}");
        // the engine at its OBD-II address: no file has its identifiers, so the record is raw from the first
        let obd = section(&md, "### 7E0 ");
        assert!(
            obd.contains(
                "    - Snapshot record 01 (2 identifiers, 0 decoded):\n    - The rest, raw: 1F 40 21 98 1F 41 82 \
                 (identifier 1F40 is in no module-data definition"
            ),
            "{obd}"
        );
        // the main body module behind the gateway keeps none, and says so; the ABS spoke KWP2000 and is not asked
        let body = d
            .snapshots
            .iter()
            .find(|s| s.0 == 0x750 && s.1 == Some(0x40))
            .unwrap_or_else(|| panic!("{:?}", d.snapshots));
        assert_eq!(
            body.2.notes,
            ["no snapshot records: the module refuses 19 03 (sub-function not supported)"]
        );
        assert!(md.contains(
            "- No snapshot records: the module refuses 19 03 (sub-function not supported)"
        ));
        assert!(!d.snapshots.iter().any(|s| s.0 == 0x7B0));
        // the airbag module with a code: its code is read as before, its snapshot is not asked for
        let srs = [0x90, 0x01, 0x00, 0x09];
        let (rec, sent) =
            crate::sim::recording::Recorder::new(SimCar::new().with_codes(0x780, &srs));
        let mut elm = Elm::connect(Box::new(rec)).unwrap();
        let d = collect(&mut elm, &vehicles::builtin(), true).unwrap();
        let airbag = d.snapshots.iter().find(|s| s.0 == 0x780).unwrap();
        assert!(airbag.2.snapshots.is_empty());
        assert_eq!(
            airbag.2.notes,
            ["its snapshot records are not read (airbag module: identity only)"]
        );
        // every 19 03 sent went to a module other than the airbag's (the header set before it says where)
        let sent = sent.lock().unwrap();
        let mut header = String::new();
        let mut asked = Vec::new();
        for line in sent.iter().map(|l| l.trim_end_matches('\r')) {
            if let Some(h) = line.strip_prefix("ATSH") {
                header = h.trim().to_string();
            } else if line.starts_with("1903") || line.starts_with("1904") {
                asked.push(header.clone());
            }
        }
        assert!(
            !asked.is_empty() && !asked.iter().any(|h| h == "780"),
            "{asked:?}"
        );
        let md = markdown(&d);
        let airbag = section(&md, "### 780 ");
        assert!(
            airbag.contains("**B1001**")
                && airbag
                    .contains("- Its snapshot records are not read (airbag module: identity only)")
                && !airbag.contains("What the module kept"),
            "{airbag}"
        );
    }
}
