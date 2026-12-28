//! The standard OBD-II services (SAE J1979 / ISO 15031-5), which every vehicle sold in the US since 1996 answers: live data
//! (service 01), stored, pending and permanent trouble codes (03, 07, 0A) and the vehicle's identity (09). Everything here only
//! reads; nothing changes the vehicle.
//!
//! Each value carries a short "about" so the numbers teach something while you watch them.

use crate::elm::{Answer, ObdError, Protocol};
use crate::j1979_parts::Others;
use crate::link::Link;

/// One entry per answering module: its header, what it most likely is, and what it said.
pub type PerModule<T> = Vec<(String, &'static str, T)>;

pub struct Pid {
    pub pid: u8,
    pub name: &'static str,
    pub unit: &'static str,
    pub about: &'static str,
    decode: fn(&[u8]) -> Option<f64>,
}

impl Pid {
    /// The value from the data bytes that follow the PID in the answer.
    pub fn decode(&self, b: &[u8]) -> Option<f64> {
        (self.decode)(b)
    }

    /// The data bytes that read nearest to `value`, as long as `like` (an answer of this PID's length, one or two
    /// bytes): what a simulated module answers to give that value (`SimCar::replaying`). Found by trying the bytes,
    /// so it follows `decode` whatever its formula; a byte the value does not depend on (an oxygen sensor's trim byte
    /// after its voltage) stays as `like` has it. None for a value that is not a number, or a longer answer.
    pub fn encode(&self, value: f64, like: &[u8]) -> Option<Vec<u8>> {
        if !value.is_finite() {
            return None;
        }
        let nearest = |tries: &mut dyn Iterator<Item = Vec<u8>>| {
            tries
                .filter_map(|b| self.decode(&b).map(|v| ((v - value).abs(), b)))
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .map(|(_, b)| b)
        };
        match like {
            [_] => nearest(&mut (0..=u8::MAX).map(|a| vec![a])),
            [first, second] if self.decode(&[*first, 0]) == self.decode(&[*first, 0xFF]) => {
                nearest(&mut (0..=u8::MAX).map(|a| vec![a, *second]))
            }
            [_, _] => nearest(&mut (0..=u16::MAX).map(|v| v.to_be_bytes().to_vec())),
            _ => None,
        }
    }
}

fn a(b: &[u8]) -> Option<f64> {
    b.first().map(|&v| v as f64)
}
fn ab(b: &[u8]) -> Option<f64> {
    (b.len() >= 2).then(|| (256 * b[0] as u32 + b[1] as u32) as f64)
}
fn pct(b: &[u8]) -> Option<f64> {
    a(b).map(|v| v * 100.0 / 255.0)
}
fn temp(b: &[u8]) -> Option<f64> {
    a(b).map(|v| v - 40.0)
}
fn trim(b: &[u8]) -> Option<f64> {
    a(b).map(|v| (v - 128.0) * 100.0 / 128.0)
}
fn lambda(b: &[u8]) -> Option<f64> {
    ab(b).map(|v| v * 2.0 / 65536.0)
}
fn cat_temp(b: &[u8]) -> Option<f64> {
    ab(b).map(|v| v / 10.0 - 40.0)
}
fn o2_volts(b: &[u8]) -> Option<f64> {
    a(b).map(|v| v / 200.0)
}
/// Two bytes as a signed number (two's complement), as PIDs 32 and 54 are (Wikipedia's OBD-II PID table and OBDb's
/// SAEJ1979 set agree; ICA-299).
fn signed(b: &[u8]) -> Option<f64> {
    (b.len() >= 2).then(|| i16::from_be_bytes([b[0], b[1]]) as f64)
}
fn three(b: &[u8]) -> Option<f64> {
    (b.len() >= 3).then(|| f64::from(u32::from_be_bytes([0, b[0], b[1], b[2]])))
}
fn four(b: &[u8]) -> Option<f64> {
    (b.len() >= 4).then(|| f64::from(u32::from_be_bytes([b[0], b[1], b[2], b[3]])))
}
/// The bytes from `at` on of an answer whose first byte says which of its values there are (66, 67, 68 and most from 6A
/// to 9A), when `bit` says this one is there; nothing otherwise, so a sensor that is not fitted reads as no value.
fn fitted(b: &[u8], bit: u8, at: usize) -> &[u8] {
    match b.first() {
        Some(s) if s & (1 << bit) != 0 => b.get(at..).unwrap_or(&[]),
        _ => &[],
    }
}

/// The pressure in the high-pressure rail from PID 6D's 11 bytes: which of its values there are (bit 1: this one), then the
/// rail's target, its pressure and its temperature, and the same three for the low side; pressures in steps of 10 kPa.
/// The layout is from memory of J1979, checked against my truck's own answer and the same bytes in its maker's `22 1F6D`
/// (ICA-268, A26).
fn high_rail(b: &[u8]) -> Option<f64> {
    if b.len() < 11 || b[0] & 0x02 == 0 {
        return None;
    }
    ab(&b[3..]).map(|v| v * 10.0)
}

macro_rules! pid {
    ($pid:expr, $name:expr, $unit:expr, $f:expr, $about:expr) => {
        Pid {
            pid: $pid,
            name: $name,
            unit: $unit,
            decode: $f,
            about: $about,
        }
    };
}

/// The live values Icarus knows (service 01).
pub static PIDS: &[Pid] = &[
    pid!(0x04, "Engine load", "%", pct, "How hard the engine works compared with the most air it can take in at this speed."),
    pid!(0x05, "Coolant temperature", "°C", temp, "Engine temperature. Fuel and timing tables are corrected by it; most engines run 185-220 °F (85-105 °C)."),
    pid!(0x06, "Short-term fuel trim, bank 1", "%", trim, "The ECU's correction right now from the oxygen sensor: + adds fuel (it saw lean), - takes fuel away (rich)."),
    pid!(0x07, "Long-term fuel trim, bank 1", "%", trim, "The learned correction. Beyond about ±10 % the fuel tables (or injectors, MAF, a leak) do not match the engine."),
    pid!(0x08, "Short-term fuel trim, bank 2", "%", trim, "As bank 1, for the other cylinder bank of a V or flat engine."),
    pid!(0x09, "Long-term fuel trim, bank 2", "%", trim, "As bank 1, for the other cylinder bank."),
    pid!(0x0A, "Fuel pressure (gauge)", "kPa", |b| a(b).map(|v| 3.0 * v), "Fuel pressure above the outside air."),
    pid!(0x0B, "Intake manifold pressure (MAP)", "kPa", a, "Absolute pressure after the throttle: ~30 kPa at idle, ~100 at full throttle, above 100 with boost."),
    pid!(0x0C, "Engine speed", "rpm", |b| ab(b).map(|v| v / 4.0), "Crankshaft revolutions per minute."),
    pid!(0x0D, "Vehicle speed", "km/h", a, "Road speed as the ECU sees it (from wheel or output-shaft sensors)."),
    pid!(0x0E, "Timing advance", "° before TDC", |b| a(b).map(|v| v / 2.0 - 64.0), "When cylinder 1's spark fires, in crank degrees before top dead centre. Knock pulls it back."),
    pid!(0x0F, "Intake air temperature", "°C", temp, "Air temperature at the intake: hot air is less dense, so the ECU adds less fuel and may pull timing."),
    pid!(0x10, "Mass air flow", "g/s", |b| ab(b).map(|v| v / 100.0), "Air entering the engine per second, measured by the MAF sensor. Fuel is metered from it."),
    pid!(0x11, "Throttle position", "%", pct, "How far the throttle plate is open (sensor reading, not the pedal)."),
    pid!(0x14, "O2 sensor bank 1 sensor 1", "V", o2_volts, "Narrow-band oxygen sensor before the catalyst: ~0.1 V lean, ~0.9 V rich, switching across 0.45 V in closed loop."),
    pid!(0x15, "O2 sensor bank 1 sensor 2", "V", o2_volts, "Oxygen sensor after the catalyst: a steady signal means the catalyst stores oxygen (is working)."),
    pid!(0x16, "O2 sensor bank 1 sensor 3", "V", o2_volts, "A third narrow-band sensor on bank 1 (some engines have one after a second catalyst)."),
    pid!(0x17, "O2 sensor bank 1 sensor 4", "V", o2_volts, "A fourth narrow-band sensor on bank 1."),
    pid!(0x18, "O2 sensor bank 2 sensor 1", "V", o2_volts, "Before the catalyst on bank 2."),
    pid!(0x19, "O2 sensor bank 2 sensor 2", "V", o2_volts, "After the catalyst on bank 2."),
    pid!(0x1A, "O2 sensor bank 2 sensor 3", "V", o2_volts, "As bank 1 sensor 3, on bank 2."),
    pid!(0x1B, "O2 sensor bank 2 sensor 4", "V", o2_volts, "As bank 1 sensor 4, on bank 2."),
    pid!(0x1F, "Run time since start", "s", ab, "Seconds since the engine started, by the engine computer's own clock: it can run a percent or two off."),
    pid!(0x21, "Distance with the check-engine light on", "km", ab, "How far the vehicle went while the MIL was lit."),
    pid!(0x22, "Fuel rail pressure (relative to the manifold)", "kPa", |b| ab(b).map(|v| v * 0.079), "Fuel pressure above the intake manifold's, on port-injected engines that report it this way."),
    pid!(0x23, "Fuel rail pressure", "kPa", |b| ab(b).map(|v| v * 10.0), "Direct-injection or diesel rail pressure."),
    pid!(0x24, "Wide-band lambda, bank 1 sensor 1", "λ", lambda, "Air/fuel ratio as lambda: 1.00 is chemically correct (14.7:1 on petrol), below 1 rich, above 1 lean."),
    pid!(0x25, "Wide-band lambda, bank 1 sensor 2", "λ", lambda, "A wide-band sensor after the catalyst on bank 1."),
    pid!(0x26, "Wide-band lambda, bank 1 sensor 3", "λ", lambda, "A third wide-band sensor on bank 1."),
    pid!(0x27, "Wide-band lambda, bank 1 sensor 4", "λ", lambda, "A fourth wide-band sensor on bank 1."),
    pid!(0x28, "Wide-band lambda, bank 2 sensor 1", "λ", lambda, "As bank 1 (oxygen sensor 5: the first sensor of bank 2 on a two-bank engine)."),
    pid!(0x29, "Wide-band lambda, bank 2 sensor 2", "λ", lambda, "A wide-band sensor after the catalyst on bank 2."),
    pid!(0x2A, "Wide-band lambda, bank 2 sensor 3", "λ", lambda, "A third wide-band sensor on bank 2."),
    pid!(0x2B, "Wide-band lambda, bank 2 sensor 4", "λ", lambda, "A fourth wide-band sensor on bank 2."),
    pid!(0x2C, "Commanded EGR", "%", pct, "How far the ECU opens the exhaust gas recirculation valve (cooler combustion, less NOx)."),
    pid!(0x2D, "EGR error", "%", trim, "How far the EGR valve's actual opening is from the commanded one: + more open than asked, - less."),
    pid!(0x2E, "Commanded evaporative purge", "%", pct, "How much fuel vapour from the charcoal canister the ECU lets into the intake."),
    pid!(0x2F, "Fuel level", "%", pct, "Fuel tank level."),
    pid!(0x30, "Warm-ups since codes cleared", "", a, "Engine warm-up cycles since trouble codes were last cleared (monitors need several to finish)."),
    pid!(0x31, "Distance since codes cleared", "km", ab, "Distance since trouble codes were last cleared."),
    pid!(0x32, "Evaporative system vapour pressure", "Pa", |b| (b.len() >= 2).then(|| i16::from_be_bytes([b[0], b[1]]) as f64 / 4.0), "Pressure in the fuel tank and its vapour lines, against the outside air: the leak tests read it."),
    pid!(0x33, "Barometric pressure", "kPa", a, "Outside air pressure: ~101 kPa at sea level, less at altitude (less air, less power)."),
    pid!(0x34, "Wide-band lambda (current), bank 1 sensor 1", "λ", lambda, "Air/fuel ratio from a current-type wide-band sensor."),
    pid!(0x35, "Wide-band lambda (current), bank 1 sensor 2", "λ", lambda, "A current-type wide-band sensor after the catalyst on bank 1."),
    pid!(0x36, "Wide-band lambda (current), bank 1 sensor 3", "λ", lambda, "A third current-type sensor on bank 1."),
    pid!(0x37, "Wide-band lambda (current), bank 1 sensor 4", "λ", lambda, "A fourth current-type sensor on bank 1."),
    pid!(0x38, "Wide-band lambda (current), bank 2 sensor 1", "λ", lambda, "As bank 1 (oxygen sensor 5: the first sensor of bank 2 on a two-bank engine)."),
    pid!(0x39, "Wide-band lambda (current), bank 2 sensor 2", "λ", lambda, "A current-type wide-band sensor after the catalyst on bank 2."),
    pid!(0x3A, "Wide-band lambda (current), bank 2 sensor 3", "λ", lambda, "A third current-type sensor on bank 2."),
    pid!(0x3B, "Wide-band lambda (current), bank 2 sensor 4", "λ", lambda, "A fourth current-type sensor on bank 2."),
    pid!(0x3C, "Catalyst temperature, bank 1 sensor 1", "°C", cat_temp, "Catalytic converter temperature, worked out by many engine computers rather than measured (then it is old until the engine has run). Too rich or misfiring makes it climb; above ~1650 °F (900 °C) it is being damaged."),
    pid!(0x3D, "Catalyst temperature, bank 2 sensor 1", "°C", cat_temp, "As bank 1."),
    pid!(0x3E, "Catalyst temperature, bank 1 sensor 2", "°C", cat_temp, "Further down the catalyst."),
    pid!(0x3F, "Catalyst temperature, bank 2 sensor 2", "°C", cat_temp, "Further down the catalyst."),
    pid!(0x42, "Control module voltage", "V", |b| ab(b).map(|v| v / 1000.0), "The supply voltage the ECU sees: ~12.6 V engine off, 13.5-14.5 V running."),
    pid!(0x43, "Absolute load", "%", |b| ab(b).map(|v| v * 100.0 / 255.0), "Air per intake stroke compared with a full cylinder at standard conditions; above 100 % with boost."),
    pid!(0x44, "Commanded lambda", "λ", lambda, "The air/fuel ratio the ECU is aiming for: 1.00 cruising, below 1 (richer) at full load to cool the engine."),
    pid!(0x45, "Relative throttle position", "%", pct, "Throttle opening relative to its learned closed position."),
    pid!(0x46, "Ambient air temperature", "°C", temp, "Outside air temperature."),
    pid!(0x47, "Absolute throttle position B", "%", pct, "The throttle's second position sensor (drive-by-wire throttles have two that must agree)."),
    pid!(0x48, "Absolute throttle position C", "%", pct, "A third throttle position sensor, where fitted."),
    pid!(0x49, "Accelerator pedal position D", "%", pct, "The driver's pedal (drive-by-wire): the request, which the ECU turns into a throttle opening."),
    pid!(0x4A, "Accelerator pedal position E", "%", pct, "The pedal's second sensor: it must track D, or the ECU limits power."),
    pid!(0x4B, "Accelerator pedal position F", "%", pct, "A third pedal sensor, where fitted."),
    pid!(0x4C, "Commanded throttle", "%", pct, "The throttle opening the ECU asks for."),
    pid!(0x4D, "Time with the check-engine light on", "min", ab, "Minutes the engine ran with the MIL lit."),
    pid!(0x4E, "Time since codes cleared", "min", ab, "Engine minutes since trouble codes were last cleared."),
    pid!(0x52, "Ethanol content", "%", pct, "Flex-fuel sensor reading: more ethanol needs more fuel and allows more timing."),
    pid!(0x53, "Evaporative system vapour pressure (absolute)", "kPa", |b| ab(b).map(|v| v / 200.0), "Fuel tank vapour pressure as an absolute pressure."),
    pid!(0x54, "Evaporative system vapour pressure (wide range)", "Pa", signed, "Fuel tank vapour pressure against the outside air, over a wider range than PID 32."),
    pid!(0x55, "Short-term secondary O2 trim, bank 1", "%", trim, "The correction from the sensor after the catalyst, right now."),
    pid!(0x56, "Long-term secondary O2 trim, bank 1", "%", trim, "The learned correction from the sensor after the catalyst."),
    pid!(0x57, "Short-term secondary O2 trim, bank 2", "%", trim, "As bank 1, on bank 2."),
    pid!(0x58, "Long-term secondary O2 trim, bank 2", "%", trim, "As bank 1, on bank 2."),
    pid!(0x59, "Fuel rail pressure (absolute)", "kPa", |b| ab(b).map(|v| v * 10.0), "Rail pressure as an absolute pressure (direct injection)."),
    pid!(0x5A, "Relative accelerator pedal position", "%", pct, "The pedal relative to its learned rest position."),
    pid!(0x5B, "Hybrid battery remaining life", "%", pct, "The high-voltage battery's state of charge, as the hybrid system reports it."),
    pid!(0x5C, "Engine oil temperature", "°C", temp, "Oil temperature: it lags coolant on warm-up and runs hotter under hard use."),
    pid!(0x5D, "Fuel injection timing", "°", |b| ab(b).map(|v| v / 128.0 - 210.0), "When fuel is injected, in crank degrees."),
    pid!(0x5E, "Engine fuel rate", "L/h", |b| ab(b).map(|v| v / 20.0), "Fuel used per hour, from the injector commands."),
    pid!(0x61, "Driver's demand torque", "%", |b| a(b).map(|v| v - 125.0), "Torque requested by the pedal, as a share of the engine's reference torque."),
    pid!(0x62, "Actual engine torque", "%", |b| a(b).map(|v| v - 125.0), "Torque the ECU calculates the engine makes."),
    pid!(0x63, "Engine reference torque", "Nm", ab, "The torque that the two percentages above are shares of."),
    pid!(0x64, "Engine torque at idle", "%", |b| a(b).map(|v| v - 125.0), "The most torque the engine makes at idle, as a share of the reference torque (the answer also holds four more points of its curve)."),
    pid!(0x66, "Mass air flow, sensor A", "g/s", |b| ab(fitted(b, 0, 1)).map(|v| v / 32.0), "Air flow from the first MAF sensor, on engines that report it this way (a first byte says which sensors there are)."),
    pid!(0x67, "Coolant temperature, sensor 1", "°C", |b| temp(fitted(b, 0, 1)), "The first of two coolant temperature sensors."),
    pid!(0x68, "Intake air temperature, bank 1 sensor 1", "°C", |b| temp(fitted(b, 0, 1)), "The first of up to six intake air sensors, on engines that report them this way (often one before and one after the turbo's cooler)."),
    pid!(0x69, "Commanded EGR A (diesel)", "%", |b| crate::egr::parse_69(b).iter().find(|v| v.name == "EGR valve A").and_then(|v| v.commanded), "How far the ECU opens EGR valve A. The answer also holds the actual opening and the error of valves A and B: icarus obd egr and the EGR card read them all."),
    pid!(0x6A, "Intake air flow valve A position (diesel)", "%", |b| pct(fitted(b, 1, 2)), "How far a diesel's intake air valve is open."),
    pid!(0x6B, "EGR temperature, bank 1 sensor 1", "°C", |b| crate::egr::parse_6b(b).first().filter(|t| t.0 == "bank 1 sensor 1").map(|t| t.1), "EGR gas temperature (the sensor may sit before or after the cooler): before the cooler it should rise well above coolant when the valve is open."),
    pid!(0x6C, "Throttle A position, relative", "%", |b| pct(fitted(b, 1, 2)), "How far throttle A is open, against its learned rest position, on engines that report it this way."),
    pid!(0x6D, "Fuel rail pressure, high side", "kPa", high_rail, "Pressure in the rail that feeds the direct injectors, on engines that report it this way (the answer also holds its target and the low-pressure side)."),
    pid!(0x6F, "Turbo A inlet pressure", "kPa", |b| a(fitted(b, 0, 1)), "Pressure of the air going into the compressor. Engines may give it above a vacuum, as the manifold pressure is: with the engine off it then reads about the outside air."),
    pid!(0x70, "Boost pressure A", "kPa", |b| ab(fitted(b, 1, 3)).map(|v| v / 32.0), "Pressure the turbo or supercharger makes, by its own sensor (the answer also holds the target). Engines may give it above a vacuum, as the manifold pressure is: with the engine off it then reads about the outside air."),
    pid!(0x71, "Turbo A vane position", "%", |b| pct(fitted(b, 1, 2)), "Where the vanes of a variable turbo are: 0 % lets the exhaust past them."),
    pid!(0x72, "Wastegate A position", "%", |b| pct(fitted(b, 1, 2)), "How far the wastegate is open: open, it lets exhaust past the turbo and limits boost."),
    pid!(0x73, "Exhaust pressure, bank 1", "kPa", |b| ab(fitted(b, 0, 1)).map(|v| v / 100.0), "Pressure in the exhaust at bank 1's sensor: high under load can mean a blocked exhaust."),
    pid!(0x74, "Turbo A speed", "rpm", |b| ab(fitted(b, 0, 1)).map(|v| v * 10.0), "How fast the turbo's shaft turns."),
    pid!(0x75, "Turbo A exhaust temperature, going in", "°C", |b| cat_temp(fitted(b, 2, 3)), "Exhaust temperature before the turbo's turbine: watch it under load (the answer also holds the air's temperatures)."),
    pid!(0x77, "Charge air temperature, bank 1 sensor 1", "°C", |b| temp(fitted(b, 0, 1)), "The boosted air's temperature at its cooler: cooler air is denser."),
    pid!(0x78, "Exhaust gas temperature, bank 1 sensor 1", "°C", |b| cat_temp(fitted(b, 0, 1)), "Exhaust temperature at bank 1's first sensor (turbo and diesel engines): watch it under load."),
    pid!(0x79, "Exhaust gas temperature, bank 2 sensor 1", "°C", |b| cat_temp(fitted(b, 0, 1)), "As bank 1."),
    pid!(0x7A, "Particulate filter pressure drop, bank 1", "kPa", |b| signed(fitted(b, 0, 1)).map(|v| v / 100.0), "Pressure lost across a diesel's soot filter: it rises as the filter fills."),
    pid!(0x7B, "Particulate filter pressure drop, bank 2", "kPa", |b| signed(fitted(b, 0, 1)).map(|v| v / 100.0), "As bank 1."),
    pid!(0x7C, "Particulate filter temperature going in, bank 1", "°C", |b| cat_temp(fitted(b, 0, 1)), "Exhaust temperature before a diesel's soot filter: high while the filter burns itself clean."),
    pid!(0x7F, "Engine running time, total", "h", |b| four(fitted(b, 0, 1)).map(|v| v / 3600.0), "How long the engine has run in its life (the answer also holds the time spent idling)."),
    pid!(0x83, "NOx, bank 1 sensor 1", "ppm", |b| ab(fitted(b, 0, 1)), "Nitrogen oxides in the exhaust at the first sensor, usually the one before a diesel's catalyst."),
    pid!(0x84, "Manifold surface temperature", "°C", temp, "The intake manifold's surface temperature."),
    pid!(0x85, "Exhaust fluid (DEF) use, average", "L/h", |b| ab(fitted(b, 0, 1)).map(|v| v / 200.0), "How much exhaust fluid a diesel uses (the answer also holds how much it asked for, and the tank's level)."),
    pid!(0x86, "Soot in the exhaust, bank 1 sensor 1", "mg/m³", |b| ab(fitted(b, 0, 1)).map(|v| v / 80.0), "What the soot sensor after a diesel's filter measures: a working filter lets next to none past."),
    pid!(0x87, "Intake manifold pressure A (wide range)", "kPa", |b| ab(fitted(b, 0, 1)).map(|v| v / 32.0), "Absolute manifold pressure, over a wider range than PID 0B: for engines with more boost than that one can show."),
    pid!(0x8B, "Particulate filter, how near to cleaning itself", "%", |b| pct(fitted(b, 4, 2)), "At 100 % a diesel's soot filter burns itself clean (the answer also says whether it does so now, and how often it did)."),
    pid!(0x8C, "Exhaust oxygen, bank 1 sensor 1 (diesel)", "%", |b| ab(fitted(b, 0, 1)).map(|v| v * 100.0 / 65535.0), "Oxygen left in the exhaust at the first wide-range sensor (the answer also holds its lambda)."),
    pid!(0x8E, "Engine friction torque", "%", |b| a(b).map(|v| v - 125.0), "Torque lost to friction, as a share of the reference torque."),
    pid!(0x98, "Exhaust gas temperature, bank 1 sensor 5", "°C", |b| cat_temp(fitted(b, 0, 1)), "The fifth of up to eight exhaust temperature sensors on bank 1."),
    pid!(0x99, "Exhaust gas temperature, bank 2 sensor 5", "°C", |b| cat_temp(fitted(b, 0, 1)), "As bank 1."),
    pid!(0x9A, "Hybrid or electric battery voltage", "V", |b| ab(fitted(b, 1, 2)).map(|v| v / 64.0), "The high-voltage battery's voltage, by the car itself. Never measure it by hand."),
    pid!(0x9B, "Exhaust fluid (DEF) tank level", "%", |b| pct(fitted(b, 3, 3)), "How full a diesel's exhaust fluid tank is (the answer also holds the fluid's strength and temperature)."),
    pid!(0x9D, "Engine fuel rate (mass)", "g/s", |b| ab(b).map(|v| v / 50.0), "Fuel used by the engine per second, by mass."),
    pid!(0x9E, "Exhaust flow", "kg/h", |b| ab(b).map(|v| v / 5.0), "How much exhaust leaves the engine, by mass."),
    pid!(0xA2, "Cylinder fuel rate", "mg/stroke", |b| ab(b).map(|v| v / 32.0), "Fuel injected per cylinder per stroke."),
    pid!(0xA4, "Transmission gear ratio in use", ":1", |b| ab(fitted(b, 1, 2)).map(|v| v / 1000.0), "The transmission's input speed over its output speed now."),
    pid!(0xA5, "Exhaust fluid (DEF) dosing asked for", "%", |b| a(fitted(b, 0, 1)).map(|v| v / 2.0), "How hard the ECU asks a diesel's exhaust fluid injector to work."),
    pid!(0xA6, "Odometer", "km", |b| (b.len() >= 4).then(|| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as f64 / 10.0), "Total distance as the engine computer reports it (newer vehicles only); read, never changed."),
    pid!(0xB2, "Hybrid or electric battery health", "%", pct, "How much of its first capacity the high-voltage battery still has, as the car works it out."),
    pid!(0xB3, "Hybrid battery charge rate", "kW", |b| ab(b.get(1..)?).map(|v| v / 20.0), "The power going into the high-voltage battery now."),
    pid!(0xB4, "Hybrid battery temperature", "°C", |b| temp(b.get(1..)?), "The high-voltage battery's temperature."),
    pid!(0xB5, "Hybrid battery current (wide range)", "A", |b| ab(b.get(1..)?).map(|v| v / 20.0 - 1600.0), "Current into or out of the high-voltage battery."),
    pid!(0xB6, "Hybrid battery voltage (wide range)", "V", |b| ab(b.get(1..)?).map(|v| v / 20.0), "The high-voltage battery's voltage, by the car itself. Never measure it by hand."),
    pid!(0xB7, "Hybrid battery cell temperature, hottest", "°C", |b| temp(fitted(b, 1, 2)), "The warmest cell: far above the coldest one can mean a blocked cooling fan or a weak cell."),
    pid!(0xB9, "Hybrid battery cell voltage, lowest", "V", |b| ab(b).map(|v| v / 1000.0), "The weakest cell: far below the highest one means the cells are out of balance or one is failing."),
    pid!(0xBA, "Hybrid battery rated power available", "%", pct, "The share of its rated power the high-voltage battery can give for long (the answer also holds its current limits)."),
    pid!(0xBE, "Hybrid battery health", "%", |b| a(b.get(1..)?).map(|v| v * 0.4), "The high-voltage battery's state of health: 100 % when new, less as it wears."),
    pid!(0xC2, "Hybrid battery capacity", "kWh", |b| three(b.get(1..)?).map(|v| v / 1000.0), "The energy the high-voltage battery holds from full to empty: it falls as the battery wears."),
    pid!(0xC3, "Fuel level, tank A", "%", |b| pct(fitted(b, 0, 1)), "The first of two fuel level sensors, on vehicles with two tanks or a two-sided one."),
    pid!(0xCB, "Exhaust pressure, bank 1 sensor 2", "kPa", |b| ab(fitted(b, 0, 1)).map(|v| v / 100.0), "Pressure in the exhaust at bank 1's second sensor."),
    pid!(0xCC, "Electric motor A speed", "rpm", |b| signed(fitted(b, 0, 1)), "How fast the first drive motor turns; below zero is backward."),
    pid!(0xCD, "Electric motor A torque", "Nm", |b| signed(fitted(b, 0, 1)), "What the first drive motor pushes with; below zero it slows the car and charges the battery."),
    pid!(0xCF, "Catalyst temperature A (wide range)", "°C", |b| cat_temp(fitted(b, 0, 1)), "The first of up to four catalyst temperature sensors, on vehicles that report them this way."),
    pid!(0xD1, "Hybrid battery charging power", "kW", |b| ab(b.get(2..)?).map(|v| v / 20.0), "The power it charges with now (the answer also holds the most it would take)."),
    pid!(0xD9, "Hybrid battery usable energy", "kWh", |b| four(b).map(|v| v / 1000.0), "The energy the high-voltage battery can give, as the vehicle works it out."),
];

pub fn pid(n: u8) -> Option<&'static Pid> {
    PIDS.iter().find(|p| p.pid == n)
}

