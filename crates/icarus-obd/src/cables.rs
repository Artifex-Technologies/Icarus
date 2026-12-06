//! Which cable a job needs (ICA-131): each device's capability record (`devices::Capability`) against what a vehicle's
//! jobs need (`Needs`: reading codes and live data, module data, watching the bus, reading an ECU's memory, flashing it),
//! as a grid of "capable" and "not capable" with the reasons, worded as `ModuleAddr::unreachable` words its own. Shown by
//! `icarus cables [VEHICLE]` and beside each device's role in the window's Settings.
//!
//! **Advice, never a gate.** Nothing that writes reads this table: the Read-Only lock (`lock`), the write paths and their
//! checks decide on the day, from the vehicle and the adapter as they are then. Today every flash cell says "not capable",
//! with its reasons: Icarus knows no ECU family's flash, and no adapter's block-transfer speed has been measured. A cell
//! that ever says "capable" will mean only that nothing in the cable rules it out, and points to the flash's own
//! preflight; none says "yes".
//!
//! The needs are built in only (`vehicles/MAKE.needs`, compiled in, read here alone): never a field of a vehicle
//! profile, so a user's `~/.config/icarus/vehicles/MAKE.toml` is never asked for one (an older Icarus refuses a field it
//! does not know, and would lose that file's key modules with it), and no file there is read for them. A vehicle no
//! built-in file covers gets `generic.needs`. They hold public facts only: a model's buses at the OBD port and how its
//! modules are reprogrammed, never anything read off a vehicle.

use crate::devices::{Capability, Pins, Support};
use crate::vehicles::VehicleFit;
use serde::Deserialize;

/// The jobs a cable is judged for, in the grid's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Task {
    Codes,
    ModuleData,
    BusWatch,
    EcuRead,
    EcuFlash,
}

impl Task {
    pub const ALL: [Task; 5] = [
        Task::Codes,
        Task::ModuleData,
        Task::BusWatch,
        Task::EcuRead,
        Task::EcuFlash,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Task::Codes => "codes and live data",
            Task::ModuleData => "module data",
            Task::BusWatch => "bus watching",
            Task::EcuRead => "ECU read",
            Task::EcuFlash => "ECU flash",
        }
    }
}

/// A bus or line a job runs on.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Line {
    /// Any of OBD-II's: CAN, the K-line or J1850, whichever the vehicle has.
    Obd,
    /// CAN on 11- or 29-bit IDs.
    Can,
    Can11,
    Can29,
    MsCan,
    KLine,
    J1850,
}

impl Line {
    /// Whether the device `c` has it.
    pub fn on(self, c: &Capability) -> bool {
        let r = c.reach;
        match self {
            Line::Obd => r.can11 || r.can29 || c.k_line || c.j1850,
            Line::Can => r.can11 || r.can29,
            Line::Can11 => r.can11,
            Line::Can29 => r.can29,
            Line::MsCan => r.ms_can,
            Line::KLine => c.k_line,
            Line::J1850 => c.j1850,
        }
    }

    /// The reason the device `c`, without it, gives: "no CAN" for one with no CAN at all, whatever the width.
    fn missing(self, c: &Capability) -> &'static str {
        let no_can = !(c.reach.can11 || c.reach.can29);
        match self {
            Line::Can | Line::Can11 | Line::Can29 if no_can => "no CAN",
            Line::Obd => "no OBD-II line (no CAN, K-line or J1850)",
            Line::Can => "no CAN",
            Line::Can11 => "no CAN on 11-bit IDs",
            Line::Can29 => "no CAN on 29-bit IDs",
            Line::MsCan => "no switch to Ford's medium-speed CAN (OBD pins 3 and 11)",
            Line::KLine => "no K-line",
            Line::J1850 => "no J1850",
        }
    }
}

/// What one job needs of a cable.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Need {
    /// The protocol, in words.
    pub protocol: String,
    pub bus: Line,
    /// Pins beyond the bus's own that the job needs driven, in words (a boot pin, programming voltage).
    #[serde(default)]
    pub extra_pins: Vec<String>,
    /// The ECU family and its bit width, where known to Icarus.
    #[serde(default)]
    pub family: Option<String>,
    #[serde(default)]
    pub bits: Option<u8>,
    /// Tools known to do the job, outside Icarus.
    #[serde(default)]
    pub tools: Vec<String>,
}

