//! ICA-283: `icarus backup read` through the command itself, on the simulated bench ECM, in a home of the test's own.

use std::path::PathBuf;
use std::process::{Command, Output};

struct Home(PathBuf);

impl Home {
    fn new(tag: &str) -> Home {
        let d = std::env::temp_dir().join(format!("icarus-memread-{}-{tag}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        Home(d)
    }
    fn read(&self, vault: &str, adapter: &str, more: &[&str]) -> (Output, String) {
        let vault = self.0.join(vault);
        let o = Command::new(env!("CARGO_BIN_EXE_icarus"))
            .args(["backup", "read", "--label", "spare", "--size", "64"])
            .args(["--vault", vault.to_str().unwrap(), "--adapter", adapter])
            .args(more)
            .env("HOME", &self.0)
            .env("XDG_CONFIG_HOME", self.0.join("config"))
            .env("XDG_STATE_HOME", self.0.join("state"))
            .env("XDG_DATA_HOME", self.0.join("data"))
            .env_remove("ICARUS_ADAPTER")
            .env_remove("ICARUS_READ_ONLY")
            .output()
            .unwrap();
        let said = format!(
            "{}{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
        (o, said)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const BENCH: &str = "sim:bench:obdlink,memory=64";

#[test]
fn both_reads_are_kept_and_shown_without_the_vin() {
    let h = Home::new("kept");
    let (o, said) = h.read("vault", BENCH, &[]);
    assert!(o.status.success(), "{said}");
    assert!(said.contains("both are the same"), "{said}");
    assert!(!said.contains("5TFICARUSBENCH001"), "{said}");
    let folder = h.0.join("vault/spare");
    let one = std::fs::read(folder.join("main-1.bin")).unwrap();
    assert_eq!(one.len(), 65536);
    assert_eq!(one, std::fs::read(folder.join("main-2.bin")).unwrap());
    let (o, said) = h.read("vault", BENCH, &["--module", "transmission"]);
    assert!(o.status.success(), "{said}");
    assert!(folder.join("sub-1.bin").exists());
}

#[test]
fn it_is_refused_read_only_as_a_guest_and_into_the_real_vault() {
    let h = Home::new("refused");
    for more in [&["--guest"][..], &["--read-only"]] {
        let (o, said) = h.read("vault", BENCH, more);
        assert!(!o.status.success(), "{more:?}: {said}");
    }
    let (o, said) = h.read("Documents/Icarus/Backups", BENCH, &[]);
    assert!(
        !o.status.success() && said.contains("--vault DIR"),
        "{said}"
    );
    // a plain ELM327, and an ECM whose memory does not read
    for adapter in ["sim:bench:memory=64", "sim:bench:obdlink"] {
        let (o, said) = h.read("vault", adapter, &[]);
        assert!(!o.status.success(), "{adapter}: {said}");
    }
    assert!(!h.0.join("vault").exists());
    assert!(!h.0.join("Documents/Icarus/Backups/spare").exists());
}