/// One value from one module.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub from: String,
    pub module: &'static str,
    pub value: f64,
}

/// Every module's answer to a live value.
pub fn read(elm: &mut dyn Link, n: u8) -> Result<Vec<Reading>, ObdError> {
    read_with(elm, n, &mut Vec::new())
}

/// `read`, the other values in each answer added to `others` (ICA-300).
fn read_with(
    elm: &mut dyn Link,
    n: u8,
    others: &mut Vec<Others>,
) -> Result<Vec<Reading>, ObdError> {
    let p =
        pid(n).ok_or_else(|| ObdError::Garbled(format!("Icarus does not know PID {n:02X} yet")))?;
    let answers = elm.request_counted(&[0x01, n], frames_for(&[n]))?;
    Ok(answers
        .iter()
        .filter(|a| a.data.len() > 2 && a.data[0] == 0x41 && a.data[1] == n)
        .filter_map(|a| {
            others.extend(Others::of(n, &a.from, &a.data[2..]));
            p.decode(&a.data[2..]).map(|value| Reading {
                from: a.from.clone(),
                module: a.module(),
                value,
            })
        })
        .collect())
}

/// Every module's whole answer to the live value `n`, bytes as they came (`41 n ...`, or a refusal), whether Icarus has a
/// formula for it or not. None when no module answered.
pub fn raw(elm: &mut dyn Link, n: u8) -> Result<Vec<Answer>, ObdError> {
    match elm.request(&[0x01, n]) {
        Err(ObdError::NoData) => Ok(vec![]),
        r => r,
    }
}