/// What each job needs on one vehicle (a `[[vehicle]]` of a `.needs` file): the vehicles it fits (each list empty: any of
/// the make's), and where its facts came from.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Needs {
    pub name: String,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub years: Vec<[u16; 2]>,
    pub source: String,
    pub codes: Need,
    pub module_data: Need,
    pub bus_watch: Need,
    pub ecu_read: Need,
    pub ecu_flash: Need,
}

impl Needs {
    pub fn need(&self, t: Task) -> &Need {
        match t {
            Task::Codes => &self.codes,
            Task::ModuleData => &self.module_data,
            Task::BusWatch => &self.bus_watch,
            Task::EcuRead => &self.ecu_read,
            Task::EcuFlash => &self.ecu_flash,
        }
    }

    /// Whether it fits the vehicle `v`, as a maker's code meaning does (`CodeMeaning::fits`: years, model words).
    fn fits(&self, v: &VehicleFit) -> bool {
        crate::vehicles::CodeMeaning {
            years: self.years.clone(),
            models: self.models.clone(),
            ..Default::default()
        }
        .fits(v)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    #[serde(rename = "vehicle")]
    vehicles: Vec<Needs>,
}

/// The built-in needs files, by make (a vehicle profile's id); "generic" for every other vehicle.
const BUILTIN: &[(&str, &str)] = &[
    ("generic", include_str!("../vehicles/generic.needs")),
    ("toyota", include_str!("../vehicles/toyota.needs")),
];

/// The built-in needs, parsed once.
fn builtin() -> &'static [(&'static str, Vec<Needs>)] {
    static ALL: std::sync::OnceLock<Vec<(&'static str, Vec<Needs>)>> = std::sync::OnceLock::new();
    ALL.get_or_init(|| {
        BUILTIN
            .iter()
            .map(|(id, text)| {
                let f: File = toml::from_str(text)
                    .unwrap_or_else(|e| panic!("built-in {id}.needs reads (tested): {e}"));
                (*id, f.vehicles)
            })
            .collect()
    })
}

/// What each job needs on the vehicle of make `make` (a vehicle profile's id: "toyota") described by `fit`: the first
/// built-in entry of that make that fits it, else any OBD-II vehicle's (`generic.needs`).
pub fn needs_for(make: Option<&str>, fit: &VehicleFit) -> &'static Needs {
    let all = builtin();
    make.and_then(|m| all.iter().find(|(id, _)| *id == m))
        .and_then(|(_, list)| list.iter().find(|n| n.fits(fit)))
        .unwrap_or_else(|| &all[0].1[0])
}

/// One cell of the grid: capable, with what to know, or not capable, with why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cell {
    Capable(Vec<String>),
    NotCapable(Vec<String>),
}

impl Cell {
    pub fn capable(&self) -> bool {
        matches!(self, Cell::Capable(_))
    }

    /// "capable" or "not capable", never "yes"; a flash cell points to the flash's own preflight.
    pub fn word(&self, t: Task) -> &'static str {
        match (self, t) {
            (Cell::Capable(_), Task::EcuFlash) => "capable (the flash's preflight decides)",
            (Cell::Capable(_), _) => "capable",
            (Cell::NotCapable(_), _) => "not capable",
        }
    }

    /// The notes or reasons.
    pub fn why(&self) -> &[String] {
        match self {
            Cell::Capable(w) | Cell::NotCapable(w) => w,
        }
    }

    /// As the grid says it: the word, then the reasons or notes after a colon.
    pub fn text(&self, t: Task) -> String {
        match self.why() {
            [] => self.word(t).to_string(),
            w => format!("{}: {}", self.word(t), w.join("; ")),
        }
    }
}

