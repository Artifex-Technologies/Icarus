//! The devices Icarus works with and each one's role (ICA-80, my decision 2026-11-22): **talk** (Icarus asks the vehicle
//! through it) or **listen only** (silent watching: it is never sent a request, so it can sit on a Y-splitter while another
//! device or another program talks). Kept per computer in `~/.config/icarus/devices.toml`, one `listen = "SPEC"` line per
//! listening device; every other device talks. Set in the window's Settings; the window and `icarus record` (which may
//! open the adapter the window used last, by itself) both keep to it.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

/// Counts the roles saved in this program (`Roles::save`), so a reader that keeps a device open (the window's worker)
/// knows when to read them again without reading the file at every request.
static SAVED: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Roles {
    /// The adapters set to listen only (as the adapter field names them: `/dev/ttyUSB0`, `bt:…`, `sim:listen`).
    pub listen: Vec<String>,
}

impl Roles {
    /// `listen = "SPEC"` lines (quoted or not); anything else is left out.
    pub fn parse(text: &str) -> Roles {
        let mut r = Roles::default();
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            if let Some((k, v)) = line.split_once('=') {
                let v = v.trim().trim_matches('"').trim();
                if k.trim() == "listen" && !v.is_empty() && !r.listen.iter().any(|x| x == v) {
                    r.listen.push(v.to_string());
                }
            }
        }
        r
    }

    pub fn text(&self) -> String {
        let mut t = String::from("# Icarus: devices set to listen only (never sent a request); every other device talks\n");
        for l in &self.listen {
            t.push_str(&format!("listen = \"{}\"\n", l.replace('"', "")));
        }
        t
    }

    /// `$XDG_CONFIG_HOME/icarus/devices.toml`, else `~/.config/icarus/devices.toml`.
    pub fn path() -> Option<PathBuf> {
        let base = crate::env("XDG_CONFIG_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| crate::env("HOME").map(|h| PathBuf::from(h).join(".config")))?;
        Some(base.join("icarus/devices.toml"))
    }

    pub fn load() -> Roles {
        Self::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .map(|t| Roles::parse(&t))
            .unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(p) = Self::path() else {
            return Err(std::io::Error::other("no home folder"));
        };
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(p, self.text())?;
        SAVED.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    /// How many times the roles were saved in this program: a change says they may differ from those last read.
    pub fn generation() -> u64 {
        SAVED.load(Ordering::SeqCst)
    }

    /// The roles file's modification time and length, when it is there: what another program's save changes (`icarus`
    /// in a terminal), which `generation` does not count.
    pub fn stamp() -> Option<(std::time::SystemTime, u64)> {
        let m = std::fs::metadata(Self::path()?).ok()?;
        Some((m.modified().ok()?, m.len()))
    }

    /// Whether `spec` is set to listen only: as written, the same device with another speed or channel
    /// (`/dev/ttyUSB0` and `/dev/ttyUSB0@115200`, `bt:AA:...` and `bt:AA:...#2`), or the same port through a link
    /// (`port::same_port`: a `/dev/serial/by-id/...` adapter and a `/dev/ttyUSB0` listen entry, and the reverse).
    pub fn is_listen(&self, spec: &str) -> bool {
        let spec = spec.trim();
        self.listen
            .iter()
            .any(|l| l == spec || crate::port::same_port(l, spec))
    }

    pub fn set_listen(&mut self, spec: &str, listen: bool) {
        let spec = spec.trim();
        self.listen.retain(|l| l != spec);
        if listen && !spec.is_empty() {
            self.listen.push(spec.to_string());
        }
    }

    /// Whether Icarus may talk through `spec`: never through a device set to listen only.
    pub fn may_talk(&self, spec: &str) -> Result<(), String> {
        if self.is_listen(spec) {
            return Err(format!(
                "{} is set to listen only (the window's Settings, the gear): Icarus sends it no request. Talk through another device, or change its role.",
                spec.trim()
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listening_devices_are_kept_and_never_talked_through() {
        let r = Roles::parse("# a note\nlisten = \"/dev/ttyUSB0\"\nlisten = sim:listen\nlisten = \"/dev/ttyUSB0\"\nother = x\nlisten = \"\"\n");
        assert_eq!(
            r.listen,
            vec!["/dev/ttyUSB0".to_string(), "sim:listen".to_string()],
            "once each, empty left out"
        );
        assert_eq!(
            Roles::parse(&r.text()),
            r,
            "what is written is read back the same"
        );
        assert!(
            r.may_talk(" /dev/ttyUSB0 ").is_err() && r.may_talk("bt:AA:BB:CC:DD:EE:FF").is_ok()
        );
        let mut m = r.clone();
        m.set_listen("/dev/ttyUSB0", false);
        assert!(m.may_talk("/dev/ttyUSB0").is_ok() && m.is_listen("sim:listen"));
        m.set_listen("bt:AA:BB:CC:DD:EE:FF", true);
        assert!(m.may_talk("bt:AA:BB:CC:DD:EE:FF").is_err());
        assert_eq!(
            Roles::parse(""),
            Roles::default(),
            "a fresh computer: every device talks"
        );
        // the same device at another speed or channel is the same device
        assert!(r.may_talk("/dev/ttyUSB0@115200").is_err());
        let bt = Roles::parse("listen = \"bt:AA:BB:CC:DD:EE:FF\"\n");
        assert!(
            bt.may_talk("bt:AA:BB:CC:DD:EE:FF#2").is_err() && bt.may_talk("/dev/ttyUSB1").is_ok()
        );
    }

    /// ICA-233's third review: a listen-only device is known by its port through a link, both ways: a by-id adapter
    /// whose link leads to a port set to listen only, and a port adapter whose by-id link is set to listen only (a port
    /// and a link made up in the temporary folder).
    #[test]
    fn a_listening_device_is_known_through_its_link() {
        let d = std::env::temp_dir().join(format!("icarus-roles-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let port = d.join("ttyUSB0");
        std::fs::write(&port, "").unwrap();
        let by_id = d.join("usb-made-up-adapter-if00-port0");
        std::os::unix::fs::symlink(&port, &by_id).unwrap();
        let other = d.join("ttyUSB1");
        std::fs::write(&other, "").unwrap();
        let by_port = Roles {
            listen: vec![format!("{}@115200", port.display())],
        };
        assert!(by_port
            .may_talk(&format!("{}@115200", by_id.display()))
            .is_err());
        assert!(by_port.may_talk(&other.display().to_string()).is_ok());
        let by_link = Roles {
            listen: vec![by_id.display().to_string()],
        };
        assert!(by_link
            .may_talk(&format!("{}@38400", port.display()))
            .is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