/// Data bytes after the PID in a service 01 answer (SAE J1979), for every PID Icarus decodes and the bit maps; None for
/// the rest. Several values in one answer are split by these lengths.
pub fn data_len(pid: u8) -> Option<usize> {
    Some(match pid {
        0x00 | 0x20 | 0x40 | 0x60 | 0x80 | 0xA0 | 0xC0 | 0x01 | 0x41 => 4,
        0x02 | 0x03 => 2,
        0x04..=0x0B
        | 0x0D..=0x0F
        | 0x11..=0x13
        | 0x1C..=0x1E
        | 0x2C..=0x30
        | 0x33
        | 0x45..=0x4C
        | 0x51
        | 0x52
        | 0x5A..=0x5C
        | 0x5F
        | 0x61
        | 0x62
        | 0x84
        | 0x8E => 1,
        0x0C
        | 0x10
        | 0x14..=0x1B
        | 0x1F
        | 0x21..=0x23
        | 0x31
        | 0x32
        | 0x3C..=0x3F
        | 0x42..=0x44
        | 0x4D
        | 0x4E
        | 0x53..=0x59
        | 0x5D
        | 0x5E
        | 0x63
        | 0x65
        | 0x9E
        | 0xA2 => 2,
        0x67 | 0x6F => 3,
        0x24..=0x2B | 0x34..=0x3B | 0x4F | 0x50 | 0x9D | 0xA6 => 4,
        0x64 | 0x66 | 0x6A | 0x6C | 0x72..=0x74 | 0x77 => 5,
        0x71 => 6,
        0x75 | 0x7A => 7,
        0x78 | 0x79 | 0x7C => 9,
        0x70 => 10,
        0x6D => 11,
        _ => return None,
    })
}

/// How many CAN frames one module's answer to a service 01 request for `pids` takes when it has every one of them
/// (ICA-118, `Link::request_counted`): `41`, then each PID and its data; up to 7 bytes fit one frame, a longer answer is
/// a first frame of 6 and frames of 7 after it (ISO 15765-2). 0 when a PID's length is not known: no count then.
pub fn frames_for(pids: &[u8]) -> usize {
    let Some(bytes) = pids
        .iter()
        .try_fold(1usize, |n, p| Some(n + 1 + data_len(*p)?))
    else {
        return 0;
    };
    if pids.is_empty() {
        0
    } else if bytes <= 7 {
        1
    } else {
        1 + (bytes - 6).div_ceil(7)
    }
}

/// One module's answer to a service 01 request for several PIDs (`41 <pid> <data> <pid> <data>...`), split by the PIDs'
/// lengths; None when it does not split exactly (an unknown PID, or bytes left over or missing).
fn split_answer(d: &[u8]) -> Option<Vec<(u8, &[u8])>> {
    if d.first() != Some(&0x41) {
        return None;
    }
    let (mut i, mut out) = (1, Vec::new());
    while i < d.len() {
        let p = d[i];
        let n = data_len(p)?;
        out.push((p, d.get(i + 1..i + 1 + n)?));
        i += 1 + n;
    }
    (!out.is_empty()).then_some(out)
}

/// The most PIDs one service 01 request may carry (SAE J1979, CAN).
pub const PIDS_PER_REQUEST: usize = 6;

/// Several live values at once: on CAN, up to six PIDs in one service 01 request, each module's answer split by the
/// PIDs' lengths (one wait for the modules' answers instead of six); on older protocols, which allow one PID a request,
/// one at a time. An answer that does not split exactly is not read, and a group a module refuses is asked again one PID
/// at a time. Returns each PID asked (that Icarus knows) with its readings, in the order asked.
pub fn read_many(elm: &mut dyn Link, pids: &[u8]) -> Result<Vec<(u8, Vec<Reading>)>, ObdError> {
    read_many_with(elm, pids, &mut Vec::new())
}