/// How well the device `c` suits job `t` as `n` needs it. Advice only: no write path asks it.
///
/// What rules a device out at once, each said alone: no adapter at all (for the ECU's memory), no driver, the bus the job
/// runs on, talking or listening as the job needs, and for a flash a link that is not wired all the way and a driver never
/// tried with a device in hand. Then, for the ECU's memory, every gap at once: pins the job needs that the device cannot
/// drive, a block-transfer speed never measured (Icarus reads no ECU's memory yet, so none has been), and no ECU family
/// Icarus knows for the job.
pub fn cell(c: &Capability, t: Task, n: &Needs) -> Cell {
    let need = n.need(t);
    let memory = memory_task(t);
    let one = |why: &str| Cell::NotCapable(vec![why.to_string()]);
    if c.support == Support::StandIn {
        return if memory {
            one("a stand-in: no adapter and no vehicle behind it")
        } else {
            Cell::Capable(vec!["a stand-in: no vehicle behind it".into()])
        };
    }
    if !need.bus.on(c) {
        return one(need.bus.missing(c));
    }
    if c.support == Support::Recognized {
        return one("recognized only: Icarus has no driver for it");
    }
    match t {
        Task::BusWatch if !c.listen_only => {
            return one("Icarus does not watch the bus through it");
        }
        Task::BusWatch => {}
        _ if !c.talk => return one("listens only: it is never sent a request"),
        _ => {}
    }
    if t == Task::EcuFlash && !c.wired {
        return one(&format!(
            "{}: not wired, and a dropped link mid-write can brick the module",
            c.link
        ));
    }
    let untested = "untested: its driver was tried against a stand-in only";
    if t == Task::EcuFlash && c.support == Support::Untested {
        return one(untested);
    }
    if !memory {
        return Cell::Capable(match c.support {
            Support::Untested => vec![untested.into()],
            _ => vec![],
        });
    }
    let mut gaps: Vec<String> = Vec::new();
    if !need.extra_pins.is_empty() {
        match c.pins {
            Pins::None => gaps.push("no boot-pin or programming-voltage control".into()),
            Pins::NotLearned => {
                gaps.push("boot-pin and programming-voltage control not learned".into())
            }
        }
    }
    gaps.push("block-transfer speed unmeasured".into());
    if need.family.is_none() {
        gaps.push(
            match t {
                Task::EcuFlash => "no flash family: Icarus knows no ECU family's flash for it",
                _ => "no read family: Icarus reads no ECU family's memory yet",
            }
            .into(),
        );
    }
    if c.support == Support::Untested {
        gaps.push(untested.into());
    }
    Cell::NotCapable(gaps)
}

/// One device's row: each job's cell.
pub fn row(c: &Capability, n: &Needs) -> Vec<(Task, Cell)> {
    Task::ALL.iter().map(|t| (*t, cell(c, *t, n))).collect()
}

/// What `icarus cables` prints: the vehicle's needs (`n`), job by job, then each device's record and its row.
pub fn text(devices: &[&Capability], n: &Needs) -> String {
    let mut o = format!(
        "What each job needs on {} (advice only: nothing that writes reads this, and a flash's own preflight decides)\n",
        n.name
    );
    o.push_str(&format!("  from: {}\n", n.source));
    for t in Task::ALL {
        let need = n.need(t);
        o.push_str(&format!("  {}: {}", t.name(), need.protocol));
        if !need.extra_pins.is_empty() {
            o.push_str(&format!("; pins: {}", need.extra_pins.join(", ")));
        }
        if memory_task(t) {
            o.push_str(&format!(
                "; ECU family: {}",
                match (&need.family, need.bits) {
                    (Some(f), Some(b)) => format!("{f}, {b}-bit"),
                    (Some(f), None) => format!("{f}, bit width not known"),
                    (None, _) => "not known to Icarus".into(),
                }
            ));
        }
        if !need.tools.is_empty() {
            o.push_str(&format!(
                "; done outside Icarus by {}",
                need.tools.join(", ")
            ));
        }
        o.push('\n');
    }
    for c in devices {
        o.push_str(&format!("\n{}\n  {}\n", c.name, c.summary()));
        for (t, cell) in row(c, n) {
            o.push_str(&format!("  {:<20} {}\n", t.name(), cell.text(t)));
        }
    }
    o
}

