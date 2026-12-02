//! The devices the window works with and each one's role (ICA-80): talk, or listen only. Kept in icarus-obd (`roles`), so
//! `icarus record` keeps to the same roles. Beside each role, which jobs the device is capable of (ICA-131, `cable_row`).

pub use icarus_obd::roles::Roles;

use crate::autoconn::Candidate;
use icarus_obd::cables::{self, Cell, Needs, Task};
use icarus_obd::devices::Capability;

/// What the device `spec` can do for each job on the vehicle `needs` describes (ICA-131): its capability record
/// (`devices::capability_of`) by what it calls itself among the adapters seen (`seen`, the scout's: a USB product string
/// or a paired Bluetooth name), with the wired judgment made of it: the connected adapter's own (`connected`: its spec
/// and `Link::wired`), else for a serial port whether a USB adapter is seen at it, else its kind's. A USB adapter seen
/// is known by its spec (a `/dev/serial/by-id/...` name) or by the port the scout found it at (`Candidate::port`), so a
/// device written down by either is the same one; nothing is resolved here, each frame. Advice only: the window's write
/// paths never ask it. None for a device that does not parse as an adapter.
pub fn cable_row(
    spec: &str,
    seen: &[Candidate],
    connected: Option<(&str, bool)>,
    needs: &Needs,
) -> Option<(Capability, Vec<(Task, Cell)>)> {
    let same = icarus_obd::port::same_device;
    let at = seen
        .iter()
        .find(|c| same(&c.spec, spec) || c.port.as_deref().is_some_and(|p| same(p, spec)));
    let wired = match connected {
        Some((c, w)) if same(c, spec) => Some(w),
        _ if matches!(
            icarus_obd::port::Target::parse(spec.trim()),
            Ok(icarus_obd::port::Target::Serial { .. })
        ) =>
        {
            Some(at.is_some())
        }
        _ => None,
    };
    let c = icarus_obd::devices::capability_of(spec, at.map(|c| c.label.as_str()), wired)?;
    let row = cables::row(&c, needs);
    Some((c, row))
}

#[cfg(test)]
mod tests {
    use super::*;
    use icarus_obd::vehicles::VehicleFit;

    /// The EX as the scout writes it: by its by-id name (made up), found at /dev/ttyUSB0.
    const EX_BY_ID: &str = "/dev/serial/by-id/usb-ScanTool.net_LLC_OBDLink_EX_MADEUP0-if00-port0";

    fn seen() -> Vec<Candidate> {
        vec![
            Candidate {
                spec: format!("{EX_BY_ID}@115200"),
                label: "OBDLink EX on ttyUSB0".into(),
                sure: true,
                port: Some("/dev/ttyUSB0".into()),
            },
            Candidate {
                spec: "bt:00:11:22:33:44:55".into(),
                label: "OBDLink MX+ 00000 (Bluetooth)".into(),
                sure: true,
                port: None,
            },
        ]
    }

    /// ICA-131: each device in the list gets its row for the vehicle connected (a 2018 Tacoma here): the EX seen on USB,
    /// whether it was written down by its by-id name or by the port the scout found it at; the MX+ by its paired name and
    /// not capable of a flash over Bluetooth; a serial port no USB adapter is seen at not wired; the connected adapter
    /// judged by its own link; the simulated vehicle a stand-in.
    #[test]
    fn each_device_gets_its_row_of_jobs() {
        let tacoma = icarus_obd::cables::needs_for(
            Some("toyota"),
            &VehicleFit {
                year: Some(2018),
                name: Some("Tacoma".into()),
            },
        );
        let seen = seen();
        for spec in ["/dev/ttyUSB0", "/dev/ttyUSB0@115200", EX_BY_ID] {
            let (ex, row) = cable_row(spec, &seen, None, tacoma).unwrap();
            assert_eq!(ex, icarus_obd::devices::OBDLINK_EX, "{spec}");
            assert_eq!(row.len(), Task::ALL.len());
            assert_eq!(
                row[4].1,
                Cell::NotCapable(vec![
                    "no boot-pin or programming-voltage control".into(),
                    "block-transfer speed unmeasured".into(),
                    "no flash family: Icarus knows no ECU family's flash for it".into(),
                ]),
                "{spec}"
            );
        }
        let (mx, row) = cable_row("bt:00:11:22:33:44:55#1", &seen, None, tacoma).unwrap();
        assert_eq!(mx.name, "OBDLink MX+");
        assert!(row[0].1.capable() && !row[4].1.capable(), "{row:?}");
        assert!(row[4].1.why()[0].starts_with("Bluetooth:"), "{row:?}");
        let (other, row) = cable_row("/dev/ttyUSB3", &seen, None, tacoma).unwrap();
        assert!(!other.wired, "{other:?}");
        assert!(row[4].1.why()[0].starts_with("not seen on USB"), "{row:?}");
        let (on, _) = cable_row(
            "/dev/ttyUSB3",
            &seen,
            Some(("/dev/ttyUSB3@38400", true)),
            tacoma,
        )
        .unwrap();
        assert!(on.wired, "the connected adapter's own judgment: {on:?}");
        let (sim, row) = cable_row("sim", &seen, Some(("sim", true)), tacoma).unwrap();
        assert_eq!(sim, icarus_obd::devices::STAND_IN);
        assert_eq!(
            row[0].1.text(Task::Codes),
            "capable: a stand-in: no vehicle behind it"
        );
        assert!(cable_row("bt:nonsense", &seen, None, tacoma).is_none());
    }
}
