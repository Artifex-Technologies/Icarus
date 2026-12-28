//! Getting OBDb's signal sets (github.com/OBDb, CC BY-SA 4.0) for a make and model (ICA-298): which of its repositories
//! has them, and the file, fetched with curl over HTTPS. Only the make and model are in the request, never a VIN. The file
//! is imported like one downloaded by hand (`icarus import obdb`), with the same gates.

/// A set as OBDb has it.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    /// The repository: `Subaru-Forester`, or `Subaru` for the whole make.
    pub repo: String,
    pub text: String,
}

/// The repository for a make and model as I say them ("Ford", "F-150" is `Ford-F-150`): letters, digits and dashes only.
pub fn repo(make: &str, model: Option<&str>) -> Result<String, String> {
    let words = [Some(make), model]
        .into_iter()
        .flatten()
        .flat_map(str::split_whitespace)
        .collect::<Vec<_>>()
        .join("-");
    let ok = |c: char| c.is_ascii_alphanumeric() || c == '-';
    if words.is_empty() || words.len() > 60 || words.starts_with('-') || !words.chars().all(ok) {
        return Err(format!(
            "{words:?} is not a make and model as OBDb names them (letters, digits and dashes: Toyota Tacoma)"
        ));
    }
    Ok(words)
}

/// The path of a repository's set for every year, which also names the vehicle to the importer.
pub fn path(repo: &str) -> String {
    format!("{repo}/signalsets/v3/default.json")
}

/// The make as OBDb names it for a VIN, by its first characters; None for one not listed here.
pub fn make_of(vin: &str) -> Option<&'static str> {
    const MAKES: &[(&str, &str)] = &[
        ("JTH", "Lexus"),
        ("JTJ", "Lexus"),
        ("2T2", "Lexus"),
        ("58A", "Lexus"),
        ("JT", "Toyota"),
        ("2T", "Toyota"),
        ("3T", "Toyota"),
        ("4T", "Toyota"),
        ("5T", "Toyota"),
        ("JF", "Subaru"),
        ("4S3", "Subaru"),
        ("4S4", "Subaru"),
        ("KM", "Hyundai"),
        ("5NP", "Hyundai"),
        ("5NM", "Hyundai"),
        ("KN", "Kia"),
        ("5XY", "Kia"),
        ("5XX", "Kia"),
        ("YV1", "Volvo"),
        ("YV4", "Volvo"),
        ("1FA", "Ford"),
        ("1FM", "Ford"),
        ("1FT", "Ford"),
        ("WAU", "Audi"),
        ("WA1", "Audi"),
        ("WP0", "Porsche"),
        ("WP1", "Porsche"),
        ("WVW", "Volkswagen"),
        ("3VW", "Volkswagen"),
    ];
    let v = vin.trim().to_uppercase();
    MAKES
        .iter()
        .filter(|(w, _)| v.starts_with(w))
        .max_by_key(|(w, _)| w.len())
        .map(|(_, m)| *m)
}

/// The model's own set, else (with `or_make`) the whole make's. `fetch` answers None for a repository that is not there.
pub fn find(
    make: &str,
    model: Option<&str>,
    or_make: bool,
    fetch: &dyn Fn(&str) -> Result<Option<String>, String>,
) -> Result<Found, String> {
    let mut tries = vec![repo(make, model)?];
    if or_make && model.is_some() {
        tries.push(repo(make, None)?);
    }
    for r in &tries {
        if let Some(text) = fetch(r)? {
            return Ok(Found {
                repo: r.clone(),
                text,
            });
        }
    }
    Err(format!(
        "OBDb has no set named {} (github.com/OBDb lists them; the make alone gets the make's own)",
        tries.join(" or ")
    ))
}

/// The set file of `repo` from GitHub, None when there is none.
pub fn fetch(repo: &str) -> Result<Option<String>, String> {
    let url = format!(
        "https://raw.githubusercontent.com/OBDb/{}",
        path(repo).replacen('/', "/HEAD/", 1)
    );
    let out = std::process::Command::new("curl")
        .args(["-sS", "--max-time", "30", "--max-filesize", "20000000"])
        .args(["--proto", "=https", "-A", "Icarus vehicle tool"])
        .args(["-w", "\n%{http_code}", &url])
        .output()
        .map_err(|e| format!("curl: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "GitHub could not be reached: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let all = String::from_utf8(out.stdout).map_err(|_| "OBDb's file is not text")?;
    answered(&all)
}

/// curl's output: the file, then the HTTP status on a line of its own.
fn answered(all: &str) -> Result<Option<String>, String> {
    match all.rsplit_once('\n') {
        Some((text, "200")) => Ok(Some(text.to_string())),
        Some((_, "404")) => Ok(None),
        other => Err(format!(
            "GitHub answered {}",
            other.map_or("nothing", |(_, code)| code)
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_make_and_model_name_a_repository() {
        assert_eq!(repo("Ford", Some("F-150")).unwrap(), "Ford-F-150");
        assert_eq!(repo("Land Rover", None).unwrap(), "Land-Rover");
        assert_eq!(
            repo("Hyundai", Some("Santa Fe")).unwrap(),
            "Hyundai-Santa-Fe"
        );
        for bad in ["", "../x", "a/b", "a?b", "-x", ".schemas"] {
            assert!(repo(bad, None).is_err(), "{bad}");
        }
        assert_eq!(path("Toyota"), "Toyota/signalsets/v3/default.json");
    }

    #[test]
    fn the_make_comes_from_the_vins_first_characters() {
        assert_eq!(make_of("JF2SH00000X000000"), Some("Subaru"));
        assert_eq!(make_of("JTH00000000000000"), Some("Lexus"));
        assert_eq!(make_of("5TF00000000000000"), Some("Toyota"));
        assert_eq!(make_of("5XY00000000000000"), Some("Kia"));
        assert_eq!(make_of("ZZZ00000000000000"), None);
    }

    #[test]
    fn the_models_set_comes_first_then_the_makes() {
        let has = |names: &'static [&'static str]| {
            move |r: &str| Ok(names.contains(&r).then(|| "{}".to_string()))
        };
        let both = has(&["Toy-Truck", "Toy"]);
        let wide = has(&["Toy"]);
        let repo_of = |f: Found| f.repo;
        assert_eq!(
            find("Toy", Some("Truck"), true, &both).map(repo_of),
            Ok("Toy-Truck".into())
        );
        assert_eq!(
            find("Toy", Some("Truck"), true, &wide).map(repo_of),
            Ok("Toy".into())
        );
        let e = find("Toy", Some("Truck"), false, &wide).unwrap_err();
        assert!(e.contains("no set named Toy-Truck"), "{e}");
        let offline = |_: &str| Err("GitHub could not be reached: no network".to_string());
        assert!(find("Toy", None, true, &offline)
            .unwrap_err()
            .contains("no network"));
    }

    #[test]
    fn githubs_answer_is_read_by_its_status() {
        assert_eq!(answered("{\"a\":1}\n200"), Ok(Some("{\"a\":1}".into())));
        assert_eq!(answered("404: Not Found\n404"), Ok(None));
        assert!(answered("\n500").unwrap_err().contains("500"));
        assert!(answered("").is_err());
    }
}
