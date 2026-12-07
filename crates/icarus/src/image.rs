//! `icarus image` (ICA-143): what an image says it is (`image id`: size, CRC-32, runs shaped like calibration IDs and
//! Toyota part numbers, the ECU family when certain) and whether it is a vehicle's own calibration, and each vehicle
//! folder's images with the calibration IDs in them (`image list`). Files are only read: nothing is written, and no
//! vehicle is asked anything.

use crate::parse_args;
use icarus_core::identity;
use icarus_obd::imageid;

const USAGE: &str = "usage: icarus image id IMAGE.bin [--vehicle VIN]
       icarus image list [VIN]";

pub fn cmd_image(a: &[String]) -> Result<(), String> {
    match a.first().map(String::as_str) {
        Some("id") => cmd_id(&a[1..]),
        Some("list") => cmd_list(&a[1..]),
        _ => Err(USAGE.into()),
    }
}

/// `icarus image id IMAGE.bin [--vehicle VIN]`.
fn cmd_id(a: &[String]) -> Result<(), String> {
    let args = parse_args(a, &["vehicle"])?;
    let [path] = args.pos.as_slice() else {
        return Err(USAGE.into());
    };
    let path = std::path::Path::new(path);
    // a backup's secret part (ICA-156) is never opened
    icarus_obd::backup::refuse_secret(path)?;
    // the VIN checked before the file is read; without one, the vehicle whose folder holds the image
    let vehicle = match args.opt("vehicle") {
        Some(v) => Some(imageid::by_vin(v)?),
        None => imageid::owner_of(path),
    };
    let bytes = identity::read(path)?;
    for l in identity::identify(&bytes).lines() {
        println!("{l}");
    }
    match vehicle {
        Some(v) => println!(
            "Judged against {}: {}",
            v.name(),
            v.judge(&bytes)?.words()
        ),
        None => println!(
            "Whose it is: --vehicle VIN looks for that vehicle's calibration IDs in it (icarus garage calibrations VIN \
             lists them); an image in a vehicle's OEM tunes or Custom tunes is judged against that vehicle"
        ),
    }
    Ok(())
}

/// `icarus image list [VIN]`.
fn cmd_list(a: &[String]) -> Result<(), String> {
    let args = parse_args(a, &[])?;
    let vin = match args.pos.as_slice() {
        [] => None,
        [v] => Some(v.as_str()),
        _ => return Err(USAGE.into()),
    };
    let all = imageid::list(vin)?;
    if all.is_empty() {
        println!("No vehicle folders in the garage yet (each vehicle connected gets one).");
        return Ok(());
    }
    for v in all {
        match &v.name {
            Some(n) => println!("{} ({n})", v.vin),
            None => println!("{}", v.vin),
        }
        if let Err(e) = &v.calibrations {
            println!("  its calibrations did not read, so whose each image is is not said: {e}");
        }
        if v.images.is_empty() {
            println!(
                "  no images in {} (OEM tunes, Custom tunes)",
                v.dir.display()
            );
        }
        for l in &v.images {
            match &l.read {
                Ok((id, judged)) => {
                    let ids = if id.calibration_ids.is_empty() {
                        "no run shaped like a calibration ID".to_string()
                    } else {
                        let shown: Vec<String> = id
                            .calibration_ids
                            .iter()
                            .map(|r| format!("{} at 0x{:X}", r.text, r.offset))
                            .collect();
                        let more = id.calibration_id_count - id.calibration_ids.len();
                        format!(
                            "calibration IDs {}{}",
                            shown.join(", "),
                            if more > 0 {
                                format!(" (and {more} more)")
                            } else {
                                String::new()
                            }
                        )
                    };
                    println!(
                        "  {}/{}: {} bytes, CRC-32 {:08X}; {ids}",
                        l.folder, l.name, id.size, id.crc32
                    );
                    if v.calibrations.is_ok() {
                        println!("    {}", judged.words());
                    }
                }
                Err(e) => println!("  {}/{}: not read: {e}", l.folder, l.name),
            }
        }
    }
    Ok(())
}
