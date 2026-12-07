//! ICA-149 through the command itself: `icarus find` and `icarus find-maps` on small images written for the test, in a
//! home of the test's own (removed after). Nothing of the real home is read or written.

use std::path::{Path, PathBuf};
use std::process::Command;

struct Home(PathBuf);

impl Home {
    fn new(tag: &str) -> Home {
        let dir = std::env::temp_dir().join(format!("icarus-hunt-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Home(dir)
    }
    fn path(&self) -> &Path {
        &self.0
    }
    fn run(&self, args: &[&str]) -> (bool, String, String) {
        let o = Command::new(env!("CARGO_BIN_EXE_icarus"))
            .args(args)
            .current_dir(self.path())
            .env("HOME", self.path())
            .env("XDG_CONFIG_HOME", self.path().join("config"))
            .env("XDG_STATE_HOME", self.path().join("state"))
            .env("XDG_DATA_HOME", self.path().join("data"))
            .env_remove("ICARUS_ADAPTER")
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        (
            o.status.success(),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn filler(n: usize) -> Vec<u8> {
    let mut s = 0x1234_5679u32;
    (0..n)
        .map(|_| {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            (s >> 11) as u8
        })
        .collect()
}

/// A table of big-endian 16-bit numbers: 5 columns, 4 rows, at `at`.
fn plant(img: &mut [u8], at: usize) {
    let mut p = at;
    let mut put = |v: u16| {
        img[p..p + 2].copy_from_slice(&v.to_be_bytes());
        p += 2;
    };
    for v in [800, 1600, 2400, 3200, 4000, 10, 20, 30, 40] {
        put(v);
    }
    for r in 0..4u16 {
        for c in 0..5u16 {
            put(5000 + r * 40 + c * 25);
        }
    }
}

#[test]
fn find_and_find_maps_on_written_images() {
    let h = Home::new("cli");
    let mut img = filler(4096);
    plant(&mut img, 0x200);
    let table = img[0x200 + 18..0x200 + 18 + 40].to_vec();
    img[0x900..0x900 + 40].copy_from_slice(&table);
    std::fs::write(h.path().join("a.bin"), &img).unwrap();

    // a run of numbers, in the byte order asked
    let (ok, out, _) = h.run(&[
        "find", "a.bin", "800", "1600", "0x960", "--cell", "u16", "--be",
    ]);
    assert!(ok);
    assert!(out.contains("1 match") && out.contains("0x200"), "{out}");
    let (_, out, _) = h.run(&[
        "find", "a.bin", "800", "1600", "2400", "--cell", "u16", "--le",
    ]);
    assert!(out.starts_with("0 matches"), "{out}");
    // copies of the cells block
    let (ok, out, _) = h.run(&["find", "a.bin", "--copies", "0x212:40"]);
    assert!(
        ok && out.contains("1 copy") && out.contains("0x900"),
        "{out}"
    );

    // candidates, and a new XDF of them
    let (ok, out, err) = h.run(&["find-maps", "a.bin", "--xdf", "c.xdf"]);
    assert!(ok, "{err}");
    assert!(out.contains("0x212: 4x5 u16 big-endian"), "{out}");
    let (ok, _, err) = h.run(&["find-maps", "a.bin", "--xdf", "c.xdf"]);
    assert!(!ok && err.contains("already there"), "{err}");
    assert_eq!(std::fs::read(h.path().join("a.bin")).unwrap(), img);
    let (ok, out, _) = h.run(&["def", "c.xdf", "--find", "Candidate"]);
    assert!(ok && out.contains("Candidate 0x212"), "{out}");

    // a value the cell cannot hold is refused, not searched as another number
    let (ok, _, err) = h.run(&["find", "a.bin", "70000", "--cell", "u16"]);
    assert!(!ok && err.contains("70000") && err.contains("u16"), "{err}");
    let (ok, _, err) = h.run(&["find", "a.bin", "-1", "--cell", "u8"]);
    assert!(!ok && err.contains("-1"), "{err}");

    // what a tune changed
    let mut tuned = img.clone();
    tuned[0x213] = tuned[0x213].wrapping_add(3);
    tuned[0xF00] ^= 0x55;
    std::fs::write(h.path().join("b.bin"), &tuned).unwrap();
    let (ok, out, _) = h.run(&["find-maps", "a.bin", "--vs", "b.bin"]);
    assert!(ok);
    assert!(
        out.contains("0x212: 4x5") && out.contains("run 0xF00..0xF01"),
        "{out}"
    );

    // the same proposal saved as a new XDF: only the table the tune changed
    let (ok, out, err) = h.run(&["find-maps", "a.bin", "--vs", "b.bin", "--xdf", "d.xdf"]);
    assert!(ok, "{err}");
    assert!(out.contains("Wrote d.xdf: 1 candidate"), "{out}");
    let (ok, out, _) = h.run(&["def", "d.xdf", "--find", "Candidate"]);
    assert!(
        ok && out.matches("Candidate 0x").count() == 1 && out.contains("Candidate 0x212"),
        "{out}"
    );
}
