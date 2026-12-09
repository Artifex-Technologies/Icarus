//! ICA-156: `icarus backup` through the command itself, in a home of the test's own: fixture files only (made up, no
//! vehicle's), nothing sent to any adapter.

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

struct Home(icarus_obd::TestDir);

impl Home {
    fn new(tag: &str) -> Home {
        let dir = icarus_obd::TestDir::new(&format!("backup-cli-{tag}"));
        Home(dir)
    }

    fn icarus(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_icarus"))
            .args(args)
            .env("HOME", self.0.path())
            .env("XDG_CONFIG_HOME", self.0.join("config"))
            .env("XDG_STATE_HOME", self.0.join("state"))
            .env("XDG_DATA_HOME", self.0.join("data"))
            .env_remove("ICARUS_ADAPTER")
            .env_remove("ICARUS_READ_ONLY")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let o = self.icarus(args);
        assert!(
            o.status.success(),
            "{args:?}: {}\n{}",
            text(&o.stdout),
            text(&o.stderr)
        );
        text(&o.stdout)
    }

    fn file(&self, name: &str, bytes: &[u8]) -> String {
        let p = self.0.join(name);
        std::fs::write(&p, bytes).unwrap();
        p.display().to_string()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn bytes(seed: u8, n: usize) -> Vec<u8> {
    (0..n)
        .map(|i| (i as u8).wrapping_mul(seed).wrapping_add(3))
        .collect()
}

const VIN: &str = icarus_obd::sim::VIN;

/// Import, show, export through the command: byte for byte, both calibration IDs kept, no VIN whole and no EEPROM hash in
/// anything printed or logged, and the EEPROM neither exported nor opened by `image id`.
#[test]
fn a_backup_goes_in_and_out_byte_for_byte_and_the_eeprom_stays_secret() {
    let h = Home::new("flow");
    let main = bytes(5, 2000);
    let eeprom = bytes(9, 300);
    let (m1, m2) = (h.file("m1.bin", &main), h.file("m2.bin", &main));
    let (e1, e2) = (h.file("e1.bin", &eeprom), h.file("e2.bin", &eeprom));
    let (m1p, m2p, e1p, e2p) = (
        format!("main={m1}"),
        format!("main={m2}"),
        format!("eeprom={e1}"),
        format!("eeprom={e2}"),
    );
    let said = h.ok(&[
        "backup",
        "import",
        "--tool",
        "fixture-tool",
        "--tool-version",
        "9.9",
        "--label",
        "spare-1",
        "--part-number",
        "89661-00000",
        "--main-cal-id",
        "TESTCAL000001",
        "--sub-cal-id",
        "TESTSUB000002",
        "--vin",
        VIN,
        &m1p,
        &m2p,
        &e1p,
        &e2p,
    ]);
    assert!(said.contains("spare-1: verified"), "{said}");
    assert!(said.contains("TESTCAL000001") && said.contains("TESTSUB000002"));
    let shown = h.ok(&["backup", "show", "spare-1"]);
    let listed = h.ok(&["backup", "list"]);
    let eeprom_sha = icarus_core::moddata::sha256_hex(&eeprom);
    for out in [&said, &shown, &listed] {
        assert!(!out.contains(VIN), "VIN whole: {out}");
        assert!(!out.contains(&eeprom_sha), "secret hash: {out}");
    }
    let out = h.0.join("exported.bin");
    h.ok(&[
        "backup",
        "export",
        "spare-1",
        "main",
        "--out",
        &out.display().to_string(),
    ]);
    assert_eq!(std::fs::read(&out).unwrap(), main);
    let o = h.icarus(&[
        "backup",
        "export",
        "spare-1",
        "eeprom",
        "--out",
        &h.0.join("e.bin").display().to_string(),
    ]);
    assert!(!o.status.success() && text(&o.stderr).contains("secret"));
    assert!(!h.0.join("e.bin").exists());
    // the secret part is not opened by the image reader, from the vault or as a copy
    let kept = h.0.join("Documents/Icarus/Backups/spare-1/eeprom-1.secret");
    for p in [kept.display().to_string(), e1.clone()] {
        let o = h.icarus(&["image", "id", &p]);
        assert!(
            !o.status.success() && text(&o.stderr).contains("secret"),
            "{p}"
        );
        assert!(!text(&o.stdout).contains("CRC"));
    }
    // no log of anything holds the VIN or the hashes
    let log = std::fs::read_to_string(h.0.join("state/icarus/actions.log")).unwrap_or_default();
    assert!(!log.contains(VIN) && !log.contains(&eeprom_sha), "{log}");
    // a differing second read leaves it unverified
    let mut other = main.clone();
    other[10] ^= 0x80;
    let o3 = h.file("m3.bin", &other);
    let said = h.ok(&[
        "backup",
        "import",
        "--tool",
        "fixture-tool",
        "--label",
        "spare-1",
        &format!("main={o3}"),
    ]);
    assert!(said.contains("UNVERIFIED"), "{said}");
}

/// An export's destination given relative, inside the repository the command runs in, in a folder that does not exist
/// yet, is refused as a repository's: judged from the folder the command runs in. Before, it was walked up to "" and
/// taken to be in no repository. (A vault under a relative HOME is the same check, `backup::outside_repo`; a test build's
/// HOME is always its own absolute one, so that case is tested in icarus-obd.)
#[test]
fn a_relative_destination_inside_a_repository_is_refused() {
    let h = Home::new("relative");
    let repo = h.0.join("repo");
    std::fs::create_dir_all(repo.join(".git")).unwrap();
    let main = bytes(7, 256);
    let (a, b) = (h.file("a.bin", &main), h.file("b.bin", &main));
    h.ok(&[
        "backup",
        "import",
        "--tool",
        "t",
        "--label",
        "x",
        &format!("main={a}"),
        &format!("main={b}"),
    ]);
    let o = Command::new(env!("CARGO_BIN_EXE_icarus"))
        .args(["backup", "export", "x", "main", "--out", "new-dir/x.bin"])
        .current_dir(&repo)
        .env("HOME", h.0.path())
        .env("XDG_CONFIG_HOME", h.0.join("config"))
        .env("XDG_STATE_HOME", h.0.join("state"))
        .env("XDG_DATA_HOME", h.0.join("data"))
        .env_remove("ICARUS_ADAPTER")
        .env_remove("ICARUS_READ_ONLY")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(
        !o.status.success() && text(&o.stderr).contains("git repository"),
        "{}",
        text(&o.stderr)
    );
    assert!(!repo.join("new-dir").exists());
}

/// Nothing is sent to an adapter: the command has no adapter option, and a vault inside a repository is not made.
#[test]
fn an_import_takes_no_adapter() {
    let h = Home::new("noadapter");
    let f = h.file("a.bin", &bytes(1, 64));
    let o = h.icarus(&[
        "backup",
        "import",
        "--tool",
        "t",
        "--label",
        "x",
        "--adapter",
        "sim",
        &format!("main={f}"),
    ]);
    assert!(!o.status.success() && text(&o.stderr).contains("unknown option"));
}

/// A repository check: no backup file is in this repository (the vault's `backup.toml`, a `.secret` part), and the
/// ignore file keeps them out.
#[test]
fn the_repository_holds_no_backup_files() {
    fn walk(d: &Path, found: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if matches!(name.as_str(), ".git" | "target" | ".claude" | "plans") {
                continue;
            }
            let t = e.file_type().unwrap();
            if t.is_dir() {
                walk(&p, found);
            } else if t.is_file()
                && (name == "backup.toml"
                    || name.ends_with(".secret")
                    || (name.starts_with("eeprom-") && name.ends_with(".bin")))
            {
                found.push(p);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut found = vec![];
    walk(&root, &mut found);
    assert!(found.is_empty(), "{found:?}");
    let ignore = std::fs::read_to_string(root.join(".gitignore")).unwrap();
    assert!(ignore.lines().any(|l| l == "*.secret") && ignore.lines().any(|l| l == "backup.toml"));
}
