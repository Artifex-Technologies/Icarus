//! `icarus garage export` and `import`: a vehicle's folder taken to another computer (ICA-217, `icarus_obd::garage_move`).

use crate::parse_args_with;
use icarus_obd::garage_move::{self, encrypted};
use icarus_obd::vin;
use std::path::Path;

/// The first line of the file a passphrase is kept in, or what I type, unseen. `twice`: asked for again, for a new one.
fn passphrase(file: Option<&str>, twice: bool) -> Result<String, String> {
    if let Some(f) = file {
        let text = std::fs::read_to_string(f).map_err(|e| format!("{f}: {e}"))?;
        return Ok(text.lines().next().unwrap_or("").to_string());
    }
    let p = garage_move::ask_unseen("Passphrase: ")?;
    if twice && garage_move::ask_unseen("The same again: ")? != p {
        return Err("the two are not the same: nothing was written".into());
    }
    Ok(p)
}

fn mb(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1e6)
}

pub fn cmd_export(rest: &[String]) -> Result<(), String> {
    let a = parse_args_with(rest, &["passphrase-file"], &["--encrypt"])?;
    let [v, file] = a.pos.as_slice() else {
        return Err(
            "usage: icarus garage export VIN FILE [--encrypt | --passphrase-file FILE]".into(),
        );
    };
    let i = vin::decode(v)?;
    let out = Path::new(file);
    if out.symlink_metadata().is_ok() {
        return Err(format!("{file} is there already: nothing was written"));
    }
    let pass = match (a.opt("passphrase-file"), a.opt("encrypt")) {
        (None, None) => None,
        (f, _) => Some(passphrase(f, true)?),
    };
    let done = garage_move::export(&i.vin, out, pass.as_deref())?;
    println!("{file}: {} files, {}.", done.files, mb(done.bytes));
    for l in &done.left_out {
        println!("  left out: {l}");
    }
    println!("Module backups are not in it; they stay in this computer's backup vault.");
    if pass.is_some() {
        println!(
            "It is encrypted. Without the passphrase nobody can open it, and it cannot be recovered."
        );
    } else {
        println!(
            "It is NOT encrypted: whoever has it can read the VIN, and where I drove if a recording holds positions. \
             --encrypt asks for a passphrase."
        );
    }
    Ok(())
}

pub fn cmd_import(rest: &[String]) -> Result<(), String> {
    let a = parse_args_with(rest, &["passphrase-file"], &["--keep-mine"])?;
    let [file] = a.pos.as_slice() else {
        return Err(
            "usage: icarus garage import FILE [--passphrase-file FILE] [--keep-mine]".into(),
        );
    };
    let bytes = garage_move::read(Path::new(file))?;
    let pass = if encrypted(&bytes) {
        Some(passphrase(a.opt("passphrase-file"), false)?)
    } else {
        None
    };
    let done = garage_move::import(&bytes, pass.as_deref(), a.opt("keep-mine").is_some())?;
    println!(
        "{}: {} files brought in, {} here already.",
        done.dir.display(),
        done.new,
        done.same
    );
    for k in &done.kept {
        println!("  kept mine: {k}");
    }
    if done.about.read_only {
        println!("Its Read-Only switch is on, as it was there.");
    }
    Ok(())
}
