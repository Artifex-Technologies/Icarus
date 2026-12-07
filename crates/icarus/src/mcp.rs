//! `icarus mcp`: Icarus as a Model Context Protocol server (stdio, JSON-RPC 2.0, one message per line), so an assistant
//! (Sarina, through her operator file ~/.sarina/mcp.json) can read a vehicle and explain it.
//!
//! **Read-only, always.** The tools here only read: identity, codes with their meanings, the freeze frame, live values,
//! every module's codes, the tires/gears arithmetic, and the learning sessions Icarus saved while watching another tool. Clearing codes, actuator tests and anything else that changes a
//! vehicle are never offered to a model (a test checks the tool list), as Sarina's own rules keep launching agents
//! CLI-only. Nothing from an immobilizer, smart-key or certification module is given out (`icarus_obd::fence`): the
//! module list does not ask them, module data sends them no data request, and a learning session never holds their
//! messages. The adapter is the one named with `--adapter` or by ICARUS_ADAPTER in the server's environment, else the one
//! the window last used: an ELM327/STN adapter, or a Linux CAN interface (`can:can0`, ICA-67), opened the one way the
//! command line opens it (`icarus_obd::connect`). On a CAN interface every vehicle tool reads as on an adapter, but
//! no battery voltage is given (a CAN interface has no ATRV), and `vehicle_modules` reaches only the modules on the
//! interface's own bus (none on Ford's medium-speed CAN, the K-line or J1850). An SLCAN adapter is listen-only and is
//! refused; a J2534 cable and a DoIP vehicle are the command line's only for now.
//! What a tool says may go on to a model in the cloud, so no tool hands on the VIN whole or a module's serial number:
//! `vehicle_check` hides the VIN's own serial number (its last 6 characters) unless asked for it (`show_vin`); a learning
//! session is saved with both masked (`bus::Analyzer`'s log); and module data never reads either (`moddata`'s gates).

use icarus_obd::connect::Devices;
use icarus_obd::link::Link;
use icarus_obd::{dtc, garage, j1979, learning, report, uds, vehicles};
use serde_json::{json, Value};
use std::io::{BufRead, Write};

/// Icarus's own version: the VERSION file at the top of the repository, read when this is built (Labyrinth_OS's docs/VERSIONING.md).
const VERSION: &str = include_str!("../../../VERSION").trim_ascii();

fn tool_list() -> Value {
    json!([
        {
            "name": "explain_code",
            "description": "What a vehicle trouble code means, where to start and the parts usually involved. Offline.",
            "inputSchema": {"type": "object", "properties": {
                "code": {"type": "string", "description": "e.g. P0171"},
                "vehicle": {"type": "string", "description": "optional, e.g. 2017 Toyota Tacoma"}
            }, "required": ["code"]}
        },
        {
            "name": "vehicle_check",
            "description": "Read the connected vehicle (OBD adapter): identity, check-engine light, readiness, whether its codes may have been cleared recently (distance, warm-ups and engine time since the counters were reset: by a clear, a battery disconnect or another engine computer), trouble codes explained, freeze frame, current values. Read-only. The VIN's last 6 characters (its serial number) are hidden unless show_vin is true.",
            "inputSchema": {"type": "object", "properties": {
                "show_vin": {"type": "boolean", "description": "optional: the whole VIN; only when the person asks for it"}
            }}
        },
        {
            "name": "vehicle_modules",
            "description": "Every module's own trouble codes (ABS, airbags, transmission, body), explained. Read-only; can take a minute.",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "module_data",
            "description": "Each module's own values (a dealer tool's data list: transmission temperature, knock correction, wheel speeds, tire pressures...), read once from the vehicle with the module-data set that fits it (imported from OBDb or ABRP, or the simulator's). Read-only: data reads only (services 21 and 22), paced, airbag modules identity only. Optional: one module by its ID (701, 750.2A).",
            "inputSchema": {"type": "object", "properties": {
                "module": {"type": "string", "description": "optional: one module, e.g. 701 or 750.2A"}
            }}
        },
        {
            "name": "learning_sessions",
            "description": "What Icarus saw while another diagnostic tool worked on one of my vehicles: the marks I made, the settings and output tests it learned, what it saw but could not learn, every message in words. Without a file: the list and the newest session; with one: that session. Read-only.",
            "inputSchema": {"type": "object", "properties": {
                "file": {"type": "string", "description": "optional: a session's file name from the list, e.g. learning-2026-11-08-1530.md"}
            }}
        },
        {
            "name": "drive_logs",
            "description": "Recorded drives (icarus obd live --csv): without a file, the list and a summary of the newest; with one, that drive's summary: fuel trims for each bank by driving condition (idle, light, moderate, hard) and the gap between the banks, the rear oxygen sensors, coolant and voltage, sudden timing drops (at the rev limiter or a shift, or other), what limited the vehicle while the pedal was held open (what each stretch looks like: the speed limiter, the rev limit, the throttle held back; with its time, speed in mph, the readings that say so and the rules used; none found says how long one would have had to last to show), and for a drive recorded with GPS how far the speed the vehicle reports (PID 0D) is off over the whole drive (percent, lag, spread); and the trip figures, each marked as an estimate where it is one: miles (the vehicle's speed corrected for its saved tires, and the GPS distance beside it), gallons used (the engine's fuel rate, or mass air flow over the drive's blend's air/fuel ratio, corrected by the vehicle's fill-ups once a tank between two of them was wholly recorded, else said as not corrected and why), gallons idling, mpg, idle time and its share, stops and the longest, average and top mph, the hardest acceleration and braking; and acceleration and braking times found by themselves (0-60, 30-60, 40-70 and 50-70 mph, 60-0 with the stopping distance, the 1/8 and 1/4 mile with the speed at the line), the best (never a split run: the speed dipped on the way) and the last of each, each to a tenth of a second with the rows a second behind it and their widest spacing, a run ended when the speed stops gaining, readings and times past what a vehicle does left out, a run read from too few rows never the best, timed on GPS speed when recorded else the tire-corrected speed, road grade not taken into account; and the events: each change of a state-like value (a lock, a door, the gear, 4WD, cruise, the A/C clutch) with its time, the speed in mph, engine speed and the other states then, a change counted once it holds for two reads (also for an icarus obd data --every --csv file of module values alone). Offline: reads files only.",
            "inputSchema": {"type": "object", "properties": {
                "file": {"type": "string", "description": "optional: a recording's file name from the list, e.g. drive-2026-11-13_132432.csv"}
            }}
        },
        {
            "name": "tires_gears",
            "description": "Speedometer error and gearing for a tire size change, and the regear that restores stock.",
            "inputSchema": {"type": "object", "properties": {
                "stock": {"type": "string", "description": "e.g. P265/65R17"},
                "new": {"type": "string", "description": "e.g. LT285/70R17"},
                "stock_ratio": {"type": "number"},
                "installed_ratio": {"type": "number"},
                "speed": {"type": "number"}
            }, "required": ["stock", "new"]}
        }
    ])
}