/// `read_many`, the other values in the same answers added to `others` (ICA-300): nothing more is asked. They come even
/// when the main value is not there (only the second sensor fitted).
pub fn read_many_with(
    elm: &mut dyn Link,
    pids: &[u8],
    others: &mut Vec<Others>,
) -> Result<Vec<(u8, Vec<Reading>)>, ObdError> {
    let known: Vec<u8> = pids.iter().copied().filter(|p| pid(*p).is_some()).collect();
    // a PID whose length is not known (69 and 6B: their layouts are unchecked against a real vehicle) would mis-split a
    // group: it is asked alone, after the others
    let (batchable, alone): (Vec<u8>, Vec<u8>) =
        known.iter().partition(|p| data_len(**p).is_some());
    let mut out: Vec<(u8, Vec<Reading>)> = known.iter().map(|p| (*p, Vec::new())).collect();
    fn one(
        elm: &mut dyn Link,
        p: u8,
        out: &mut [(u8, Vec<Reading>)],
        others: &mut Vec<Others>,
    ) -> Result<(), ObdError> {
        // asked again after a refused group: what the group gave for it is replaced, not doubled
        others.retain(|o| o.pid != p);
        match read_with(elm, p, others) {
            Ok(r) => {
                if let Some(slot) = out.iter_mut().find(|o| o.0 == p) {
                    slot.1 = r;
                }
                Ok(())
            }
            Err(ObdError::NoData) => Ok(()),
            Err(e) => Err(e),
        }
    }
    let can = matches!(
        elm.protocol(),
        Protocol::Can11At500 | Protocol::Can29At500 | Protocol::Can11At250 | Protocol::Can29At250
    );
    if !can {
        for &p in &known {
            one(elm, p, &mut out, others)?;
        }
        return Ok(out);
    }
    for &p in &alone {
        one(elm, p, &mut out, others)?;
    }
    for group in batchable.chunks(PIDS_PER_REQUEST) {
        if group.len() == 1 {
            one(elm, group[0], &mut out, others)?;
            continue;
        }
        let answers = match elm.request_counted(&[&[0x01][..], group].concat(), frames_for(group)) {
            Ok(a) => a,
            Err(ObdError::NoData) => continue,
            Err(e) => return Err(e),
        };
        let mut refused = false;
        for a in &answers {
            if a.refusal().is_some() {
                refused = true;
                continue;
            }
            let Some(parts) = split_answer(&a.data) else {
                continue;
            };
            for (p, bytes) in parts {
                let (Some(def), Some(slot)) = (pid(p), out.iter_mut().find(|o| o.0 == p)) else {
                    continue;
                };
                others.extend(Others::of(p, &a.from, bytes));
                if let Some(value) = def.decode(bytes) {
                    slot.1.push(Reading {
                        from: a.from.clone(),
                        module: a.module(),
                        value,
                    });
                }
            }
        }
        if refused {
            for &p in group {
                one(elm, p, &mut out, others)?;
            }
        }
    }
    Ok(out)
}

/// The service 01 PIDs each module offers (from the PID 00/20/40... bit maps).
pub fn supported(elm: &mut dyn Link) -> Result<PerModule<Vec<u8>>, ObdError> {
    let mut out: PerModule<Vec<u8>> = Vec::new();
    let mut base = 0u8;
    loop {
        let answers = match elm.request(&[0x01, base]) {
            Ok(a) => a,
            Err(ObdError::NoData) if base > 0 => break,
            Err(e) => return Err(e),
        };
        let mut more = false;
        for a in answers
            .iter()
            .filter(|a| a.data.len() >= 6 && a.data[0] == 0x41 && a.data[1] == base)
        {
            let pids = bitmap(base, &a.data[2..6]);
            more |= pids.contains(&base.wrapping_add(0x20));
            match out.iter_mut().find(|o| o.0 == a.from) {
                Some(o) => o.2.extend(pids),
                None => out.push((a.from.clone(), a.module(), pids)),
            }
        }
        if !more || base >= 0xE0 {
            break;
        }
        base += 0x20;
    }
    Ok(out)
}

/// The PIDs a 4-byte bit map after PID `base` says are offered (the top bit of the first byte is base+1).
pub fn bitmap(base: u8, b: &[u8]) -> Vec<u8> {
    let mut v = Vec::new();
    for (i, byte) in b.iter().take(4).enumerate() {
        for bit in 0..8 {
            if byte & (0x80 >> bit) != 0 {
                v.push(base.wrapping_add((i * 8 + bit + 1) as u8));
            }
        }
    }
    v
}

/// The service 09 info types each module offers (ICA-125): info type 00, a bit map of info types 01 to 20 numbered as
/// service 01's PID maps are (`bitmap`). Asked of every module at once, as Icarus asks all of service 09. Only 00 is
/// asked: a module whose map lists 20 (a further map) has that said, not followed.
pub fn info_types(elm: &mut dyn Link) -> Result<PerModule<Vec<u8>>, ObdError> {
    match elm.request(&[0x09, 0x00]) {
        Ok(a) => Ok(parse_info_types(&a)),
        Err(ObdError::NoData) => Ok(vec![]),
        Err(e) => Err(e),
    }
}

/// The info types in service 09 answers to info type 00: `49 00` and four bytes of bit map. On the buses before CAN a
/// service 09 answer carries a message number in front of its data (`text_items` reads the VIN that way), so an answer
/// of five bytes is taken as that number and the map. That older form is from memory of SAE J1979, not from its text,
/// and has been tried on no vehicle; an answer of any other length is left out.
pub fn parse_info_types(answers: &[Answer]) -> PerModule<Vec<u8>> {
    answers
        .iter()
        .filter(|a| a.data.len() >= 2 && a.data[..2] == [0x49, 0x00])
        .filter_map(|a| {
            let map = match a.data.len() {
                6 => &a.data[2..],
                7 => &a.data[3..],
                _ => return None,
            };
            Some((a.from.clone(), a.module(), bitmap(0x00, map)))
        })
        .collect()
}

/// What a service 09 info type holds, for the ones Icarus reads (02, 04, 06, 08, 0A, 0B) and the message counts the
/// buses before CAN have beside them (the odd numbers under 0A). The numbers are SAE J1979's as I know them, from
/// memory and not from the standard's text; any other info type is shown by its number.
pub fn info_type_name(n: u8) -> Option<&'static str> {
    Some(match n {
        0x01 => "message count for the VIN",
        0x02 => "VIN",
        0x03 => "message count for the calibration IDs",
        0x04 => "calibration IDs",
        0x05 => "message count for the CVNs",
        0x06 => "calibration verification numbers (CVN)",
        0x07 => "message count for the in-use counters",
        0x08 => "in-use performance counters",
        0x09 => "message count for the module name",
        0x0A => "module name",
        0x0B => "in-use performance counters (diesel)",
        0x20 => "a further map of info types (not asked)",
        _ => return None,
    })
}

