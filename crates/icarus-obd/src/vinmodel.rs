//! The model a VIN names, worked out offline (ICA-296): `vin_models.txt` lists, by model year, which of a maker's codes in
//! positions 1-8 mean which model. A VIN no line fits, or that lines of two models fit, has no model here: never a guess.

const TABLE: &str = include_str!("../vin_models.txt");

/// One line of the table: pattern, model years, model.
fn lines() -> impl Iterator<Item = (&'static str, &'static str, &'static str)> {
    TABLE
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| {
            let mut p = l.splitn(3, ' ');
            Some((p.next()?, p.next()?, p.next()?.trim()))
        })
}

fn pattern_fits(pattern: &str, vin: &str) -> bool {
    pattern.len() == 8
        && vin.len() == 17
        && pattern
            .bytes()
            .zip(vin.bytes())
            .all(|(p, v)| p == b'*' || p == v)
}

/// Whether `year` is in a list such as `2009-2013,2015`.
fn year_fits(years: &str, year: u16) -> bool {
    years.split(',').any(|r| {
        let (a, b) = r.split_once('-').unwrap_or((r, r));
        matches!((a.parse::<u16>(), b.parse::<u16>()), (Ok(a), Ok(b)) if (a..=b).contains(&year))
    })
}

/// The model `vin` names for a vehicle of model year `year`, if the table knows it.
pub fn model(vin: &str, year: u16) -> Option<&'static str> {
    let vin = vin.trim().to_uppercase();
    let mut found = None;
    for (_, _, m) in lines().filter(|(p, y, _)| pattern_fits(p, &vin) && year_fits(y, year)) {
        match found {
            None => found = Some(m),
            Some(f) if f == m => {}
            Some(_) => return None,
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vin_names_its_model_by_year() {
        // made-up VINs: only positions 1-8 and the year matter
        assert_eq!(model("JF2SH00000X000000", 2009), Some("Forester"));
        assert_eq!(model("jf1sg00000X000000", 2005), Some("Forester"));
        assert_eq!(model("5TF0000N0HX000000", 2017), Some("Tacoma"));
        assert_eq!(model("5NPD00000DH000000", 2013), Some("Elantra"));
        assert_eq!(model("KMHT00000DU000000", 2013), Some("Veloster"));
        assert_eq!(model("JF2SH00000X000000", 1999), None, "not that year's");
        assert_eq!(model("ZZZZZ00000X000000", 2009), None);
        assert_eq!(model("JF2SH", 2009), None, "not a whole VIN");
        assert_eq!(model("", 2009), None);
    }

    #[test]
    fn every_line_can_be_read() {
        let mut n = 0;
        for l in TABLE.lines().filter(|l| !l.starts_with('#')) {
            let p: Vec<&str> = l.splitn(3, ' ').collect();
            assert!(p.len() == 3 && p[0].len() == 8 && !p[2].is_empty(), "{l}");
            assert!((1990..2040).any(|y| year_fits(p[1], y)), "{l}");
            n += 1;
        }
        assert!(n > 200, "{n} lines");
    }
}