/// The recorded drives: the list (newest first, at most 20) and the newest one's summary, or the named one's.
fn drive_logs(file: Option<&str>) -> Result<String, String> {
    drive_logs_in(&icarus_obd::drivelog::folders(), file)
}

/// `drive_logs` on the recordings in these folders (a test gives its own).
fn drive_logs_in(dirs: &[std::path::PathBuf], file: Option<&str>) -> Result<String, String> {
    use icarus_obd::drivelog;
    let dirs = dirs.to_vec();
    if let Some(f) = file.filter(|f| !f.is_empty()) {
        let p = drivelog::by_name(&dirs, f).ok_or_else(|| format!("no recording named {f}"))?;
        return drivelog::summarize_file(&p);
    }
    let all = drivelog::list(&dirs);
    let Some(newest) = all.first() else {
        return Ok(
            "No recorded drives yet (icarus obd live ... --csv FILE, or Record in the window)."
                .into(),
        );
    };
    let mut out = String::from("Recordings, newest first:\n");
    for p in all.iter().take(20) {
        out.push_str(&format!(
            "- {}\n",
            p.file_name()
                .map(|f| f.to_string_lossy())
                .unwrap_or_default()
        ));
    }
    out.push('\n');
    out.push_str(
        &drivelog::summarize_file(newest)
            .unwrap_or_else(|e| format!("The newest could not be read: {e}")),
    );
    Ok(out)
}

/// The saved learning sessions, newest first: (file, which vehicle). Reads only (no folder is made).
fn all_sessions() -> Vec<(std::path::PathBuf, String)> {
    let mut v: Vec<(std::path::PathBuf, String)> = Vec::new();
    for (_, name, dir) in garage::vehicles() {
        let label = name.unwrap_or_else(|| "a vehicle".into());
        v.extend(
            learning::sessions(&dir.join("Logs"))
                .into_iter()
                .map(|p| (p, label.clone())),
        );
    }
    if let Some(sim) = icarus_obd::audit::path().and_then(|p| p.parent().map(|d| d.join("sim"))) {
        v.extend(
            learning::sessions(&sim)
                .into_iter()
                .map(|p| (p, "the simulated vehicle".to_string())),
        );
    }
    v.sort_by_key(|(p, _)| std::cmp::Reverse(std::fs::metadata(p).and_then(|m| m.modified()).ok()));
    v
}

fn learning_sessions(file: Option<&str>) -> Result<String, String> {
    let all = all_sessions();
    let name = |p: &std::path::Path| {
        p.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_string()
    };
    if let Some(f) = file {
        // only a session from the list: a name, never a path
        let (p, _) = all
            .iter()
            .find(|(p, _)| name(p) == f)
            .ok_or_else(|| format!("no learning session named {f:?}"))?;
        return std::fs::read_to_string(p).map_err(|e| e.to_string());
    }
    let Some((newest, _)) = all.first() else {
        return Ok(
            "Icarus has no learning sessions yet (the Learning page, or icarus learn, makes one)."
                .into(),
        );
    };
    let mut t = String::from("Learning sessions, newest first:\n");
    for (p, v) in all.iter().take(20) {
        t += &format!("- {} ({v})\n", name(p));
    }
    t += "\nThe newest:\n\n";
    t += &std::fs::read_to_string(newest).map_err(|e| e.to_string())?;
    Ok(t)
}

/// The adapter named with `icarus mcp --adapter` (ICA-67), kept for the server's run.
static NAMED: std::sync::OnceLock<String> = std::sync::OnceLock::new();

fn connect() -> Result<Box<dyn Link>, String> {
    icarus_obd::ifacelock::set_purpose("icarus mcp");
    let spec = adapter_for(
        NAMED.get().cloned().or_else(|| {
            std::env::var("ICARUS_ADAPTER")
                .ok()
                .filter(|a| !a.trim().is_empty())
        }),
        icarus_obd::drive::remembered_adapter,
        icarus_obd::devices::may_open_by_itself,
        &icarus_obd::roles::Roles::load(),
    )?;
    open(&spec, &Devices::this())
}

/// The adapter `spec` opened as the command line and the window open it (ICA-67: `connect::adapter_or_can`): an
/// ELM327/STN adapter or a Linux CAN interface, the interface opened through `devices` (a test gives its simulated bus).
fn open(spec: &str, devices: &Devices) -> Result<Box<dyn Link>, String> {
    icarus_obd::connect::adapter_or_can(spec, icarus_obd::elm::Search::ObdIi, devices)
        .map(|(opened, _)| opened.into_link())
}

/// The adapter an assistant's question is asked through: never while a drive is being recorded (the recording lock is
/// held: by `icarus record` for its whole drive, the window's Record drive, `icarus obd live --csv`), since a second
/// program on the vehicle, or on its one Bluetooth connection, would cut into the recording. Then the adapter named in
/// this server's definition (ICARUS_ADAPTER), else the one the window remembers (never a stand-in:
/// `drive::remembered_adapter`), opened by itself only while the device at it names itself an OBD adapter (`gate`:
/// `devices::may_open_by_itself`, so a J2534 flasher or a board that took the remembered port is never sent ELM327
/// commands). Never one set to listen only (`roles`, the window's Settings), named or remembered.
fn adapter_for(
    named: Option<String>,
    remembered: impl FnOnce() -> Option<String>,
    gate: impl FnOnce(&str) -> Result<(), String>,
    roles: &icarus_obd::roles::Roles,
) -> Result<String, String> {
    if let Some(p) = icarus_obd::drivelog::recording_now() {
        return Err(format!(
            "a drive is being recorded ({}); drive_logs reads recordings, the one being written included",
            p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()
        ));
    }
    if let Some(n) = named {
        roles.may_talk(&n)?;
        return Ok(n);
    }
    let spec = remembered().ok_or_else(|| {
        "no adapter: set ICARUS_ADAPTER in this server's definition (e.g. bt:AA:BB:CC:DD:EE:FF), or connect once in the \
         window"
            .to_string()
    })?;
    roles.may_talk(&spec)?;
    gate(&spec)?;
    Ok(spec)
}