/// A trouble code from its two bytes: P (powertrain), C (chassis), B (body), U (network), then four hex digits. P0xxx codes are
/// the same on every vehicle; P1xxx are the maker's own.
pub fn dtc(a: u8, b: u8) -> String {
    let letter = ['P', 'C', 'B', 'U'][(a >> 6) as usize];
    format!("{letter}{}{:X}{:02X}", (a >> 4) & 3, a & 0x0F, b)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DtcKind {
    /// Service 03: confirmed codes (the ones that light the MIL).
    Stored,
    /// Service 07: seen once this drive cycle, not yet confirmed.
    Pending,
    /// Service 0A: kept until the monitor itself passes again; clearing codes does not remove them.
    Permanent,
}

impl DtcKind {
    fn service(self) -> u8 {
        match self {
            DtcKind::Stored => 0x03,
            DtcKind::Pending => 0x07,
            DtcKind::Permanent => 0x0A,
        }
    }
}

/// Trouble codes per module.
pub fn dtcs(elm: &mut dyn Link, kind: DtcKind) -> Result<PerModule<Vec<String>>, ObdError> {
    let sid = kind.service();
    let answers = match elm.request(&[sid]) {
        Ok(a) => a,
        Err(ObdError::NoData) => return Ok(vec![]),
        Err(e) => return Err(e),
    };
    Ok(parse_dtcs(&answers, sid, elm.protocol().is_can()))
}

pub fn parse_dtcs(answers: &[Answer], sid: u8, can: bool) -> PerModule<Vec<String>> {
    let mut out: PerModule<Vec<String>> = Vec::new();
    for a in answers
        .iter()
        .filter(|a| a.data.first() == Some(&(sid + 0x40)))
    {
        // on CAN a count byte comes first; on older buses every answer holds three codes, padded with 00 00
        let body = if can {
            a.data.get(2..).unwrap_or(&[])
        } else {
            &a.data[1..]
        };
        let codes: Vec<String> = body
            .as_chunks::<2>()
            .0
            .iter()
            .filter(|c| **c != [0, 0])
            .map(|c| dtc(c[0], c[1]))
            .collect();
        match out.iter_mut().find(|o| o.0 == a.from) {
            Some(o) => o.2.extend(codes),
            None => out.push((a.from.clone(), a.module(), codes)),
        }
    }
    out
}

/// A freeze frame (service 02): the values the engine module saved at the moment a code set the check-engine light, and
/// the code that caused it. The best clue to an intermittent fault: speed, load, temperature and fuel trims at that moment.
#[derive(Clone, Debug, PartialEq)]
pub struct FreezeFrame {
    pub from: String,
    pub module: &'static str,
    pub code: Option<String>,
    /// (PID, value) for the values Icarus can read.
    pub values: Vec<(u8, f64)>,
}

/// The freeze frame (frame 0) of each module that has one.
pub fn freeze_frame(elm: &mut dyn Link) -> Result<Vec<FreezeFrame>, ObdError> {
    let mut out: Vec<FreezeFrame> = Vec::new();
    // which values each module froze (the PID 00/20/40... bit maps, asked of frame 0)
    let mut base = 0u8;
    loop {
        let answers = match elm.request(&[0x02, base, 0x00]) {
            Ok(a) => a,
            Err(ObdError::NoData) => break,
            Err(e) => return Err(e),
        };
        let mut more = false;
        for a in answers
            .iter()
            .filter(|a| a.data.len() >= 7 && a.data[0] == 0x42 && a.data[1] == base)
        {
            let pids = bitmap(base, &a.data[3..7]);
            more |= pids.contains(&base.wrapping_add(0x20));
            let f = match out.iter_mut().position(|f| f.from == a.from) {
                Some(i) => &mut out[i],
                None => {
                    out.push(FreezeFrame {
                        from: a.from.clone(),
                        module: a.module(),
                        code: None,
                        values: Vec::new(),
                    });
                    out.last_mut().unwrap()
                }
            };
            f.values.extend(
                pids.into_iter()
                    .filter(|p| pid(*p).is_some() || *p == 0x02)
                    .map(|p| (p, f64::NAN)),
            );
        }
        if !more || base >= 0xE0 {
            break;
        }
        base += 0x20;
    }
    for f in out.iter_mut() {
        let wanted: Vec<u8> = f.values.iter().map(|v| v.0).collect();
        f.values.clear();
        for p in wanted {
            let answers = match elm.request(&[0x02, p, 0x00]) {
                Ok(a) => a,
                Err(ObdError::NoData) => continue,
                Err(e) => return Err(e),
            };
            let Some(a) = answers.iter().find(|a| {
                a.from == f.from && a.data.len() > 3 && a.data[0] == 0x42 && a.data[1] == p
            }) else {
                continue;
            };
            if p == 0x02 {
                if a.data.len() >= 5 && a.data[3..5] != [0, 0] {
                    f.code = Some(dtc(a.data[3], a.data[4]));
                }
            } else if let Some(v) = pid(p).and_then(|d| d.decode(&a.data[3..])) {
                f.values.push((p, v));
            }
        }
    }
    out.retain(|f| f.code.is_some() || !f.values.is_empty());
    Ok(out)
}

/// What service 01 PID 01 says: the check-engine light, the code count, and which emissions self-tests (monitors) have run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Monitors {
    pub mil: bool,
    pub codes: u8,
    pub diesel: bool,
    /// (name, complete) for each monitor this vehicle has.
    pub tests: Vec<(&'static str, bool)>,
}

pub fn monitors(b: &[u8]) -> Option<Monitors> {
    if b.len() < 4 {
        return None;
    }
    let diesel = b[1] & 0x08 != 0;
    Some(Monitors {
        mil: b[0] & 0x80 != 0,
        codes: b[0] & 0x7F,
        diesel,
        tests: monitor_tests(&b[1..4], diesel),
    })
}

/// The monitors bytes B, C and D of PID 01 or PID 41 name (the two share one layout): (name, complete) for each monitor
/// the bytes mark as there. Byte B's low three bits and byte C say which monitors there are (PID 41: which are enabled
/// this drive cycle); byte B's bits 4-6 and byte D are set while one has not finished.
fn monitor_tests(b: &[u8], diesel: bool) -> Vec<(&'static str, bool)> {
    let mut tests = Vec::new();
    for (bit, name) in [
        (0, "misfire"),
        (1, "fuel system"),
        (2, "comprehensive components"),
    ] {
        if b[0] & (1 << bit) != 0 {
            tests.push((name, b[0] & (0x10 << bit) == 0));
        }
    }
    let names: [&str; 8] = if diesel {
        [
            "NMHC catalyst",
            "NOx / SCR",
            "",
            "boost pressure",
            "",
            "exhaust gas sensor",
            "particulate filter",
            "EGR / VVT",
        ]
    } else {
        [
            "catalyst",
            "heated catalyst",
            "evaporative system",
            "secondary air",
            "A/C refrigerant",
            "oxygen sensor",
            "oxygen sensor heater",
            "EGR / VVT",
        ]
    };
    for (bit, name) in names.iter().enumerate() {
        if !name.is_empty() && b[1] & (1 << bit) != 0 {
            tests.push((name, b[2] & (1 << bit) == 0));
        }
    }
    tests
}

/// This drive cycle's monitors (name, complete this drive cycle), as PID 41 gives them.
pub type CycleMonitors = Vec<(&'static str, bool)>;

/// This drive cycle's monitors (service 01 PID 41, ICA-173): (name, complete this drive cycle) for each monitor the
/// module has enabled this cycle. PID 01 says which monitors have run since codes were cleared; PID 41 says what this
/// drive has done so far, so a monitor that will not run (the module has switched it off until the next cycle: a fault,
/// the fuel level, the weather) is told from one still waiting for its conditions. Its bytes are laid out as PID 01's
/// (byte A is not used); `diesel` is PID 01's word on which monitors the engine has, where the caller has it (PID 41's
/// own bit otherwise).
pub fn monitors_this_cycle(b: &[u8], diesel: Option<bool>) -> Option<CycleMonitors> {
    (b.len() >= 4).then(|| monitor_tests(&b[1..4], diesel.unwrap_or(b[1] & 0x08 != 0)))
}

/// Each module's monitors this drive cycle (`monitors_this_cycle`); none from a vehicle that does not give PID 41.
/// `diesel` gives PID 01's word on a module's engine (by the ID it answers from), where the caller read it, so both
/// lists name the monitors alike.
pub fn cycle_monitors(
    elm: &mut dyn Link,
    diesel: &dyn Fn(&str) -> Option<bool>,
) -> Result<PerModule<CycleMonitors>, ObdError> {
    let answers = match elm.request(&[0x01, 0x41]) {
        Ok(a) => a,
        Err(ObdError::NoData) => return Ok(vec![]),
        Err(e) => return Err(e),
    };
    Ok(answers
        .iter()
        .filter(|a| a.data.len() >= 6 && a.data[..2] == [0x41, 0x41])
        .filter_map(|a| {
            monitors_this_cycle(&a.data[2..], diesel(&a.from))
                .map(|t| (a.from.clone(), a.module(), t))
        })
        .collect())
}

/// One monitor in words, as the report, `icarus obd info` and the Vehicle page say it: PID 01's state since codes were
/// cleared and, where the module gave PID 41 (`cycle`), this drive cycle's beside it.
pub fn monitor_words(name: &str, done: bool, cycle: Option<&[(&'static str, bool)]>) -> String {
    let since = if done {
        "complete"
    } else {
        "not yet run since codes were cleared"
    };
    match cycle.map(|c| c.iter().find(|t| t.0 == name).map(|t| t.1)) {
        None => since.to_string(),
        Some(Some(true)) => format!("{since}; this drive cycle: complete"),
        Some(Some(false)) => format!("{since}; this drive cycle: not complete yet"),
        Some(None) => {
            format!("{since}; this drive cycle: not enabled (it will not run until the next one)")
        }
    }
}

/// The OBD standard a vehicle was built to meet (service 01 PID 1C, ICA-173), in words. The values are SAE J1979's as
/// Wikipedia's table of OBD-II PIDs gives them (checked against that table, not against the standard's own text); a
/// value the table leaves reserved or does not have is shown as its number, so nothing is guessed.
pub fn obd_standard(v: u8) -> String {
    let name = match v {
        0x01 => "OBD-II as defined by CARB (California)",
        0x02 => "OBD as defined by the EPA (US federal)",
        0x03 => "OBD and OBD-II (EPA and CARB)",
        0x04 => "OBD-I",
        0x05 => "not built to meet any OBD standard",
        0x06 => "EOBD (Europe)",
        0x07 => "EOBD and OBD-II",
        0x08 => "EOBD and OBD",
        0x09 => "EOBD, OBD and OBD-II",
        0x0A => "JOBD (Japan)",
        0x0B => "JOBD and OBD-II",
        0x0C => "JOBD and EOBD",
        0x0D => "JOBD, EOBD and OBD-II",
        0x0E => "OBD, EOBD and KOBD",
        0x0F => "OBD, OBD-II, EOBD and KOBD",
        0x11 => "Engine Manufacturer Diagnostics (EMD)",
        0x12 => "Engine Manufacturer Diagnostics, enhanced (EMD+)",
        0x13 => "heavy-duty OBD, child or partial (HD OBD-C)",
        0x14 => "heavy-duty OBD (HD OBD)",
        0x15 => "World Wide Harmonized OBD (WWH-OBD)",
        0x17 => "heavy-duty Euro OBD stage I without NOx control (HD EOBD-I)",
        0x18 => "heavy-duty Euro OBD stage I with NOx control (HD EOBD-I N)",
        0x19 => "heavy-duty Euro OBD stage II without NOx control (HD EOBD-II)",
        0x1A => "heavy-duty Euro OBD stage II with NOx control (HD EOBD-II N)",
        0x1B => "heavy-duty zero-emission vehicle (HD ZEV)",
        0x1C => "Brazil OBD phase 1 (OBDBr-1)",
        0x1D => "Brazil OBD phase 2 (OBDBr-2)",
        0x1E => "Korean OBD (KOBD)",
        0x1F => "India OBD I (IOBD I)",
        0x20 => "India OBD II (IOBD II)",
        0x21 => "heavy-duty Euro OBD stage VI",
        0x22 => "OBD, OBD-II and heavy-duty OBD",
        0x23 => "Brazil OBD phase 3 (OBDBr-3)",
        _ => return format!("standard number {v} (0x{v:02X}), which Icarus's table does not list"),
    };
    name.to_string()
}

/// The OBD standard each module says the vehicle meets (service 01 PID 1C; `obd_standard` names it); none from a vehicle
/// that does not give it.
pub fn obd_standards(elm: &mut dyn Link) -> Result<PerModule<u8>, ObdError> {
    let answers = match elm.request(&[0x01, 0x1C]) {
        Ok(a) => a,
        Err(ObdError::NoData) => return Ok(vec![]),
        Err(e) => return Err(e),
    };
    Ok(answers
        .iter()
        .filter(|a| a.data.len() >= 3 && a.data[..2] == [0x41, 0x1C])
        .map(|a| (a.from.clone(), a.module(), a.data[2]))
        .collect())
}

/// One monitor's in-use performance counters (service 09 PID 08 or 0B): two counters the engine computer keeps by
/// different rules, so neither bounds the other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InUseMonitor {
    pub name: &'static str,
    /// Times the monitor ran to a result (the numerator): counted when it finishes, at most once a drive.
    pub completions: u16,
    /// Times the driving conditions the rules set for this monitor were counted (the denominator): a drive of a set
    /// length, speed and idle time, whether or not the monitor ran. It can be the smaller of the two.
    pub conditions: u16,
}

impl InUseMonitor {
    /// Completions over the counted driving conditions: the in-use ratio the emissions rules watch (a low one is a
    /// monitor that seldom gets to run). It can be above 1. None while no driving conditions have been counted.
    pub fn ratio(&self) -> Option<f64> {
        (self.conditions > 0).then_some(self.completions as f64 / self.conditions as f64)
    }
}

/// A module's in-use performance tracking (service 09 PID 08, spark ignition; PID 0B, compression ignition; ICA-173): how
/// many ignition cycles it has counted, how many drives met the general conditions for monitoring, and each monitor's own
/// two counters. A counter stops at 65,535.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InUse {
    pub from: String,
    pub module: &'static str,
    /// From PID 0B: a diesel's monitors.
    pub diesel: bool,
    /// Drives that met the general conditions for monitoring (OBDCOND).
    pub conditions_met: u16,
    /// Ignition cycles counted (IGNCNTR).
    pub ignition_cycles: u16,
    pub monitors: Vec<InUseMonitor>,
}

/// The monitors of PID 08's counters after the first two, a pair each (completions, driving conditions), in SAE
/// J1979's order: 16 counters at first, 20 with the secondary oxygen sensors. The first nine pairs are as Wikipedia's
/// table of OBD-II PIDs lists them (checked against it). A module may send 28: which monitors the last four pairs are
/// for I have not been able to check, so they are named by their place, not by a monitor.
const IN_USE_SPARK: &[&str] = &[
    "catalyst, bank 1",
    "catalyst, bank 2",
    "oxygen sensor, bank 1",
    "oxygen sensor, bank 2",
    "EGR / VVT",
    "secondary air",
    "evaporative system",
    "secondary oxygen sensor, bank 1",
    "secondary oxygen sensor, bank 2",
    "counters 21 and 22 (which monitor is not verified)",
    "counters 23 and 24 (which monitor is not verified)",
    "counters 25 and 26 (which monitor is not verified)",
    "counters 27 and 28 (which monitor is not verified)",
];

/// PID 0B's, likewise: 16 counters, or 18 with the fuel system (checked against the same table).
const IN_USE_DIESEL: &[&str] = &[
    "NMHC catalyst",
    "NOx / SCR catalyst",
    "NOx adsorber",
    "particulate filter",
    "exhaust gas sensor",
    "EGR / VVT",
    "boost pressure",
    "fuel system",
];

/// In-use performance tracking from service 09 answers to `pid` (08 or 0B): `49 <pid> <count>` and the counters, two
/// bytes each, high byte first; older buses send them a few to a numbered message, which join up the same way. Counters
/// past the table's last monitor are left out; a module that sent fewer than the first two gives nothing.
pub fn parse_in_use(answers: &[Answer], pid: u8) -> Vec<InUse> {
    let mut bodies: PerModule<Vec<u8>> = Vec::new();
    for a in answers
        .iter()
        .filter(|a| a.data.len() > 3 && a.data[0] == 0x49 && a.data[1] == pid)
    {
        // byte 2 is the counter count on CAN and the message number on older buses: either way the counters come after
        let body = &a.data[3..];
        match bodies.iter_mut().find(|o| o.0 == a.from) {
            Some(o) => o.2.extend_from_slice(body),
            None => bodies.push((a.from.clone(), a.module(), body.to_vec())),
        }
    }
    let names = if pid == 0x0B {
        IN_USE_DIESEL
    } else {
        IN_USE_SPARK
    };
    bodies
        .into_iter()
        .filter_map(|(from, module, bytes)| {
            let n: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_be_bytes(*c))
                .collect();
            (n.len() >= 2).then(|| InUse {
                from,
                module,
                diesel: pid == 0x0B,
                conditions_met: n[0],
                ignition_cycles: n[1],
                monitors: n[2..]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .zip(names)
                    .map(|(c, name)| InUseMonitor {
                        name,
                        completions: c[0],
                        conditions: c[1],
                    })
                    .collect(),
            })
        })
        .collect()
}

/// Each module's in-use performance tracking: PID 08, and PID 0B from a vehicle that gives no 08 (a diesel); none from
/// one that gives neither (vehicles before about 2005 need not).
pub fn in_use(elm: &mut dyn Link) -> Result<Vec<InUse>, ObdError> {
    for pid in [0x08, 0x0B] {
        match elm.request(&[0x09, pid]) {
            Ok(a) => {
                let found = parse_in_use(&a, pid);
                if !found.is_empty() {
                    return Ok(found);
                }
            }
            Err(ObdError::NoData) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(vec![])
}

/// "1,234": a count with thousands separators.
pub fn thousands(n: u64) -> String {
    let d = n.to_string();
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A module's in-use counters as lines of text (the report, `icarus obd info`, the Vehicle page): the two general
/// counters first, then for each monitor how often it ran to a result, how often its driving conditions were counted,
/// and their ratio. The two are counted by different rules, so the line never says one "of" the other. A counter at
/// 65,535 has stopped counting and is said as "at least".
pub fn in_use_lines(u: &InUse) -> Vec<String> {
    let count = |n: u16| {
        format!(
            "{}{}",
            if n == u16::MAX { "at least " } else { "" },
            thousands(n as u64)
        )
    };
    let times = |n: u16| format!("{} time{}", count(n), if n == 1 { "" } else { "s" });
    let mut out = vec![format!(
        "ignition cycles: {}; drives that met the conditions for monitoring: {}",
        count(u.ignition_cycles),
        count(u.conditions_met)
    )];
    for m in &u.monitors {
        out.push(format!(
            "{}: ran to a result {}; driving conditions counted {} ({})",
            m.name,
            times(m.completions),
            times(m.conditions),
            match m.ratio() {
                Some(r) => format!("ratio {r:.2}"),
                None => "no ratio yet".to_string(),
            }
        ));
    }
    out
}

/// The two bytes of a trouble code as `dtc` writes it ("P0171": 01 71), for asking a module about that code; None for
/// text that is not a code.
pub fn dtc_bytes(code: &str) -> Option<[u8; 2]> {
    let c = code.as_bytes();
    if c.len() != 5 || !code.is_ascii() {
        return None;
    }
    let letter = match c[0] {
        b'P' => 0u8,
        b'C' => 1,
        b'B' => 2,
        b'U' => 3,
        _ => return None,
    };
    let first = (c[1] as char).to_digit(4)? as u8;
    let rest = u16::from_str_radix(&code[2..], 16).ok()?;
    Some([letter << 6 | first << 4 | (rest >> 8) as u8, rest as u8])
}

/// PID 03, fuel system status: whether the ECU is using the oxygen sensor (closed loop) or its tables alone (open loop).
pub fn fuel_system(a: u8) -> &'static str {
    match a {
        0 => "not running",
        1 => "open loop: engine still cold",
        2 => "closed loop: correcting fuel from the oxygen sensor",
        4 => "open loop: high load or deceleration fuel cut (the tables alone set the fuel)",
        8 => "open loop: a fault (sensor or system) stops closed loop",
        16 => "closed loop, but a fault in at least one oxygen sensor",
        _ => "unknown",
    }
}

/// Text from service 09 answers (VIN, calibration IDs, ECU name): the printable characters, padding removed; older buses send
/// it four bytes per numbered message, which join up the same way.
fn text_items(answers: &[Answer], pid: u8, item_len: usize) -> PerModule<Vec<String>> {
    let mut out: PerModule<Vec<u8>> = Vec::new();
    for a in answers
        .iter()
        .filter(|a| a.data.len() > 2 && a.data[0] == 0x49 && a.data[1] == pid)
    {
        // byte 2 is the item count on CAN and the message number on older buses: either way the text starts after it
        let body = a.data.get(3..).unwrap_or(&[]);
        match out.iter_mut().find(|o| o.0 == a.from) {
            Some(o) => o.2.extend_from_slice(body),
            None => out.push((a.from.clone(), a.module(), body.to_vec())),
        }
    }
    out.into_iter()
        .map(|(from, module, bytes)| {
            let items = bytes
                .chunks(item_len)
                .map(|c| {
                    c.iter()
                        .filter(|b| b.is_ascii_graphic() || **b == b' ')
                        .map(|&b| b as char)
                        .collect::<String>()
                        .trim()
                        .to_string()
                })
                .filter(|s| !s.is_empty())
                .collect();
            (from, module, items)
        })
        .collect()
}

/// The VIN each module answering service 09 PID 02 gives, by its answer ID ("7E8"), in the order they answered: on most
/// vehicles the engine computer alone, which keeps it, so a used engine computer not yet given this vehicle's VIN answers
/// with its donor's (ICA-178, `vincheck`). Each is read as `vin` reads the first: spaces dropped, the last 17 characters
/// of a longer text. A capture played back gives the masked VIN once (`replay::MASKED_VIN`), as `vin` does. A vehicle on
/// OBD over UDS (ICA-188) is asked as SAE J1979-2 has it (`j1979_2::vins`, 22 F802), so the Read-Only switch and what is
/// kept by VIN know it. A vehicle reached over DoIP (ICA-191) is asked in UDS, `22 F190`, at the module the link
/// names (`Link::doip_target`).
pub fn vins(elm: &mut dyn Link) -> Result<Vec<(String, String)>, ObdError> {
    if elm.obd_on_uds() {
        return crate::j1979_2::vins(elm);
    }
    if elm.doip_target().is_some() {
        return uds_vins(elm);
    }
    let asked = elm.request(&[0x09, 0x02]);
    if elm.stand_in() == Some(crate::link::StandIn::Replay) {
        return match asked {
            Ok(_) | Err(ObdError::NoData) => {
                Ok(vec![(String::new(), crate::replay::MASKED_VIN.into())])
            }
            Err(e) => Err(e),
        };
    }
    let answers = match asked {
        Ok(a) => a,
        Err(ObdError::NoData) => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    Ok(text_items(&answers, 0x02, 64)
        .into_iter()
        .filter_map(|(from, _, items)| {
            items
                .into_iter()
                .map(|s| s.replace(' ', ""))
                .find(|s| s.len() >= 17)
                .map(|s| (from, s[s.len() - 17..].to_string()))
        })
        .collect())
}

/// The VIN as UDS's identifier F190 holds it (`62 F1 90` and the characters), from each module that gave it: spaces and
/// filler dropped, the last 17 characters of a longer text. A read: `uds::check_read_only` lets it through, and the
/// link asks again underneath.
fn uds_vins(link: &mut dyn Link) -> Result<Vec<(String, String)>, ObdError> {
    let req = [0x22, 0xF1, 0x90];
    crate::uds::check_read_only(&req)?;
    let answers = match link.request(&req) {
        Ok(a) => a,
        Err(ObdError::NoData) => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    Ok(answers
        .into_iter()
        .filter(|a| a.data.len() > 3 && a.data[..3] == [0x62, 0xF1, 0x90])
        .filter_map(|a| {
            let text: String = a.data[3..]
                .iter()
                .filter(|b| b.is_ascii_alphanumeric())
                .map(|b| *b as char)
                .collect();
            (text.len() >= 17).then(|| (a.from, text[text.len() - 17..].to_string()))
        })
        .collect())
}

/// The vehicle identification number (service 09 PID 02). A capture played back gives the masked VIN
/// (`replay::MASKED_VIN`) whatever its file holds, the request made all the same: a replay is known by its link, so
/// nothing kept by VIN is kept for one even when the capture has no VIN in it.
pub fn vin(elm: &mut dyn Link) -> Result<Option<String>, ObdError> {
    Ok(vins(elm)?.into_iter().next().map(|v| v.1))
}

/// Each module's calibration IDs (service 09 PID 04): the name of the software calibration it runs, which is how a tune or
/// a definition file is matched to an ECU.
pub fn calibration_ids(elm: &mut dyn Link) -> Result<PerModule<Vec<String>>, ObdError> {
    match elm.request(&[0x09, 0x04]) {
        Ok(a) => Ok(text_items(&a, 0x04, 16)),
        Err(ObdError::NoData) => Ok(vec![]),
        Err(e) => Err(e),
    }
}

/// Each module's name (service 09 PID 0A), e.g. "ECM-EngineControl".
pub fn ecu_names(elm: &mut dyn Link) -> Result<PerModule<Vec<String>>, ObdError> {
    match elm.request(&[0x09, 0x0A]) {
        Ok(a) => Ok(text_items(&a, 0x0A, 20)),
        Err(ObdError::NoData) => Ok(vec![]),
        Err(e) => Err(e),
    }
}

/// Calibration verification numbers (service 09 PID 06): a checksum of each calibration, which changes with any edit.
pub fn cvns(elm: &mut dyn Link) -> Result<Vec<(String, Vec<String>)>, ObdError> {
    let answers = match elm.request(&[0x09, 0x06]) {
        Ok(a) => a,
        Err(ObdError::NoData) => return Ok(vec![]),
        Err(e) => return Err(e),
    };
    Ok(answers
        .iter()
        .filter(|a| a.data.len() > 3 && a.data[0] == 0x49 && a.data[1] == 0x06)
        .map(|a| {
            (
                a.from.clone(),
                a.data[3..]
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| c.iter().map(|b| format!("{b:02X}")).collect())
                    .collect(),
            )
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A raw read asks service 01 and gives the bytes as they came; a value nobody answers is an empty list, no error.
    #[test]
    fn a_raw_read_gives_the_bytes_as_they_came() {
        let mut elm =
            crate::elm::Elm::connect(Box::new(crate::sim::SimCar::new().with_obd_standard(0x2A)))
                .unwrap();
        let a = raw(&mut elm, 0x1C).unwrap();
        assert!(a.iter().any(|a| a.data == [0x41, 0x1C, 0x2A]), "{a:?}");
        assert!(super::pid(0x6E).is_none(), "6E has a formula: pick another");
        let a = raw(&mut elm, 0x6E).unwrap();
        assert!(a.iter().all(|a| a.refusal().is_some()), "{a:?}");
    }

    /// ICA-268 (A26): PID 6D gives the high-pressure rail's pressure, not its target, and nothing when the vehicle says it
    /// has none or the answer is cut short (made-up numbers).
    #[test]
    fn the_high_side_rail_pressure_from_its_eleven_bytes() {
        let p = super::pid(0x6D).unwrap();
        let mut b = [
            0x1B, 0x03, 0xE8, 0x04, 0x4C, 0x00, 0x00, 0x32, 0x00, 0x31, 0x00,
        ];
        assert_eq!(super::data_len(0x6D), Some(b.len()));
        assert_eq!(p.decode(&b), Some(11_000.0));
        assert_eq!(p.decode(&b[..10]), None);
        b[0] = 0x19;
        assert_eq!(p.decode(&b), None);
    }

    /// ICA-127: `Pid::encode` gives the bytes that read back as the value, for every live value with a one- or
    /// two-byte answer (the nearest the bytes can say), keeps a byte the value does not depend on, and has no answer
    /// for what is not a number.
    #[test]
    fn a_value_is_encoded_as_the_bytes_that_read_back_as_it() {
        let rpm = super::pid(0x0C).unwrap();
        assert_eq!(rpm.encode(2000.0, &[0, 0]), Some(vec![0x1F, 0x40]));
        assert_eq!(rpm.encode(3000.25, &[0, 0]), Some(vec![0x2E, 0xE1]));
        assert_eq!(rpm.encode(1e9, &[0, 0]), Some(vec![0xFF, 0xFF]));
        assert_eq!(rpm.encode(-5.0, &[0, 0]), Some(vec![0, 0]));
        assert_eq!(rpm.encode(f64::NAN, &[0, 0]), None);
        assert_eq!(rpm.encode(2000.0, &[0, 0, 0]), None);
        assert_eq!(super::pid(0x05).unwrap().encode(-40.0, &[9]), Some(vec![0]));
        // an oxygen sensor's voltage is its first byte; the trim byte after it stays
        assert_eq!(
            super::pid(0x14).unwrap().encode(0.45, &[0, 0x86]),
            Some(vec![90, 0x86])
        );
        for p in super::PIDS {
            for like in [&[0x40][..], &[0x40, 0x40][..]] {
                let Some(want) = p.decode(like) else {
                    continue;
                };
                let bytes = p.encode(want, like).unwrap();
                assert_eq!(p.decode(&bytes), Some(want), "{:02X} {}", p.pid, p.name);
            }
        }
    }

    #[test]
    fn standard_formulas() {
        assert_eq!(pid(0x0C).unwrap().decode(&[0x1A, 0xF8]), Some(1726.0));
        assert_eq!(pid(0x05).unwrap().decode(&[0x7B]), Some(83.0));
        assert_eq!(pid(0x06).unwrap().decode(&[0x80]), Some(0.0));
        assert_eq!(pid(0x07).unwrap().decode(&[0x8A]), Some(7.8125));
        assert_eq!(pid(0x0E).unwrap().decode(&[0x94]), Some(10.0));
        assert_eq!(pid(0x44).unwrap().decode(&[0x80, 0x00]), Some(1.0));
        assert_eq!(pid(0x3C).unwrap().decode(&[0x1F, 0x40]), Some(760.0));
        assert_eq!(
            pid(0x0C).unwrap().decode(&[0x1A]),
            None,
            "too short is no value, not a wrong one"
        );
        // signed: -1 Pa as two's complement is -0.25 Pa
        assert_eq!(pid(0x32).unwrap().decode(&[0xFF, 0xFF]), Some(-0.25));
        assert_eq!(pid(0x54).unwrap().decode(&[0x7F, 0xFF]), Some(32767.0));
        assert_eq!(pid(0x54).unwrap().decode(&[0x00, 0x00]), Some(0.0));
        assert_eq!(pid(0x54).unwrap().decode(&[0xFF, 0x43]), Some(-189.0));
        // a first byte that says which sensors are fitted, then the value
        assert_eq!(pid(0x78).unwrap().decode(&[0x01, 0x1F, 0x40]), Some(760.0));
        assert_eq!(pid(0x67).unwrap().decode(&[0x01, 0x7B]), Some(83.0));
        assert_eq!(pid(0x78).unwrap().decode(&[0x01, 0x1F]), None);
        assert_eq!(
            pid(0xA6).unwrap().decode(&[0x00, 0x01, 0xE2, 0x40]),
            Some(12345.6)
        );
        // a turbo's values, each only when its bit says the sensor is there (ICA-300)
        let boost = [0x02, 0, 0, 0x12, 0xC0, 0, 0, 0, 0, 0];
        assert_eq!(pid(0x70).unwrap().decode(&boost), Some(150.0));
        let no_sensor = [0x01, 0, 0, 0x12, 0xC0, 0, 0, 0, 0, 0];
        assert_eq!(pid(0x70).unwrap().decode(&no_sensor), None);
        assert_eq!(pid(0x6F).unwrap().decode(&[1, 98, 0]), Some(98.0));
        assert_eq!(pid(0x72).unwrap().decode(&[2, 0, 255, 0, 0]), Some(100.0));
        let speed = [1, 0x27, 0x10, 0, 0];
        assert_eq!(pid(0x74).unwrap().decode(&speed), Some(100_000.0));
        let hot = [4, 0, 0, 0x1F, 0x40, 0, 0];
        assert_eq!(pid(0x75).unwrap().decode(&hot), Some(760.0));
        assert_eq!(pid(0x77).unwrap().decode(&[1, 80, 0, 0, 0]), Some(40.0));
        let drop = [1, 0xFF, 0x9C, 0, 0, 0, 0];
        assert_eq!(pid(0x7A).unwrap().decode(&drop), Some(-1.0));
        assert_eq!(
            pid(0x9A).unwrap().decode(&[2, 0, 0x64, 0, 0, 0]),
            Some(400.0)
        );
        assert_eq!(pid(0xA4).unwrap().decode(&[2, 0, 0x0D, 0xAC]), Some(3.5));
        assert_eq!(pid(0x67).unwrap().decode(&[0x02, 0x7B, 0x7B]), None);
        let mut seen = std::collections::HashSet::new();
        assert!(PIDS.iter().all(|p| seen.insert(p.pid)), "each PID once");
        assert!(PIDS.windows(2).all(|w| w[0].pid < w[1].pid), "in order");
    }

    #[test]
    fn several_values_in_one_answer() {
        assert!(
            PIDS.iter()
                .all(|p| data_len(p.pid).is_some()
                    || [0x68, 0x69, 0x6B, 0x7B, 0x7F, 0x9A, 0xA4, 0xA5].contains(&p.pid)
                    || (0x83..=0x9B).contains(&p.pid)
                    || p.pid >= 0xB0),
            "every PID Icarus decodes has a length, but those no two sources agree on, left out of batches"
        );
        assert!(data_len(0x69).is_none() && data_len(0x6B).is_none());
        assert_eq!(frames_for(&[0x69]), 0);
        assert!(split_answer(&[0x41, 0x0C, 0x1A, 0xF8, 0x69, 1, 2, 3]).is_none());
        let parts = split_answer(&[0x41, 0x0C, 0x1A, 0xF8, 0x0D, 0x48, 0x05, 0x7B]).unwrap();
        assert_eq!(
            parts,
            vec![
                (0x0C, &[0x1A, 0xF8][..]),
                (0x0D, &[0x48][..]),
                (0x05, &[0x7B][..])
            ]
        );
        assert!(split_answer(&[0x41, 0x0C, 0x1A]).is_none(), "bytes missing");
        assert!(
            split_answer(&[0x41, 0x0D, 0x48, 0x00]).is_none(),
            "a byte left over (no PID 00 of one byte)"
        );
        assert!(
            split_answer(&[0x41, 0xFE, 0x01]).is_none(),
            "an unknown PID"
        );
        assert!(split_answer(&[0x7F, 0x01, 0x12]).is_none());
    }

    #[test]
    fn twelve_values_in_two_requests_on_can() {
        use crate::sim::recording::Recorder;
        use crate::sim::SimCar;
        let pids = [
            0x04, 0x05, 0x06, 0x07, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F, 0x10, 0x11, 0x42,
        ];
        let (port, sent) = Recorder::new(SimCar::new());
        let mut elm = crate::elm::Elm::connect(Box::new(port)).unwrap();
        sent.lock().unwrap().clear();
        let many = read_many(&mut elm, &pids).unwrap();
        let requests: Vec<String> = sent
            .lock()
            .unwrap()
            .iter()
            .map(|l| l.trim_end_matches('\r').to_string())
            .filter(|l| l.starts_with("01"))
            .collect();
        assert_eq!(
            requests,
            ["01040506070B0C", "010D0E0F101142"],
            "two requests of six"
        );
        assert_eq!(
            many.iter().map(|m| m.0).collect::<Vec<_>>(),
            pids,
            "in the order asked"
        );
        assert!(many.iter().all(|(_, r)| !r.is_empty()), "{many:?}");
        // the same values as one at a time (the simulated engine's values hold still except speed-like ones)
        let speed = many.iter().find(|m| m.0 == 0x0D).unwrap();
        assert_eq!(
            speed.1.len(),
            2,
            "the engine and the transmission both answer PID 0D"
        );
        let coolant = many.iter().find(|m| m.0 == 0x05).unwrap().1[0].value;
        assert_eq!(coolant, read(&mut elm, 0x05).unwrap()[0].value);
    }

    #[test]
    fn bit_maps_and_codes() {
        assert_eq!(bitmap(0x00, &[0x80, 0x00, 0x00, 0x01]), vec![0x01, 0x20]);
        assert_eq!(bitmap(0x20, &[0x40, 0, 0, 0]), vec![0x22]);
        assert_eq!(dtc(0x01, 0x71), "P0171");
        assert_eq!(dtc(0x03, 0x01), "P0301");
        assert_eq!(dtc(0x41, 0x23), "C0123");
        assert_eq!(dtc(0xC1, 0x00), "U0100");
        assert_eq!(dtc(0x12, 0x34), "P1234");
    }

    #[test]
    fn trouble_codes_on_can_and_k_line() {
        let can = [Answer {
            from: "7E8".into(),
            data: vec![0x43, 0x02, 0x01, 0x71, 0x03, 0x01],
        }];
        assert_eq!(
            parse_dtcs(&can, 0x03, true),
            vec![(
                "7E8".to_string(),
                "engine (ECM/PCM)",
                vec!["P0171".to_string(), "P0301".to_string()]
            )]
        );
        let k = [Answer {
            from: "486B10".into(),
            data: vec![0x43, 0x01, 0x71, 0x00, 0x00, 0x00, 0x00],
        }];
        assert_eq!(parse_dtcs(&k, 0x03, false)[0].2, vec!["P0171".to_string()]);
    }

    #[test]
    fn readiness_monitors() {
        // MIL on, 2 codes; spark ignition: misfire+fuel+components available, components incomplete; catalyst, evap, O2,
        // O2 heater available; evap incomplete
        let m = monitors(&[0x82, 0x47, 0x65, 0x04]).unwrap();
        assert!(m.mil && !m.diesel);
        assert_eq!(m.codes, 2);
        assert!(m.tests.contains(&("comprehensive components", false)));
        assert!(m.tests.contains(&("misfire", true)));
        assert!(m.tests.contains(&("evaporative system", false)));
        assert!(m.tests.contains(&("catalyst", true)));
        assert!(!m.tests.iter().any(|t| t.0 == "secondary air"));
        assert_eq!(
            fuel_system(2),
            "closed loop: correcting fuel from the oxygen sensor"
        );
    }

    /// ICA-173: PID 1C's standard by name (a value the table does not list as its number), PID 41's monitors each
    /// complete or not this drive cycle, and the in-use counters of 09 08.
    #[test]
    fn the_standard_this_cycles_monitors_and_the_in_use_counters() {
        assert_eq!(obd_standard(0x01), "OBD-II as defined by CARB (California)");
        assert_eq!(obd_standard(0x06), "EOBD (Europe)");
        assert_eq!(obd_standard(0x0A), "JOBD (Japan)");
        assert_eq!(obd_standard(0x14), "heavy-duty OBD (HD OBD)");
        assert_eq!(obd_standard(0x15), "World Wide Harmonized OBD (WWH-OBD)");
        // the values the public table has beyond the first lists
        assert_eq!(obd_standard(0x0E), "OBD, EOBD and KOBD");
        assert_eq!(obd_standard(0x0F), "OBD, OBD-II, EOBD and KOBD");
        assert_eq!(
            obd_standard(0x1B),
            "heavy-duty zero-emission vehicle (HD ZEV)"
        );
        assert_eq!(obd_standard(0x22), "OBD, OBD-II and heavy-duty OBD");
        assert_eq!(obd_standard(0x23), "Brazil OBD phase 3 (OBDBr-3)");
        // a reserved value, and one past the table's end: their numbers
        assert_eq!(
            obd_standard(0x10),
            "standard number 16 (0x10), which Icarus's table does not list"
        );
        assert_eq!(
            obd_standard(0x16),
            "standard number 22 (0x16), which Icarus's table does not list"
        );
        assert!(obd_standard(0x24).starts_with("standard number 36"));
        assert!(obd_standard(0xFB).starts_with("standard number 251"));
        // PID 41: byte A unused; misfire, fuel and components enabled, components not complete; catalyst, evaporative
        // system, oxygen sensor and its heater enabled, the evaporative system and the oxygen sensor not complete
        let c = monitors_this_cycle(&[0x00, 0x47, 0x65, 0x24], None).unwrap();
        assert_eq!(
            c,
            vec![
                ("misfire", true),
                ("fuel system", true),
                ("comprehensive components", false),
                ("catalyst", true),
                ("evaporative system", false),
                ("oxygen sensor", false),
                ("oxygen sensor heater", true),
            ]
        );
        assert!(monitors_this_cycle(&[0x00, 0x47, 0x65], None).is_none());
        // a diesel's names when PID 01 said so, whatever PID 41's own bit says
        let d = monitors_this_cycle(&[0x00, 0x00, 0x41, 0x40], Some(true)).unwrap();
        assert_eq!(
            d,
            vec![("NMHC catalyst", true), ("particulate filter", false)]
        );
        // beside PID 01's state
        assert_eq!(
            monitor_words("evaporative system", false, Some(&c)),
            "not yet run since codes were cleared; this drive cycle: not complete yet"
        );
        assert_eq!(
            monitor_words("catalyst", true, Some(&c)),
            "complete; this drive cycle: complete"
        );
        assert_eq!(
            monitor_words("EGR / VVT", true, Some(&c)),
            "complete; this drive cycle: not enabled (it will not run until the next one)"
        );
        assert_eq!(monitor_words("catalyst", true, None), "complete");
        // 09 08 on CAN: 20 counters
        let mut data = vec![0x49, 0x08, 0x14];
        for n in [
            987u16, 1234, 412, 987, 0, 0, 500, 987, 0, 0, 300, 600, 0, 0, 65, 520, 480, 987, 0, 0,
        ] {
            data.extend(n.to_be_bytes());
        }
        let u = parse_in_use(
            &[Answer {
                from: "7E8".into(),
                data,
            }],
            0x08,
        );
        assert_eq!(u.len(), 1);
        assert_eq!((u[0].conditions_met, u[0].ignition_cycles), (987, 1234));
        assert_eq!(u[0].monitors.len(), 9);
        let egr = u[0]
            .monitors
            .iter()
            .find(|m| m.name == "EGR / VVT")
            .unwrap();
        assert_eq!((egr.completions, egr.conditions), (300, 600));
        assert_eq!(egr.ratio(), Some(0.5));
        assert_eq!(
            u[0].monitors[1].ratio(),
            None,
            "bank 2's catalyst never had its conditions"
        );
        let lines = in_use_lines(&u[0]);
        assert_eq!(
            lines[0],
            "ignition cycles: 1,234; drives that met the conditions for monitoring: 987"
        );
        assert!(
            lines.contains(
                &"EGR / VVT: ran to a result 300 times; driving conditions counted 600 times (ratio 0.50)"
                    .to_string()
            ),
            "{lines:?}"
        );
        assert!(
            lines.contains(
                &"catalyst, bank 2: ran to a result 0 times; driving conditions counted 0 times (no ratio yet)"
                    .to_string()
            ),
            "{lines:?}"
        );
        // an older bus: four bytes a numbered message; a counter at 65,535 has stopped
        let k: Vec<Answer> = [
            [0x49, 0x08, 0x01, 0xFF, 0xFF, 0x00, 0x10],
            [0x49, 0x08, 0x02, 0x00, 0x03, 0x00, 0x09],
        ]
        .iter()
        .map(|d| Answer {
            from: "486B10".into(),
            data: d.to_vec(),
        })
        .collect();
        let u = parse_in_use(&k, 0x08);
        assert_eq!((u[0].conditions_met, u[0].ignition_cycles), (65535, 16));
        assert_eq!(
            u[0].monitors,
            vec![InUseMonitor {
                name: "catalyst, bank 1",
                completions: 3,
                conditions: 9
            }]
        );
        assert!(in_use_lines(&u[0])[0].ends_with("for monitoring: at least 65,535"));
        // the two counters follow different rules: completions may be the larger (a ratio above 1), and one is "1 time"
        let odd = InUse {
            from: "7E8".into(),
            module: "engine (ECM/PCM)",
            diesel: false,
            conditions_met: 40,
            ignition_cycles: 60,
            monitors: vec![
                InUseMonitor {
                    name: "oxygen sensor, bank 1",
                    completions: 52,
                    conditions: 40,
                },
                InUseMonitor {
                    name: "evaporative system",
                    completions: 1,
                    conditions: 65_535,
                },
            ],
        };
        assert_eq!(odd.monitors[0].ratio(), Some(1.3));
        let lines = in_use_lines(&odd);
        assert_eq!(
            lines[1],
            "oxygen sensor, bank 1: ran to a result 52 times; driving conditions counted 40 times (ratio 1.30)"
        );
        assert_eq!(
            lines[2],
            "evaporative system: ran to a result 1 time; driving conditions counted at least 65,535 times (ratio 0.00)"
        );
        assert!(!lines.iter().any(|l| l.contains(" of the ")), "{lines:?}");
        // 28 counters: the last four pairs are named by their place, since which monitors they are is not verified
        let mut data = vec![0x49, 0x08, 0x1C];
        for n in 1..=28u16 {
            data.extend(n.to_be_bytes());
        }
        let u = parse_in_use(
            &[Answer {
                from: "7E8".into(),
                data,
            }],
            0x08,
        );
        assert_eq!(u[0].monitors.len(), 13);
        assert_eq!(u[0].monitors[8].name, "secondary oxygen sensor, bank 2");
        assert_eq!(
            (
                u[0].monitors[9].name,
                u[0].monitors[9].completions,
                u[0].monitors[9].conditions
            ),
            ("counters 21 and 22 (which monitor is not verified)", 21, 22)
        );
        assert_eq!(
            u[0].monitors[12].name,
            "counters 27 and 28 (which monitor is not verified)"
        );
        // a diesel's (09 0B)
        let mut data = vec![0x49, 0x0B, 0x10];
        for n in [50u16, 80, 10, 50, 0, 0, 0, 0, 20, 40, 0, 0, 30, 50, 0, 0] {
            data.extend(n.to_be_bytes());
        }
        let u = parse_in_use(
            &[Answer {
                from: "7E8".into(),
                data,
            }],
            0x0B,
        );
        assert!(u[0].diesel);
        assert_eq!(u[0].monitors[3].name, "particulate filter");
        assert_eq!(u[0].monitors[5].ratio(), Some(0.6));
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(1000), "1,000");
        assert_eq!(thousands(1234567), "1,234,567");
        // a code's two bytes, back from its text
        for (a, b) in [
            (0x01, 0x71),
            (0x03, 0x01),
            (0x41, 0x23),
            (0xC1, 0x00),
            (0x92, 0x34),
        ] {
            assert_eq!(dtc_bytes(&dtc(a, b)), Some([a, b]));
        }
        assert_eq!(dtc_bytes("P017"), None);
        assert_eq!(dtc_bytes("X0171"), None);
        assert_eq!(dtc_bytes("P4171"), None);
    }

    /// ICA-173's done: the simulated vehicle answers 1C, 41 and 09 08.
    #[test]
    fn the_simulated_vehicle_gives_its_standard_cycle_monitors_and_in_use_counters() {
        use crate::sim::SimCar;
        let mut elm = crate::elm::Elm::connect(Box::new(SimCar::new())).unwrap();
        let std = obd_standards(&mut elm).unwrap();
        assert_eq!(std.len(), 1);
        assert_eq!(
            (std[0].0.as_str(), obd_standard(std[0].2)),
            ("7E8", "OBD-II as defined by CARB (California)".to_string())
        );
        let cycle = cycle_monitors(&mut elm, &|_| None).unwrap();
        assert_eq!(cycle.len(), 1);
        assert_eq!(
            cycle[0].2,
            vec![
                ("misfire", true),
                ("fuel system", true),
                ("comprehensive components", true),
                ("catalyst", false),
                ("evaporative system", false),
                ("oxygen sensor", true),
                ("oxygen sensor heater", true),
            ]
        );
        let u = in_use(&mut elm).unwrap();
        assert_eq!(u.len(), 1);
        assert_eq!((u[0].ignition_cycles, u[0].conditions_met), (1482, 1105));
        let egr = u[0]
            .monitors
            .iter()
            .find(|m| m.name == "EGR / VVT")
            .unwrap();
        assert_eq!((egr.completions, egr.conditions), (842, 1105));
        let evap = u[0]
            .monitors
            .iter()
            .find(|m| m.name == "evaporative system")
            .unwrap();
        assert_eq!((evap.completions, evap.conditions), (96, 310));
        assert_eq!(u[0].monitors.len(), 9, "20 counters");
        // a vehicle that gives a standard Icarus's table does not have: its number
        let mut elm =
            crate::elm::Elm::connect(Box::new(SimCar::new().with_obd_standard(0x2A))).unwrap();
        let std = obd_standards(&mut elm).unwrap();
        assert_eq!(
            obd_standard(std[0].2),
            "standard number 42 (0x2A), which Icarus's table does not list"
        );
    }

    #[test]
    fn identity_text() {
        let can = [Answer {
            from: "7E8".into(),
            data: [&[0x49, 0x04, 0x01][..], b"CAL-ONE\0\0\0\0\0\0\0\0\0"].concat(),
        }];
        assert_eq!(text_items(&can, 0x04, 16)[0].2, vec!["CAL-ONE".to_string()]);
    }

    /// ICA-125: info type 00's bit map lists the info types a module offers, numbered as the PID maps are; an answer
    /// with a message number in front of the map reads the same, and one of any other length is left out.
    #[test]
    fn the_info_types_a_bit_map_lists() {
        let answer = |from: &str, data: &[u8]| Answer {
            from: from.into(),
            data: data.to_vec(),
        };
        let got = parse_info_types(&[
            answer("7E8", &[0x49, 0x00, 0x55, 0x40, 0x00, 0x00]),
            answer("7E9", &[0x49, 0x00, 0x01, 0x10, 0x40, 0x00, 0x01]),
            answer("7EA", &[0x49, 0x00, 0x55, 0x40, 0x00]),
            answer("7EB", &[0x49, 0x02, 0x55, 0x40, 0x00, 0x00]),
            answer("7EC", &[0x7F, 0x09, 0x12]),
        ]);
        let listed: Vec<(&str, &[u8])> = got.iter().map(|m| (m.0.as_str(), &m.2[..])).collect();
        assert_eq!(
            listed,
            [
                ("7E8", &[0x02, 0x04, 0x06, 0x08, 0x0A][..]),
                ("7E9", &[0x04, 0x0A, 0x20][..])
            ]
        );
        assert_eq!(got[0].1, "engine (ECM/PCM)");
        assert_eq!(info_type_name(0x02), Some("VIN"));
        assert_eq!(info_type_name(0x0A), Some("module name"));
        assert!(info_type_name(0x20).unwrap().contains("not asked"));
        assert_eq!(info_type_name(0x0C), None);
        // against the simulated vehicle
        let mut elm = crate::elm::Elm::connect(Box::new(crate::sim::SimCar::new())).unwrap();
        let sim = info_types(&mut elm).unwrap();
        assert_eq!(sim.len(), 2);
        assert_eq!(sim[1].2, [0x04, 0x0A]);
    }
}