/// Whether the job is on an ECU's memory (its family matters).
fn memory_task(t: Task) -> bool {
    matches!(t, Task::EcuRead | Task::EcuFlash)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::devices::{
        identify, ADAPTERS, MONGOOSE, OBDLINK_EX, OBDLINK_MX_PLUS, OPENPORT_20, SLCAN, STAND_IN,
    };

    fn tacoma() -> &'static Needs {
        needs_for(
            Some("toyota"),
            &VehicleFit {
                year: Some(2018),
                name: Some("Tacoma TRD 3.5L".into()),
            },
        )
    }

    fn reasons(c: &Capability, t: Task) -> Vec<String> {
        match cell(c, t, tacoma()) {
            Cell::NotCapable(w) => w,
            Cell::Capable(w) => panic!("{} capable of {}: {w:?}", c.name, t.name()),
        }
    }

    /// ICA-131: a 2016-2023 Tacoma's grid. An OBDLink MX+ is not capable of a flash over Bluetooth; an OBDLink EX has no
    /// boot-pin or programming-voltage control, an unmeasured block-transfer speed and no flash family; an OpenPort 1.3U
    /// has no CAN; an OpenPort 2.0 is untested. Every one of the MX+, the EX and the OpenPort 2.0 reads the Tacoma's
    /// codes; no flash cell says "yes".
    #[test]
    fn a_tacomas_grid_says_which_cable_for_which_job() {
        let n = tacoma();
        assert_eq!(n.name, "2016-2023 Toyota Tacoma");
        assert_eq!(n.ecu_flash.bus, Line::Can11);
        assert_eq!(
            reasons(&OBDLINK_MX_PLUS, Task::EcuFlash),
            ["Bluetooth: not wired, and a dropped link mid-write can brick the module"]
        );
        assert_eq!(
            reasons(&OBDLINK_EX, Task::EcuFlash),
            [
                "no boot-pin or programming-voltage control",
                "block-transfer speed unmeasured",
                "no flash family: Icarus knows no ECU family's flash for it",
            ]
        );
        let openport_13u = identify(0x0403, 0xcc4a).unwrap().capability.unwrap();
        assert_eq!(reasons(openport_13u, Task::EcuFlash), ["no CAN"]);
        assert_eq!(reasons(openport_13u, Task::Codes), ["no CAN"]);
        // a device with CAN on 29-bit IDs only is told by the width
        let wide = Capability {
            reach: crate::link::Reach {
                can11: false,
                can29: true,
                ms_can: false,
                switch29: false,
            },
            ..OBDLINK_EX
        };
        assert_eq!(reasons(&wide, Task::Codes), ["no CAN on 11-bit IDs"]);
        assert_eq!(
            reasons(&OPENPORT_20, Task::EcuFlash),
            ["untested: its driver was tried against a stand-in only"]
        );
        for c in [&OBDLINK_MX_PLUS, &OBDLINK_EX] {
            for t in [Task::Codes, Task::ModuleData, Task::BusWatch] {
                assert_eq!(
                    cell(c, t, n),
                    Cell::Capable(vec![]),
                    "{} {}",
                    c.name,
                    t.name()
                );
            }
        }
        assert_eq!(
            cell(&OPENPORT_20, Task::Codes, n),
            Cell::Capable(vec![
                "untested: its driver was tried against a stand-in only".into()
            ])
        );
        assert_eq!(
            reasons(&OPENPORT_20, Task::BusWatch),
            ["Icarus does not watch the bus through it"]
        );
        assert_eq!(
            reasons(&SLCAN, Task::Codes),
            ["listens only: it is never sent a request"]
        );
        assert!(cell(&SLCAN, Task::BusWatch, n).capable());
        assert_eq!(
            reasons(&STAND_IN, Task::EcuFlash),
            ["a stand-in: no adapter and no vehicle behind it"]
        );
        // the grid as printed: every device, no "yes" anywhere, a flash cell pointing to preflight
        let t = text(&ADAPTERS, n);
        assert!(!t.to_lowercase().contains("yes"), "{t}");
        assert!(t.contains("preflight decides"), "{t}");
        assert!(
            t.contains("ECU flash: the engine computer reprogrammed over CAN")
                && t.contains("ECU family: not known to Icarus")
                && t.contains("Toyota Techstream"),
            "{t}"
        );
        for c in ADAPTERS {
            assert!(t.contains(&format!("\n{}\n", c.name)), "{}: {t}", c.name);
        }
        assert!(
            t.contains(
                "OBDLink MX+\n  CAN (11- and 29-bit), MS-CAN, K-line, J1850; no boot-pin or programming-voltage \
                 control; not J2534; not wired (Bluetooth); reads the battery's voltage; talks or listens only"
            ),
            "{t}"
        );
        // a flash cell a device could pass would still say "capable", never "yes"
        let known = Needs {
            ecu_flash: Need {
                family: Some("a family".into()),
                extra_pins: vec![],
                ..n.ecu_flash.clone()
            },
            ..n.clone()
        };
        assert_eq!(
            cell(&OBDLINK_EX, Task::EcuFlash, &known).word(Task::EcuFlash),
            "not capable"
        );
        assert_eq!(
            Cell::Capable(vec![]).word(Task::EcuFlash),
            "capable (the flash's preflight decides)"
        );
        assert!(!cell(&MONGOOSE, Task::EcuFlash, n).capable());
    }

    /// The needs are found by make, model and year; a Tacoma outside the years, another Toyota, another make or no
    /// vehicle at all get any OBD-II vehicle's; every built-in file reads.
    #[test]
    fn needs_are_found_by_make_model_and_year() {
        let fit = |year: u16, name: &str| VehicleFit {
            year: Some(year),
            name: Some(name.into()),
        };
        assert_eq!(
            needs_for(Some("toyota"), &fit(2016, "Tacoma")).name,
            "2016-2023 Toyota Tacoma"
        );
        assert_eq!(
            needs_for(Some("toyota"), &fit(2023, "Tacoma SR5")).name,
            "2016-2023 Toyota Tacoma"
        );
        for (make, year, name) in [
            (Some("toyota"), 2015, "Tacoma"),
            (Some("toyota"), 2018, "Corolla"),
            (Some("ford"), 2018, "Tacoma"),
            (None, 2018, "Tacoma"),
        ] {
            assert_eq!(
                needs_for(make, &fit(year, name)).name,
                "any OBD-II vehicle",
                "{make:?} {year} {name}"
            );
        }
        assert_eq!(builtin().len(), BUILTIN.len());
        let generic = needs_for(
            None,
            &VehicleFit {
                year: None,
                name: None,
            },
        );
        assert_eq!(generic.codes.bus, Line::Obd);
        // a field the format does not know is refused, as a profile's is
        assert!(
            toml::from_str::<File>("[[vehicle]]\nname = \"x\"\nsource = \"\"\nflash = 1\n")
                .is_err()
        );
    }

    /// ICA-131: the table is advice, never a gate. By file name in every crate, the Read-Only lock (`lock.rs`), the
    /// links that hold the floor under it (`elm.rs`, `link.rs`, `passthru.rs`, `canlink.rs`), the key-module fence, each
    /// write path and its allow-list (`actuator.rs`, `clear.rs`, `settings.rs`, `service.rs`, `asbuilt.rs`, `uds.rs`'s
    /// read-only check), the discovery reads and module data's gates (`discover.rs`, `moddata.rs`), the window's worker
    /// that runs the writes and its confirmations (`worker.rs`, `confirm.rs`), and any preflight, memory-read or flash
    /// code (none exists yet) name nothing of it. Each named file must be there, so a rename does not pass unseen.
    #[test]
    fn no_lock_or_write_path_reads_the_table() {
        const GATES: [&str; 16] = [
            "lock.rs",
            "elm.rs",
            "link.rs",
            "passthru.rs",
            "canlink.rs",
            "fence.rs",
            "actuator.rs",
            "clear.rs",
            "settings.rs",
            "service.rs",
            "asbuilt.rs",
            "uds.rs",
            "discover.rs",
            "moddata.rs",
            "worker.rs",
            "confirm.rs",
        ];
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut files = Vec::new();
        let mut dirs = vec![root.clone()];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(&d).unwrap().flatten() {
                let p = e.path();
                let name = e.file_name().to_string_lossy().to_lowercase();
                if p.is_dir() && name != "target" && !name.starts_with('.') {
                    dirs.push(p);
                } else if name.ends_with(".rs") {
                    files.push((name, p));
                }
            }
        }
        let gates: Vec<_> = files
            .iter()
            .filter(|(n, _)| {
                GATES.contains(&n.as_str())
                    || ["preflight", "readmem", "flash"]
                        .iter()
                        .any(|w| n.contains(w))
            })
            .collect();
        for g in GATES {
            assert!(gates.iter().any(|(n, _)| n == g), "{g} is found: {files:?}");
        }
        for (_, p) in gates {
            let src = std::fs::read_to_string(p).unwrap();
            for name in [
                "cables::",
                "Capability",
                "capability",
                "ADAPTERS",
                "needs_for",
                "cable_row",
            ] {
                assert!(
                    !src.contains(name),
                    "{} reads the cables table ({name})",
                    p.display()
                );
            }
        }
    }
}
