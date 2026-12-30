//! Icarus's core: ROM images, what their numbers mean (definitions) and the formulas between stored and real values. No
//! communication with a vehicle happens here (that is `icarus-obd`), so everything in this crate is safe to try on a file.

pub mod a2l;
pub mod block;
pub mod checksum;
pub mod copymap;
pub mod dbc;
pub mod def;
pub mod diag;
pub mod edit;
pub mod emissions;
pub mod expr;
pub mod guard;
pub mod history;
pub mod hunt;
pub mod identity;
pub mod mapunits;
pub mod moddata;
pub mod platform;
pub mod review;
pub mod rom;
pub mod romxml;
pub mod sidecar;
pub mod table;
pub mod tasks;
pub mod tires;
pub mod version;
pub mod winols;
pub mod xdf;

/// A test's own scratch folder in the system's temporary folder, made empty when made and removed when dropped (so a
/// test that fails removes it too). ICA-240: tests used to leave theirs behind.
#[cfg(test)]
#[derive(Debug)]
pub(crate) struct TestDir(std::path::PathBuf);

#[cfg(test)]
impl TestDir {
    /// `icarus-{tag}-{process}-{count}` in the temporary folder: tests run side by side, each with its own.
    pub(crate) fn new(tag: &str) -> TestDir {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!("icarus-{tag}-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("a test's scratch folder");
        TestDir(d)
    }
}

#[cfg(test)]
impl std::ops::Deref for TestDir {
    type Target = std::path::Path;
    fn deref(&self) -> &std::path::Path {
        &self.0
    }
}

#[cfg(test)]
impl AsRef<std::path::Path> for TestDir {
    fn as_ref(&self) -> &std::path::Path {
        &self.0
    }
}

#[cfg(test)]
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
