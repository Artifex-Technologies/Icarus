//! Getting OBDb's signal sets (github.com/OBDb, CC BY-SA 4.0) for a make and model (ICA-298): which of its repositories
//! has them, and the file, fetched with curl over HTTPS. Only the make and model are in the request, never a VIN. The file
//! is imported like one downloaded by hand (`icarus import obdb`), with the same gates.

use crate::moddata::{self, Loaded};
use crate::vehicles::Profile;
use icarus_core::moddata::obdb;
use std::path::{Path, PathBuf};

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

/// The make as OBDb names it for a VIN: by NHTSA's rules (`vinmodel`), else by its first characters, which also covers makes
/// not sold in the US; None for one neither knows.
pub fn make_of(vin: &str) -> Option<&'static str> {
    if let Some(m) = crate::vinmodel::make(vin) {
        return Some(m);
    }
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
        ("VF1", "Renault"),
        ("VF3", "Peugeot"),
        ("VF7", "Citroen"),
        ("TMB", "Skoda"),
        ("VSS", "Seat"),
        ("UU1", "Dacia"),
        ("W0L", "VauxhallOpel"),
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
    let tries = if or_make {
        repo(make, None)?;
        names(make, model)
    } else {
        vec![repo(make, model)?]
    };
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

/// Where OBDb's files are kept as they were downloaded, for reading without the internet: `~/.local/share/icarus/obdb`
/// (`XDG_DATA_HOME`). They stay OBDb's files under their own license; nothing in them is of a vehicle I read.
pub fn dir() -> Option<PathBuf> {
    crate::env("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(PathBuf::from(crate::env("HOME")?).join(".local/share")))
        .map(|p| p.join("icarus").join("obdb"))
}

/// The kept file of `repo`, its name matched without regard to letter case.
fn kept(dir: &Path, repo: &str) -> Option<(String, PathBuf)> {
    std::fs::read_dir(dir).ok()?.flatten().find_map(|f| {
        let name = f.file_name().to_string_lossy().into_owned();
        let stem = name.strip_suffix(".json")?;
        stem.eq_ignore_ascii_case(repo)
            .then(|| (stem.to_string(), f.path()))
    })
}

/// Whether `text` is one of OBDb's set files.
fn is_set(text: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(text)
        .is_ok_and(|v| v.get("commands").is_some_and(|c| c.is_array()))
}

/// Keeps a downloaded file in `dir`, whole or not at all.
pub fn keep(dir: &Path, found: &Found) -> Result<(), String> {
    crate::guest::writes("a file of OBDb's")?;
    if !is_set(&found.text) {
        return Err(format!("{} is not a set file of OBDb's", found.repo));
    }
    let e = |x: std::io::Error| format!("{}: {x}", dir.display());
    std::fs::create_dir_all(dir).map_err(e)?;
    let part = dir.join(format!("{}.part", found.repo));
    std::fs::write(&part, &found.text).map_err(e)?;
    std::fs::rename(&part, dir.join(format!("{}.json", found.repo))).map_err(e)
}

/// The repositories that may have a vehicle's set, best first: make and OBDb's name for the model where it has another
/// (`vinmodel::other_name`), the model, the model with fewer of its last words ("Tacoma TRD Sport" is OBDb's Tacoma), the
/// whole make.
fn names(make: &str, model: Option<&str>) -> Vec<String> {
    let model = model.unwrap_or("");
    let words: Vec<&str> = model.split_whitespace().collect();
    crate::vinmodel::other_name(model)
        .into_iter()
        .chain((0..=words.len()).rev().map(|n| words[..n].join(" ")))
        .filter_map(|m| repo(make, Some(&m)).ok())
        .collect()
}

/// The set kept in `dir` that fits a vehicle, read in memory: nothing is written, so a guest's vehicle can use it. `make`
/// is OBDb's word (`make_of`), `profile` the vehicle profile it is for.
pub fn stored(
    dir: &Path,
    make: &str,
    model: Option<&str>,
    profile: &str,
    profiles: &[Profile],
) -> Result<Option<Loaded>, String> {
    let Some((repo_name, file)) = names(make, model).iter().find_map(|r| kept(dir, r)) else {
        return Ok(None);
    };
    let text = std::fs::read_to_string(&file).map_err(|x| format!("{}: {x}", file.display()))?;
    let whole = repo_name.eq_ignore_ascii_case(&repo(make, None)?);
    let imp = obdb::parse(
        &text,
        &obdb::Options {
            path: path(&repo_name),
            name: whole.then(|| format!("{}-all", repo_name.to_lowercase())),
            make: Some(profile.to_string()),
            today: String::new(),
        },
    )?;
    moddata::from_import(imp, format!("{} (kept)", file.display()), profiles).map(Some)
}

/// Adds the set kept from OBDb that fits this vehicle to `sets`, where none of them is for its model: the kept one of the
/// model, or of the whole make when there is no set for that either. A set already there under its name comes first.
/// Returns why a kept file could not be used, if so.
pub fn add_stored(
    sets: &mut Vec<Loaded>,
    dir: Option<&Path>,
    profiles: &[Profile],
    profile: Option<&str>,
    year: Option<u16>,
    model: Option<&str>,
    vin: Option<&str>,
) -> Option<String> {
    let (dir, profile, vin) = (dir?, profile?, vin?);
    if vin == crate::sim::VIN {
        return None;
    }
    let fit = moddata::sets_for(sets, Some(profile), year, model, Some(vin));
    if fit.iter().any(|s| !s.set.models.is_empty()) {
        return None;
    }
    let have_make = !fit.is_empty();
    match stored(dir, make_of(vin)?, model, profile, profiles) {
        Ok(Some(s))
            if !(have_make && s.set.models.is_empty())
                && !sets.iter().any(|o| o.set.name == s.set.name) =>
        {
            sets.push(s);
            moddata::share_key_fence(sets);
            None
        }
        Ok(_) => None,
        Err(e) => Some(format!("a set kept from OBDb was left out: {e}")),
    }
}

/// Every vehicle repository of OBDb's, from GitHub's list of them.
fn list() -> Result<Vec<String>, String> {
    let mut all = Vec::new();
    for page in 1..=30 {
        let url = format!("https://api.github.com/orgs/OBDb/repos?per_page=100&page={page}");
        let text = curl(&url)?.ok_or("GitHub has no list of OBDb's repositories")?;
        let names = listed(&text)?;
        if names.is_empty() {
            break;
        }
        all.extend(names);
    }
    Ok(all)
}

/// The names in one page of GitHub's list; those that are not a vehicle's (`.schemas`, the standard's own set) come out
/// empty and are dropped later, so that a page of only those does not end the list.
fn listed(text: &str) -> Result<Vec<String>, String> {
    let v: serde_json::Value =
        serde_json::from_str(text).map_err(|_| "GitHub's list cannot be read")?;
    Ok(v.as_array()
        .ok_or("GitHub's list cannot be read")?
        .iter()
        .filter_map(|r| r.get("name")?.as_str())
        .map(|n| match repo(n, None) {
            Ok(r) if r != "SAEJ1979" => r,
            _ => String::new(),
        })
        .collect())
}

/// Downloads every set of OBDb's into `dir` (a few minutes at most): how many are kept, and how many repositories gave
/// none (some are still empty). Nothing of any vehicle is sent.
pub fn get_all(dir: &Path) -> Result<(usize, usize), String> {
    crate::guest::writes("OBDb's files")?;
    let repos: Vec<String> = list()?.into_iter().filter(|r| !r.is_empty()).collect();
    let e = |x: std::io::Error| format!("{}: {x}", dir.display());
    let part = dir.join("part");
    std::fs::create_dir_all(&part).map_err(e)?;
    let config: String = repos
        .iter()
        .map(|r| {
            format!(
                "url = \"{}\"\noutput = \"{}\"\n",
                url(r),
                part.join(format!("{r}.json"))
                    .display()
                    .to_string()
                    .replace('\\', "/")
            )
        })
        .collect();
    let list_file = part.join("list.curl");
    std::fs::write(&list_file, config).map_err(e)?;
    // a repository without a set gives 404 and curl a failure at the end: what came is counted instead
    let out = std::process::Command::new("curl")
        .args(["-sS", "--fail", "--parallel", "--parallel-max", "8"])
        .args(["--max-time", "60", "--max-filesize", "20000000"])
        .args(["--proto", "=https", "-A", "Icarus vehicle tool", "-K"])
        .arg(&list_file)
        .output()
        .map_err(|e| format!("curl: {e}"))?;
    let mut n = 0;
    for r in &repos {
        let p = part.join(format!("{r}.json"));
        if std::fs::read_to_string(&p).is_ok_and(|t| is_set(&t)) {
            std::fs::rename(&p, dir.join(format!("{r}.json"))).map_err(e)?;
            n += 1;
        }
    }
    std::fs::remove_dir_all(&part).map_err(e)?;
    if n == 0 {
        return Err(format!(
            "nothing came from GitHub: {}",
            String::from_utf8_lossy(&out.stderr)
                .lines()
                .next()
                .unwrap_or("no reason given")
        ));
    }
    Ok((n, repos.len() - n))
}

fn url(repo: &str) -> String {
    format!(
        "https://raw.githubusercontent.com/OBDb/{}",
        path(repo).replacen('/', "/HEAD/", 1)
    )
}

/// The set file of `repo` from GitHub, None when there is none.
pub fn fetch(repo: &str) -> Result<Option<String>, String> {
    curl(&url(repo))
}

/// `fetch`, or the file kept in `dir` when GitHub cannot be reached.
pub fn fetch_or_kept(dir: Option<&Path>, repo: &str) -> Result<Option<String>, String> {
    fetch(repo).or_else(|why| {
        dir.and_then(|d| kept(d, repo))
            .and_then(|(_, p)| std::fs::read_to_string(p).ok())
            .map(Some)
            .ok_or(why)
    })
}

/// What an address answers, None for 404.
fn curl(url: &str) -> Result<Option<String>, String> {
    let out = std::process::Command::new("curl")
        .args(["-sS", "--max-time", "30", "--max-filesize", "20000000"])
        .args(["--proto", "=https", "-A", "Icarus vehicle tool"])
        .args(["-w", "\n%{http_code}", url])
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
    fn a_test_never_looks_in_the_real_home() {
        assert!(dir().unwrap().starts_with(crate::test_home()));
    }

    #[test]
    fn the_make_comes_from_the_vins_first_characters() {
        assert_eq!(make_of("JF2SH00000X000000"), Some("Subaru"));
        assert_eq!(make_of("JTH00000000000000"), Some("Lexus"));
        assert_eq!(make_of("5TF00000000000000"), Some("Toyota"));
        assert_eq!(make_of("5XY00000000000000"), Some("Kia"));
        assert_eq!(make_of("ZZZ00000000000000"), None);
        // NHTSA's rules first; a VIN from another market has the maker's code alone
        assert_eq!(make_of("KMHGN4JE0JU000000"), Some("Genesis"));
        assert_eq!(make_of("KMHZZZZZ0ZU000000"), Some("Hyundai"));
        assert_eq!(make_of("TMBZZZ000Z0000000"), Some("Skoda"));
        assert_eq!(make_of(crate::sim::GM_VIN), None, "a simulated car");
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
        let other = has(&["Toy-3-Series", "Toy"]);
        assert_eq!(
            find("Toy", Some("328i"), true, &other).map(repo_of),
            Ok("Toy-3-Series".into())
        );
        assert_eq!(
            find("Toy", Some("Truck & Co"), true, &both).map(repo_of),
            Ok("Toy-Truck".into()),
            "a name no repository can have is no error"
        );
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

    const SET: &str = r#"{"commands": [{"hdr": "7E0", "rax": "7E8", "cmd": {"22": "4A01"}, "freq": 1,
        "signals": [{"id": "TOY_T", "name": "Toy temperature", "fmt": {"len": 8, "add": -40, "unit": "celsius"}}]}]}"#;

    fn found(repo: &str) -> Found {
        Found {
            repo: repo.into(),
            text: SET.into(),
        }
    }

    #[test]
    fn a_kept_file_fits_a_vehicle_without_being_written_again() {
        let dir = std::env::temp_dir().join(format!("icarus-obdb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (profiles, _) = crate::vehicles::load(None);
        let vin = "JF2SH00000X000000";
        let add = |sets: &mut Vec<Loaded>, model: Option<&str>| {
            add_stored(
                sets,
                Some(&dir),
                &profiles,
                Some("subaru"),
                Some(2009),
                model,
                Some(vin),
            )
        };
        let mut sets = Vec::new();
        assert_eq!(add(&mut sets, Some("Forester")), None);
        assert!(sets.is_empty(), "nothing kept yet");
        keep(&dir, &found("Subaru")).unwrap();
        keep(&dir, &found("Subaru-Forester")).unwrap();
        let before = std::fs::read_dir(&dir).unwrap().count();
        assert_eq!(add(&mut sets, Some("Forester XT")), None);
        assert_eq!(sets.len(), 1);
        assert_eq!(sets[0].set.name, "subaru-forester");
        assert_eq!(sets[0].set.make, "subaru");
        assert!(sets[0].modules.iter().any(|m| !m.requests.is_empty()));
        let fit = moddata::sets_for(
            &sets,
            Some("subaru"),
            Some(2009),
            Some("Forester XT"),
            Some(vin),
        );
        assert_eq!(fit.len(), 1);
        // a set for the model is there: nothing is added
        add(&mut sets, Some("Forester XT"));
        assert_eq!(sets.len(), 1);
        // another model, or none known, gets the make's
        for model in [Some("Outback"), None] {
            let mut sets = Vec::new();
            add(&mut sets, model);
            assert_eq!(sets[0].set.name, "subaru-all");
            assert!(sets[0].set.models.is_empty());
        }
        // never for the simulated vehicle
        let mut none = Vec::new();
        add_stored(
            &mut none,
            Some(&dir),
            &profiles,
            Some("toyota"),
            Some(2025),
            None,
            Some(crate::sim::VIN),
        );
        assert!(none.is_empty());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), before);
        let bad = Found {
            repo: "Toy".into(),
            text: "404".into(),
        };
        assert!(keep(&dir, &bad).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn githubs_list_keeps_the_vehicles() {
        let l = listed(r#"[{"name": ".schemas"}, {"name": "SAEJ1979"}, {"name": "Toy-Truck"}]"#);
        assert_eq!(l, Ok(vec!["".into(), "".into(), "Toy-Truck".into()]));
        assert!(listed("{\"message\": \"limit\"}").is_err());
        assert_eq!(
            names("Toy", Some("Truck XL")),
            ["Toy-Truck-XL", "Toy-Truck", "Toy"]
        );
    }
}