/// One code in words, a maker's code by its meaning for the vehicle `fit` (ICA-177).
fn code_line(
    code: &str,
    extra: &str,
    profile: Option<&vehicles::Profile>,
    fit: &vehicles::VehicleFit,
) -> String {
    match dtc::explain_for(code, profile, fit) {
        Ok(i) => {
            let text = i.text.clone().unwrap_or_else(|| {
                if i.standard {
                    "(no description yet)".into()
                } else {
                    "the maker's own code".into()
                }
            });
            let mut s = format!("- {code}{extra}: {text}");
            if !s.ends_with(['.', '!', '?']) {
                s.push('.');
            }
            if let Some(h) = i.hint {
                s += &format!(" Where to start: {h}");
            }
            for (label, t) in dtc::depth(&i) {
                s += &format!(" {label}: {t}.");
            }
            let p = dtc::parts(code);
            if !p.is_empty() {
                s += &format!(" Parts usually involved: {}.", p.join(", "));
            }
            s
        }
        Err(e) => format!("- {code}: {e}"),
    }
}

/// Values in words, US units first and metric after as the report gives them (`icarus_obd::units`, ICA-202): "vehicle
/// speed 44.7 mph (72.0 km/h)".
fn values(list: &[(u8, f64)]) -> String {
    list.iter()
        .filter_map(|(p, v)| {
            j1979::pid(*p).map(|d| {
                format!(
                    "{} {}",
                    d.name.to_lowercase(),
                    icarus_obd::units::both_pid(*p, d.unit, *v, 1)
                )
            })
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// `vehicle_check`: the connected vehicle read and told (`check_text`), its VIN whole only with `show_vin`.
fn vehicle_check(show_vin: bool) -> Result<String, String> {
    vehicle_check_on(&mut *connect()?, show_vin)
}

/// `vehicle_check` on a connected vehicle.
fn vehicle_check_on(elm: &mut dyn Link, show_vin: bool) -> Result<String, String> {
    let all = vehicles::load(vehicles::user_dir().as_deref()).0;
    let d = report::collect(elm, &all, false).map_err(|e| e.to_string())?;
    let notes = dropped_notes(elm);
    Ok(check_text(&d, &notes, show_vin))
}

/// What `vehicle_check` says of a reading `d`, after `notes`. The VIN's serial number (its last 6 characters) is hidden
/// unless `show_vin` (ICA-106): what a tool says may go on to a model in the cloud, and the rest of the VIN (maker, model,
/// year, plant) is what an explanation needs.
fn check_text(d: &report::Diagnosis, notes: &str, show_vin: bool) -> String {
    let mut o = notes.to_string();
    let vin = match d.vin.as_deref() {
        None => "not given".to_string(),
        Some(v) if show_vin => v.to_string(),
        Some(v) => format!(
            "{} (its last 6 characters hidden; show_vin gives them)",
            icarus_obd::vin::masked(v)
        ),
    };
    o += &format!("Vehicle: VIN {vin}");
    if let Some(v) = &d.vin_info {
        o += &format!(
            ", built in {}{}",
            v.region,
            v.year
                .map(|y| format!(", model year {y}"))
                .unwrap_or_default()
        );
    }
    if let Some(n) = d
        .vehicle
        .as_ref()
        .map(|v| v.name())
        .filter(|n| !n.is_empty())
    {
        o += &format!(", named \"{n}\"");
    }
    o += &format!(
        ". Make profile: {}. Protocol: {}.",
        d.profile
            .as_ref()
            .map_or("generic OBD-II", |p| p.name.as_str()),
        d.protocol
    );
    if let Some(v) = d.voltage {
        o += &format!(" Battery {v:.1} V.");
    }
    o += "\n";
    for (module, m) in &d.monitors {
        let open: Vec<&str> = m.tests.iter().filter(|t| !t.1).map(|t| t.0).collect();
        o += &format!("{module}: check-engine light {}, {} confirmed code(s); monitors not yet complete: {}.\n", if m.mil { "ON" } else { "off" }, m.codes, if open.is_empty() { "none".into() } else { open.join(", ") });
    }
    if let Some(f) = d.fuel_system {
        o += &format!("Fuel system: {f}.\n");
    }
    // ICA-174: a clear hides codes, so an assistant is told whether the counters were reset recently (a clear, the
    // battery, another engine computer) before it reads "no codes" as healthy
    if let Some(c) = &d.cleared {
        o += &format!("Codes recently cleared? {}.\n", c.headline());
        for n in c.notes() {
            o += &format!("  {n}.\n");
        }
    }
    if d.codes.is_empty() {
        o += "No OBD-II trouble codes stored, pending or permanent.\n";
    } else {
        o += "Trouble codes:\n";
        let fit = vehicles::VehicleFit::with(d.vin.as_deref(), d.vehicle.as_ref());
        for (kind, module, codes) in &d.codes {
            for c in codes {
                o += &code_line(c, &format!(" ({kind}, {module})"), d.profile.as_ref(), &fit);
                o += "\n";
            }
        }
    }
    for f in &d.freeze {
        o += &format!(
            "Freeze frame{}: {}.\n",
            f.code
                .as_ref()
                .map(|c| format!(" (when {c} set)"))
                .unwrap_or_default(),
            values(&f.values)
        );
    }
    if !d.snapshot.is_empty() {
        o += &format!("Now: {}.\n", values(&d.snapshot));
    }
    let failing: Vec<String> = d
        .selftests
        .iter()
        .filter(|t| !t.passed())
        .map(|t| format!("{} ({})", t.monitor_label(), t.test_label()))
        .collect();
    if !d.selftests.is_empty() {
        o += &format!(
            "On-board test results: {} read, {} failing{}.\n",
            d.selftests.len(),
            failing.len(),
            if failing.is_empty() {
                String::new()
            } else {
                format!(": {}", failing.join("; "))
            }
        );
    }
    o
}

/// `module_data` on a connected vehicle: the values as text, with the set's attribution.
fn module_data_on(elm: &mut dyn Link, module: Option<&str>) -> Result<String, String> {
    let all = vehicles::load(vehicles::user_dir().as_deref()).0;
    let us = icarus_core::moddata::units::us_customary();
    Ok(icarus_obd::vehicledata::read(elm, &all, module, us)?.text())
}

fn vehicle_modules() -> Result<String, String> {
    let mut elm = connect()?;
    let all = vehicles::load(vehicles::user_dir().as_deref()).0;
    vehicle_modules_on(&mut *elm, &all, &icarus_obd::fence::current())
}

/// Every module's codes on a connected vehicle. The immobilizer, smart-key and certification modules (`fence`) are not
/// asked, so nothing from them reaches an assistant.
fn vehicle_modules_on(
    elm: &mut dyn Link,
    all: &[vehicles::Profile],
    fence: &icarus_obd::fence::Fence,
) -> Result<String, String> {
    let e = |x: icarus_obd::elm::ObdError| x.to_string();
    let vin = j1979::vin(elm).map_err(e)?;
    let fit = vehicles::VehicleFit::of(vin.as_deref());
    let profile = vin
        .as_deref()
        .and_then(|v| vehicles::for_vin(all, v))
        .cloned()
        .or_else(|| vehicles::find(all, "generic").ok().cloned());
    let mut o = String::new();
    let protocol = elm.protocol();
    for m in profile
        .as_ref()
        .map(|p| vehicles::candidates_on(p, protocol))
        .unwrap_or_default()
    {
        if m.unreachable(elm.reach()).is_some() {
            continue;
        }
        if let Some(k) = fence.at(m.tx, m.ext, m.rx()) {
            o += &format!(
                "{:03X} {}: not asked ({}: nothing from a key module is given to an assistant).\n",
                m.tx,
                m.name,
                k.describe()
            );
            continue;
        }
        let (tx, rx) = (m.tx, m.rx());
        let codes = match uds::at_module(elm, &m, |l| {
            if !uds::present(l, tx, rx)? {
                return Ok(None);
            }
            uds::module_dtcs(l, tx, rx).map(Some)
        }) {
            // the adapter refused to switch to that module's bus
            Err(icarus_obd::elm::ObdError::Adapter(_)) if m.on_ms_can() => continue,
            r => r.map_err(e)?,
        };
        let Some(codes) = codes else { continue };
        match codes {
            Err(why) => {
                o += &format!(
                    "{:03X} {}: answered, but none of Icarus's requests gave its codes ({why}).\n",
                    m.tx, m.name
                )
            }
            // a module listing every code it can set, none failed (UDS 19 02 FF), is clean (ICA-207)
            Ok(read) => match read.none_failed() {
                Some(clean) => o += &format!("{:03X} {}: {clean}.\n", m.tx, m.name),
                None => {
                    o += &format!("{:03X} {}:\n", m.tx, m.name);
                    for c in &read.codes {
                        o += &code_line(
                            &c.code,
                            &format!(" ({})", c.states.join(", ")),
                            profile.as_ref(),
                            &fit,
                        );
                        o += "\n";
                    }
                    if let Some(more) = read.others() {
                        o += &format!("{more}.\n");
                    }
                }
            },
        }
    }
    if o.is_empty() {
        o = "No module answered.".into();
    }
    o += &dropped_notes(elm);
    Ok(o)
}

/// The notes on modules left out of a broadcast's answers (`Link::take_dropped`), one line each, so none is lost silently.
fn dropped_notes(elm: &mut dyn Link) -> String {
    elm.take_dropped()
        .iter()
        .map(|n| format!("Note: {n}.\n"))
        .collect()
}

/// Whether `vehicle_check` was asked for the whole VIN: only by `show_vin: true`. Anything else (left out, false, the text
/// "true", a number) hides its serial number.
fn show_vin(args: &Value) -> bool {
    args.get("show_vin").and_then(Value::as_bool) == Some(true)
}

fn call(name: &str, args: &Value) -> Result<String, String> {
    let s = |k: &str| args.get(k).and_then(|v| v.as_str()).map(str::to_string);
    let n = |k: &str| args.get(k).and_then(|v| v.as_f64());
    match name {
        "explain_code" => {
            let code = s("code").ok_or("give a code, e.g. P0171")?;
            let all = vehicles::load(vehicles::user_dir().as_deref()).0;
            let vehicle = s("vehicle").map(|v| garage::Described::parse(&v));
            let profile = vehicle
                .as_ref()
                .and_then(|v| vehicles::find(&all, &v.make).ok());
            let fit = vehicles::VehicleFit::with(None, vehicle.as_ref());
            let i = dtc::explain_for(&code, profile, &fit).map_err(|e| e.to_string())?;
            Ok(format!(
                "{}\n{}",
                dtc::anatomy(&i),
                code_line(&i.code, "", profile, &fit)
            ))
        }
        "vehicle_check" => vehicle_check(show_vin(args)),
        "drive_logs" => drive_logs(args["file"].as_str()),
        "vehicle_modules" => vehicle_modules(),
        "module_data" => module_data_on(&mut *connect()?, s("module").as_deref()),
        "learning_sessions" => learning_sessions(s("file").as_deref()),
        "tires_gears" => {
            let stock =
                icarus_core::tires::Tire::parse(&s("stock").ok_or("give the stock tire size")?)?;
            let new = icarus_core::tires::Tire::parse(&s("new").ok_or("give the new tire size")?)?;
            let (gear, installed, speed) = (
                n("stock_ratio"),
                n("installed_ratio"),
                n("speed").unwrap_or(65.0),
            );
            let c = icarus_core::tires::change(
                stock,
                new,
                speed,
                gear,
                installed.filter(|_| gear.is_some()),
            );
            Ok(icarus_core::tires::explain(&c, speed, gear, installed).join("\n"))
        }
        other => Err(format!("no tool {other}")),
    }
}

/// Answers one JSON-RPC message (None for a notification).
pub fn handle(msg: &Value) -> Option<Value> {
    let id = msg.get("id").cloned()?;
    let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
    let result = match method {
        "initialize" => {
            let version = msg
                .pointer("/params/protocolVersion")
                .and_then(|v| v.as_str())
                .unwrap_or("2024-11-05");
            json!({"protocolVersion": version, "capabilities": {"tools": {}}, "serverInfo": {"name": "icarus", "version": VERSION}})
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools": tool_list()}),
        "tools/call" => {
            let name = msg
                .pointer("/params/name")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let args = msg
                .pointer("/params/arguments")
                .cloned()
                .unwrap_or(json!({}));
            match call(name, &args) {
                Ok(text) => json!({"content": [{"type": "text", "text": text}], "isError": false}),
                Err(e) => json!({"content": [{"type": "text", "text": e}], "isError": true}),
            }
        }
        _ => {
            return Some(
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("no method {method}")}}),
            )
        }
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

/// `icarus mcp [--adapter A]`: the adapter named for this server's run, ahead of ICARUS_ADAPTER (ICA-67). Nothing else
/// is taken.
fn take_adapter(args: &[String]) -> Result<Option<String>, String> {
    match args {
        [] => Ok(None),
        [flag, a] if flag == "--adapter" && !a.trim().is_empty() && !a.starts_with("--") => {
            Ok(Some(a.trim().to_string()))
        }
        _ => Err("usage: icarus mcp [--adapter A] (A: an OBD adapter, or a CAN interface such as can:can0)".into()),
    }
}

/// Serves on stdin/stdout until stdin closes; `args` are what follows `icarus mcp`.
pub fn serve(args: &[String]) -> Result<(), String> {
    if let Some(a) = take_adapter(args)? {
        let _ = NAMED.set(a);
    }
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => handle(&msg),
            Err(_) => Some(
                json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "not JSON"}}),
            ),
        };
        if let Some(r) = reply {
            writeln!(out, "{r}").map_err(|e| e.to_string())?;
            out.flush().map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use icarus_obd::elm::Elm;

    /// ICA-67: `icarus mcp --adapter can:vcan0` opens the CAN interface the one way the command line and the window do
    /// (`connect::adapter_or_can`, on the simulated bus here), and the vehicle tools read through it: the vehicle check
    /// (with no battery line: a CAN interface reads none), every module's codes, and module data. An SLCAN adapter is
    /// refused, being listen-only; `--adapter` is the only option the server takes.
    #[test]
    fn mcp_reads_a_vehicle_through_a_can_interface() {
        use icarus_obd::canlink::{Frames, SimBus};
        let can = |ifn: &str| -> std::io::Result<(Box<dyn Frames>, Option<u32>)> {
            assert_eq!(ifn, "vcan0");
            Ok((Box::new(SimBus::new(icarus_obd::sim::SimCar::new())), None))
        };
        let serial = |_: &str, _: u32| -> std::io::Result<Box<dyn icarus_obd::port::Port>> {
            panic!("no serial port is opened here")
        };
        let devices = Devices {
            can: &can,
            serial: &serial,
            lock: &icarus_obd::connect::no_lock,
        };
        let line = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            take_adapter(&line(&["--adapter", "can:vcan0"])),
            Ok(Some("can:vcan0".to_string()))
        );
        assert_eq!(take_adapter(&[]), Ok(None));
        assert!(take_adapter(&line(&["--read-write"])).is_err());
        let mut link = open("can:vcan0", &devices).unwrap();
        assert!(
            link.adapter().starts_with("SocketCAN vcan0"),
            "{}",
            link.adapter()
        );
        let check = vehicle_check_on(&mut *link, false).unwrap();
        assert!(
            check.contains("Vehicle: VIN ")
                && check.contains("Protocol: ISO 15765-4 CAN, 11-bit IDs"),
            "{check}"
        );
        assert!(check.contains("Trouble codes:"), "{check}");
        assert!(!check.contains("Battery"), "no battery reading: {check}");
        let modules = vehicle_modules_on(
            &mut *link,
            &vehicles::builtin(),
            &icarus_obd::fence::Fence::default(),
        )
        .unwrap();
        assert!(modules.contains("700 engine (UDS)"), "{modules}");
        let data = module_data_on(&mut *link, Some("701")).unwrap();
        assert!(data.contains("701"), "{data}");
        let Err(e) = open("slcan:/dev/ttyACM0", &devices) else {
            panic!("an SLCAN adapter opened to talk through")
        };
        assert!(e.contains("listen-only"), "{e}");
    }

    /// Every tool offered; a new one is added here only after checking it cannot change a vehicle.
    const TOOLS: &[&str] = &[
        "explain_code",
        "vehicle_check",
        "vehicle_modules",
        "module_data",
        "learning_sessions",
        "drive_logs",
        "tires_gears",
    ];

    #[test]
    fn only_reading_tools_are_offered() {
        let r = handle(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).unwrap();
        let names: Vec<String> = r["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(names, TOOLS);
        for n in &names {
            for banned in [
                "clear", "test", "flash", "write", "actuator", "control", "reset",
            ] {
                assert!(!n.contains(banned), "{n} would change a vehicle");
            }
        }
    }

    /// ICA-194: nothing of a bench ECM is offered: no tool names or describes the bench check or its baselines, and
    /// asking for one is refused as a tool that is not there.
    #[test]
    fn no_bench_tool_is_offered() {
        let r = handle(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).unwrap();
        for t in r["result"]["tools"].as_array().unwrap() {
            let said = t.to_string().to_lowercase();
            assert!(!said.contains("bench"), "{said}");
        }
        for name in ["bench_check", "bench", "bench_list", "bench_compare"] {
            let r = handle(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": name, "arguments": {}}})).unwrap();
            assert_eq!(r["result"]["isError"], true, "{name}");
        }
    }

    /// ICA-156: nothing of a backup is offered: no tool names or describes the backup vault, a memory read or a flash
    /// dump, and asking for one is refused as a tool that is not there. (CONTRACTS.md says so too.)
    #[test]
    fn no_backup_or_memory_read_tool_is_offered() {
        let r = handle(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).unwrap();
        // the allow-list is the real guard: exactly these tools, so no backup tool can be among them
        let names: Vec<&str> = r["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, TOOLS);
        for t in r["result"]["tools"].as_array().unwrap() {
            let said = t.to_string().to_lowercase();
            for word in [
                "backup",
                "vault",
                "eeprom",
                "immobilizer",
                "read_memory",
                "read memory",
            ] {
                assert!(!said.contains(word), "{word}: {said}");
            }
        }
        for name in [
            "backup",
            "backup_import",
            "backup_list",
            "backup_show",
            "backup_export",
            "read_memory",
            "readmem",
            "read_ecu",
        ] {
            let r = handle(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": name, "arguments": {}}})).unwrap();
            assert_eq!(r["result"]["isError"], true, "{name}");
        }
        let contracts = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/CONTRACTS.md"
        ))
        .unwrap();
        assert!(
            contracts.to_lowercase().contains("backup"),
            "CONTRACTS.md speaks of the backup vault"
        );
    }

    /// ICA-126: the identifier sweep (`icarus obd discover`, `icarus obd find`) is started by me and is no tool: none is
    /// offered or described, asking for one is refused, and CONTRACTS.md says so.
    #[test]
    fn no_discover_tool_is_offered() {
        let r = handle(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).unwrap();
        for t in r["result"]["tools"].as_array().unwrap() {
            let said = t.to_string().to_lowercase();
            for word in ["discover", "sweep", "find_identifiers"] {
                assert!(!said.contains(word), "{word}: {said}");
            }
        }
        for name in [
            "discover",
            "obd_discover",
            "find",
            "obd_find",
            "sweep",
            "discover_module",
        ] {
            let r = handle(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": name, "arguments": {}}})).unwrap();
            assert_eq!(r["result"]["isError"], true, "{name}");
        }
        let contracts = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/CONTRACTS.md"
        ))
        .unwrap();
        assert!(
            contracts.to_lowercase().contains("identifier sweep"),
            "CONTRACTS.md says the identifier sweep is no tool"
        );
    }

    /// ICA-195, ICA-196: nothing of an ECM swap or the recovery ladder is offered, so no immobilizer status, code or
    /// registration step reaches a model (or Norn, which reads this server): no tool names or describes either, asking for
    /// one is refused as a tool that is not there, and CONTRACTS.md says so.
    #[test]
    fn no_ecu_swap_or_recovery_tool_is_offered_and_no_immobilizer_status_reaches_a_model() {
        let r = handle(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).unwrap();
        for t in r["result"]["tools"].as_array().unwrap() {
            let said = t.to_string().to_lowercase();
            for word in [
                "swap",
                "recover",
                "b2799",
                "immobilizer",
                "registration",
                "techstream",
            ] {
                assert!(!said.contains(word), "{word}: {said}");
            }
        }
        for name in [
            "ecu",
            "ecu_swap",
            "swap",
            "ecu_recover",
            "recover",
            "immobilizer_status",
        ] {
            let r = handle(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": name, "arguments": {}}})).unwrap();
            assert_eq!(r["result"]["isError"], true, "{name}");
        }
        let contracts = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/CONTRACTS.md"
        ))
        .unwrap()
        .to_lowercase();
        assert!(
            contracts.contains("ecm swap") && contracts.contains("recovery ladder"),
            "CONTRACTS.md speaks of the ECM swap check and the recovery ladder"
        );
    }

    /// ICA-157: nothing that flashes or restores is offered: no tool names or describes a flash, a restore, a transfer or
    /// a backup's image, asking for one is refused as a tool that is not there, and CONTRACTS.md says so.
    #[test]
    fn no_flash_or_restore_tool_is_offered() {
        let r = handle(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).unwrap();
        for t in r["result"]["tools"].as_array().unwrap() {
            let said = t.to_string().to_lowercase();
            for word in [
                "flash",
                "reflash",
                "firmware",
                "restore a backup",
                "restore the backup",
                "restore the ecu",
                "write memory",
            ] {
                assert!(!said.contains(word), "{word}: {said}");
            }
        }
        for name in [
            "flash",
            "calibration_write",
            "restore",
            "backup_restore",
            "ecu_flash",
            "recover",
        ] {
            let r = handle(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": name, "arguments": {}}})).unwrap();
            assert_eq!(r["result"]["isError"], true, "{name}");
        }
        let contracts = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../docs/CONTRACTS.md"
        ))
        .unwrap()
        .to_lowercase();
        assert!(
            contracts.contains("flash or restore"),
            "CONTRACTS.md says no flash or restore tool is offered"
        );
    }

    /// ICA-106: vehicle_check hands a model the VIN without its serial number unless show_vin asks for it whole.
    #[test]
    fn vehicle_check_hides_the_vins_serial_number_unless_asked() {
        let vin = icarus_obd::sim::VIN;
        let d = report::Diagnosis {
            vin: Some(vin.to_string()),
            vin_info: icarus_obd::vin::decode(vin).ok(),
            protocol: "ISO 15765-4 CAN (11 bit ID, 500 kbaud)".into(),
            ..Default::default()
        };
        let hidden = check_text(&d, "", false);
        assert!(
            !hidden.contains(vin) && !hidden.contains(&vin[11..]),
            "{hidden}"
        );
        assert!(
            hidden.contains(&format!("VIN {}******", &vin[..11])),
            "{hidden}"
        );
        assert!(
            hidden.contains("model year"),
            "the year still reads: {hidden}"
        );
        let whole = check_text(&d, "", true);
        assert!(whole.contains(&format!("VIN {vin}")), "{whole}");
        let none = check_text(&report::Diagnosis::default(), "", false);
        assert!(none.contains("VIN not given"), "{none}");
        // the tool says how to ask for it
        let r = handle(&json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"})).unwrap();
        let tool = r["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "vehicle_check")
            .unwrap()
            .clone();
        assert_eq!(
            tool["inputSchema"]["properties"]["show_vin"]["type"],
            "boolean"
        );
        // what a tools/call's arguments ask for: the whole VIN only with show_vin true itself
        for (args, whole) in [
            (json!({}), false),
            (json!(null), false),
            (json!({"show_vin": false}), false),
            (json!({"show_vin": "true"}), false),
            (json!({"show_vin": 1}), false),
            (json!({"show_vin": null}), false),
            (json!({"show_vin": true}), true),
        ] {
            assert_eq!(show_vin(&args), whole, "{args}");
        }
    }

    /// ICA-174: vehicle_check says whether the counters since a clear were reset recently, the distance in miles first,
    /// and names in the verdict itself what resets them: a clear, the battery disconnected, another engine computer.
    #[test]
    fn vehicle_check_says_whether_the_codes_were_cleared_recently() {
        use icarus_obd::sim::SimCar;
        let all = vehicles::builtin();
        let text = |car: SimCar| {
            let mut elm = Elm::connect(Box::new(car)).unwrap();
            let d = report::collect(&mut elm, &all, false).unwrap();
            check_text(&d, "", false)
        };
        let low = text(SimCar::new().since_clear(20, 2, 25));
        assert!(
            low.contains(
                "Codes recently cleared? counters recently reset: codes cleared, the battery disconnected, or the \
                 engine computer replaced. 12 mi (20 km), 2 warm-ups and 25 min of engine running since"
            ),
            "{low}"
        );
        assert!(
            low.contains("1 monitor not yet run since: evaporative system")
                && low.contains("the counters cannot say which of the three it was"),
            "{low}"
        );
        let high = text(SimCar::new().since_clear(4000, 180, 5200));
        assert!(
            high.contains("Codes recently cleared? no sign of a recent clear: 2485 mi (4000 km), 180 warm-ups"),
            "{high}"
        );
        assert!(!high.contains("battery"), "{high}");
        let none = text(SimCar::new());
        assert!(
            none.contains("Codes recently cleared? cannot tell"),
            "{none}"
        );
    }

    /// ICA-202: vehicle_check gives the simulated vehicle's freeze frame and current values in US units first (mph, °F,
    /// psi) with metric after, through icarus_obd::units as the report does.
    #[test]
    fn vehicle_check_gives_us_units_first() {
        let mut elm = Elm::connect(Box::new(icarus_obd::sim::SimCar::new())).unwrap();
        let mut d = report::Diagnosis {
            freeze: j1979::freeze_frame(&mut elm).unwrap(),
            ..Default::default()
        };
        for p in [0x05, 0x0D, 0x0B] {
            if let Some(x) = j1979::read(&mut elm, p).unwrap().first() {
                d.snapshot.push((p, x.value));
            }
        }
        let t = check_text(&d, "", false);
        let freeze = t
            .lines()
            .find(|l| l.starts_with("Freeze frame"))
            .unwrap_or_else(|| panic!("{t}"));
        for want in [
            "vehicle speed 44.7 mph (72.0 km/h)",
            "coolant temperature 194.0 °F (90.0 °C)",
            "intake manifold pressure (map) 7.0 psi absolute (48.0 kPa)",
            "engine speed 2150.0 rpm",
        ] {
            assert!(freeze.contains(want), "{want}: {freeze}");
        }
        let now = t
            .lines()
            .find(|l| l.starts_with("Now:"))
            .unwrap_or_else(|| panic!("{t}"));
        for unit in ["mph (", "°F (", "psi absolute ("] {
            assert!(now.contains(unit), "{unit}: {now}");
        }
        assert!(!t.contains("km/h (") && !t.contains("°C ("), "{t}");
    }

    /// ICA-26: the drive_logs tool reads a recording as `obd live --csv` writes it (the adapter line first): listed, the newest
    /// summarized without a name, that one by its name, and a name outside the folders refused.
    #[test]
    fn drive_logs_reads_a_recording() {
        let dir = std::env::temp_dir().join(format!("icarus-mcp-logs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let head = "time_s,\"Engine speed [rpm]\",\"Vehicle speed [km/h]\",\"Coolant temperature [°C]\",\"Short-term fuel trim, bank 1 [%]\",\"Long-term fuel trim, bank 1 [%]\",\"Short-term fuel trim, bank 2 [%]\",\"Long-term fuel trim, bank 2 [%]\",\"Engine load [%]\",\"Control module voltage [V]\"";
        let mut csv = format!(
            "{}\n{head}\n",
            icarus_obd::drivelog::adapter_line("ELM327 v1.4b")
        );
        for k in 0..20 {
            csv.push_str(&format!(
                "{}.0,{},{},90,1.0,-6.0,0.5,-3.0,{},13.9\n",
                k,
                if k < 10 { 650 } else { 1900 },
                if k < 10 { 0 } else { (14 * (k - 9)).min(70) },
                if k < 10 { 16 } else { 35 }
            ));
        }
        std::fs::write(dir.join("drive-2026-11-24_070000.csv"), &csv).unwrap();
        let dirs = [dir.clone()];
        let all = drive_logs_in(&dirs, None).unwrap();
        assert!(
            all.contains("- drive-2026-11-24_070000.csv") && all.contains("idle"),
            "{all}"
        );
        let one = drive_logs_in(&dirs, Some("drive-2026-11-24_070000.csv")).unwrap();
        assert!(one.contains("drive-2026-11-24_070000.csv"), "{one}");
        // ICA-181: the trip figures, marked as estimates: 10 s standing, then to 70 km/h (43.5 mph) at 14 km/h a second
        assert!(
            one.contains("## Trip (estimates)")
                && one.contains("- Distance (estimate): 0.09 mi")
                && one.contains("top 43 mph")
                && one.contains("Idling: 10 s"),
            "{one}"
        );
        // ICA-121: the times, here none (60 mph is never reached, and the drive is shorter than an eighth of a mile),
        // said with the speed they would be timed on and the road grade
        assert!(
            one.contains("## Acceleration and braking times")
                && one.contains("none found")
                && one.contains("Road grade is not taken into account"),
            "{one}"
        );
        assert!(drive_logs_in(&dirs, Some("../x.csv")).is_err());
        assert!(drive_logs_in(&[dir.join("none")], None)
            .unwrap()
            .starts_with("No recorded drives yet"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_session() {
        let init = handle(&json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2025-03-26"}})).unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(
            init["result"]["serverInfo"]["version"],
            include_str!("../../../VERSION").trim(),
            "Icarus's VERSION"
        );
        assert!(
            handle(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).is_none(),
            "no answer to a notification"
        );
        let r = handle(&json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "explain_code", "arguments": {"code": "P0304"}}})).unwrap();
        let text = r["result"]["content"][0]["text"].as_str().unwrap();
        assert!(
            text.contains("Misfire detected, cylinder 4") && text.contains("ignition coil"),
            "{text}"
        );
        let r = handle(&json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "tires_gears", "arguments": {"stock": "P265/65R17", "new": "LT285/70R17", "stock_ratio": 3.91, "installed_ratio": 4.88}}})).unwrap();
        assert!(r["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("acts like a 4.56"));
        let r = handle(&json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "clear_codes", "arguments": {}}})).unwrap();
        assert_eq!(r["result"]["isError"], true);
        // module data, read-only, from the simulated vehicle
        let mut elm = Elm::connect(Box::new(icarus_obd::sim::SimCar::new())).unwrap();
        let text = module_data_on(&mut elm, Some("701")).unwrap();
        assert!(
            text.contains("Module data from the set sim") && text.contains("701"),
            "{text}"
        );
        let r = handle(&json!({"jsonrpc": "2.0", "id": 5, "method": "resources/list"})).unwrap();
        assert_eq!(r["error"]["code"], -32601);
    }

    /// ICA-101: a key module (the simulated cluster, given the smart-key kind for this test) is not asked by
    /// `vehicle_modules`, so nothing from it reaches an assistant; the other modules are read as before.
    #[test]
    fn vehicle_modules_never_asks_a_key_module() {
        let mut all = vehicles::builtin();
        let mut elm = Elm::connect(Box::new(icarus_obd::sim::SimCar::new())).unwrap();
        let open = icarus_obd::fence::Fence::default();
        let text = vehicle_modules_on(&mut elm, &all, &open).unwrap();
        assert!(text.contains("7C0 instrument cluster"), "{text}");
        assert!(!text.contains("not asked"), "{text}");
        // ICA-207: the engine and transmission at 700/701 list every code they can set, none failed: clean, none listed
        for clean in [
            "700 engine (UDS): no trouble codes (6 it can set, none failed).",
            "701 transmission (UDS): no trouble codes (4 it can set, none failed).",
        ] {
            assert!(text.contains(clean), "{clean:?} in {text}");
        }
        assert!(
            !text.contains("P0100") && !text.contains("not tested"),
            "{text}"
        );
        assert!(
            text.contains("P0171"),
            "a failed code is still listed: {text}"
        );
        let toyota = all.iter_mut().find(|p| p.id == "toyota").unwrap();
        toyota
            .modules
            .iter_mut()
            .find(|m| m.tx == 0x7C0)
            .unwrap()
            .kind = "smart-key".into();
        let fence = icarus_obd::fence::Fence::of(&all);
        elm.take_sent();
        let text = vehicle_modules_on(&mut elm, &all, &fence).unwrap();
        assert!(
            text.contains(
                "7C0 instrument cluster (combination meter): not asked (7C0 (the smart-key module)"
            ),
            "{text}"
        );
        assert!(
            text.contains("7E0 engine (ECM)"),
            "the others as before: {text}"
        );
        assert!(
            !elm.take_sent().iter().any(|(_, tx, _)| *tx == 0x7C0),
            "nothing was sent to the cluster"
        );
    }

    /// Taken by each test that asks `adapter_for`: one of them holds the recording lock a moment (in this run's own
    /// home, shared by the tests side by side), which would refuse another's adapter meanwhile.
    static RECORDING_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// ICA-233's third review: an assistant's adapter. The remembered one is opened only while the device at it names
    /// itself an OBD adapter (`gate`, here the test's own); one named in the server's definition is used as named; and
    /// nothing is opened while a drive is being recorded (the recording lock held, as `icarus record`, the window's Record
    /// drive and `icarus obd live --csv` hold it), named or not.
    #[test]
    fn an_assistant_never_meets_a_recording_or_opens_a_bare_chip() {
        let _one = RECORDING_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        fn bare_chip(spec: &str) -> Result<(), String> {
            Err(format!(
                "{spec} is now CP2102 USB to UART Bridge Controller, which does not name itself an OBD adapter"
            ))
        }
        fn adapter(_: &str) -> Result<(), String> {
            Ok(())
        }
        let old_port = || Some("/dev/ttyUSB0@115200".to_string());
        let none = icarus_obd::roles::Roles::default();
        assert!(adapter_for(None, old_port, bare_chip, &none)
            .unwrap_err()
            .contains("does not name itself an OBD adapter"));
        assert_eq!(
            adapter_for(None, || Some("bt:AA:BB:CC:DD:EE:01".into()), adapter, &none).as_deref(),
            Ok("bt:AA:BB:CC:DD:EE:01")
        );
        assert_eq!(
            adapter_for(
                Some("/dev/ttyUSB0@115200".into()),
                || None,
                bare_chip,
                &none
            )
            .as_deref(),
            Ok("/dev/ttyUSB0@115200"),
            "named in the definition: as named"
        );
        assert!(adapter_for(None, || None, adapter, &none)
            .unwrap_err()
            .starts_with("no adapter"));
        let recording = icarus_obd::reclock::take().unwrap();
        assert!(
            adapter_for(Some("bt:AA:BB:CC:DD:EE:01".into()), || None, adapter, &none)
                .unwrap_err()
                .starts_with("a drive is being recorded"),
            "refused while a recording holds the lock"
        );
        drop(recording);
    }

    /// ICA-233's fourth review: an assistant never talks through a device set to listen only (the window's Settings),
    /// whether this server's definition names it or the window remembers it; another adapter is used as before.
    #[test]
    fn an_assistant_never_talks_through_a_listening_device() {
        let _one = RECORDING_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        fn adapter(_: &str) -> Result<(), String> {
            Ok(())
        }
        let mut roles = icarus_obd::roles::Roles::default();
        roles.set_listen("bt:AA:BB:CC:DD:EE:03", true);
        let named = adapter_for(
            Some("bt:AA:BB:CC:DD:EE:03#1".into()),
            || None,
            adapter,
            &roles,
        )
        .unwrap_err();
        assert!(named.contains("set to listen only"), "{named}");
        let remembered = adapter_for(
            None,
            || Some("bt:AA:BB:CC:DD:EE:03".into()),
            adapter,
            &roles,
        )
        .unwrap_err();
        assert!(remembered.contains("set to listen only"), "{remembered}");
        assert_eq!(
            adapter_for(
                None,
                || Some("bt:AA:BB:CC:DD:EE:01".into()),
                adapter,
                &roles
            )
            .as_deref(),
            Ok("bt:AA:BB:CC:DD:EE:01")
        );
    }
}
