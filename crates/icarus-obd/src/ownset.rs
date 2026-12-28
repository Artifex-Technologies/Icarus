//! Module-data sets of my own (`moddata::user_dir`): finding one, reading its files as they are written, and writing a value
//! back into them. The command (`icarus data name`, `icarus data confirm`) and the window (the Module data card) both go
//! through here, so they keep to one set of rules. Nothing here asks the vehicle anything or writes to it.

use crate::labels::{self, Proposal};
use crate::moddata;
use icarus_core::moddata::{self as md, capture, ModuleDef, ValueDef};
use std::path::{Path, PathBuf};

/// A value named by `name_value`: the module file written, the module as read back, and where the value is in it.
#[derive(Clone, Debug)]
pub struct Named {
    pub set: String,
    pub path: PathBuf,
    pub module: ModuleDef,
    pub request: usize,
    pub id: String,
    /// The files as they were, where they held comments (`write_over`).
    pub before: Vec<PathBuf>,
}

/// The folder and the information of the set `set` in `root` (the user's data folder).
pub fn own_set(root: &Path, set: &str) -> Result<(PathBuf, md::SetInfo), String> {
    md::check_set_name(set)?;
    let dir = root.join(set);
    if !dir.join("set.toml").is_file() {
        return Err(format!(
            "no set {set:?} in {} (icarus data lists the sets; a built-in one is never changed)",
            root.display()
        ));
    }
    let (info, _, _) = moddata::read_dir(&dir)?;
    Ok((dir, info))
}

/// Where a set is from, after its name: "came from OBDb", "was written by hand".
pub fn origin(s: &md::Source) -> String {
    match s.from.as_str() {
        "hand" => "was written by hand".into(),
        from => format!("came from {from}"),
    }
}

/// The module files of the set's folder `dir` as they are written (without the names kept beside them), in order, and why
/// for each that cannot be read.
pub fn module_files(dir: &Path) -> Result<Files, String> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|x| format!("{}: {x}", dir.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension().is_some_and(|x| x == "toml")
                && !p.ends_with("set.toml")
                && !p.ends_with(moddata::OWN_NAMES)
        })
        .collect();
    paths.sort();
    let (mut read, mut unread) = (Vec::new(), Vec::new());
    for p in paths {
        let what = p.display().to_string();
        match std::fs::read_to_string(&p)
            .map_err(|x| format!("{what}: {x}"))
            .and_then(|t| md::parse_module(&t, &what))
        {
            Ok(m) => read.push((p, m)),
            Err(why) => unread.push(why),
        }
    }
    Ok((read, unread))
}

/// Module files read (each with its path), and why for each that could not be.
pub type Files = (Vec<(PathBuf, ModuleDef)>, Vec<String>);

/// What ends a message that something is not in a set: the files it may be in, had they been read.
pub fn unread_too(unread: &[String]) -> String {
    match unread {
        [] => String::new(),
        _ => format!(
            "\nnot looked in, as it cannot be read: {}",
            unread.join("\nand: ")
        ),
    }
}

/// Writes `text` over the file `path`, whole or not at all. Comments are not in what Icarus writes, so a file with any is
/// first kept beside it as it was ("7E0.toml.before-1"), and that copy's path given back.
pub fn write_over(path: &Path, text: &str) -> Result<Option<PathBuf>, String> {
    let e = |p: &Path, x: std::io::Error| format!("{}: {x}", p.display());
    let now = std::fs::read_to_string(path).map_err(|x| e(path, x))?;
    let commented = |l: &str| l.contains('#') && !text.contains(l);
    let before = now
        .lines()
        .map(str::trim)
        .any(commented)
        .then(|| moddata::before_path(path));
    if let Some(b) = &before {
        std::fs::copy(path, b).map_err(|x| e(b, x))?;
    }
    let tmp = path.with_extension("toml.new");
    std::fs::write(&tmp, text).map_err(|x| e(&tmp, x))?;
    std::fs::rename(&tmp, path).map_err(|x| e(path, x))?;
    Ok(before)
}

/// Writes `m` over its file `path` in the set's folder `dir` (`write_over`), checked as Icarus checks every module file
/// when it reads it, and brings the set's attribution up to date. Returns it as read back, and the copies kept of files
/// with comments.
pub fn write_module(
    dir: &Path,
    path: &Path,
    m: &mut ModuleDef,
) -> Result<(ModuleDef, Vec<PathBuf>), String> {
    let what = path.display().to_string();
    md::validate(m).map_err(|x| format!("{what}: {x}; nothing written"))?;
    let text = md::module_to_toml(m);
    // as Icarus will read it back
    let back = md::parse_module(&text, &what).map_err(|x| format!("{x}; nothing written"))?;
    let before = write_over(path, &text)?;
    let set = named_attribution(dir)?;
    Ok((back, before.into_iter().chain(set).collect()))
}

/// Brings the attribution of a set Icarus made from answers up to date with its naming (ICA-61): how many of its values are
/// named by hand. A hand-written attribution is left alone. Returns the copy kept of a set.toml with comments.
pub fn named_attribution(dir: &Path) -> Result<Option<PathBuf>, String> {
    let (mut info, modules, _) = moddata::read_dir(dir)?;
    let (named, total) = capture::naming_counts(&modules);
    let Some(now) = capture::attribution_named(&info.source.attribution, named, total) else {
        return Ok(None);
    };
    if now == info.source.attribution {
        return Ok(None);
    }
    info.source.attribution = now;
    write_over(&dir.join("set.toml"), &md::set_to_toml(&info))
}

/// The value ID a name gives: its letters and digits in capitals, every other run of characters an underscore, and a number
/// after it when the module has that ID already.
pub fn id_from(name: &str, taken: &[String]) -> String {
    let words: Vec<String> = name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_uppercase)
        .collect();
    let base = if words.is_empty() {
        "VALUE".to_string()
    } else {
        words.join("_")
    };
    let free = |id: &str| !taken.iter().any(|t| t.eq_ignore_ascii_case(id));
    if free(&base) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}_{n}"))
        .find(|id| free(id))
        .expect("some number is free")
}

/// What is said to confirm a proposal (`confirm`).
#[derive(Clone, Copy, Debug)]
pub struct Confirm<'a> {
    /// The set of mine the value goes in.
    pub set: &'a str,
    /// The list the proposal is kept in ("latest" as `icarus obd dbc` keeps them), and its number there, from 1.
    pub store: &'a str,
    pub n: usize,
    /// The proposal as it was shown, when it was: confirmed only while number `n` is still that one.
    pub shown: Option<&'a Proposal>,
    /// The name I typed. It is the confirmation, so there is no default.
    pub name: &'a str,
    /// The new value's ID, else one made from the name.
    pub id: Option<&'a str>,
}

/// Confirms a proposal kept in `dir` under the name I typed (ICA-129; ICA-73 from the window). The value is added to the
/// set, to the request its bytes answer, laid out as the proposal says and checked as every naming is (`write_module`);
/// then the proposal is marked. Refused, with nothing written: one about a broadcast frame, one that is not the one shown,
/// one read with another set of mine (another vehicle's, it may be), bytes a named value covers already (so confirming
/// twice adds nothing), bytes the set does not know the answer to have, and a set whose files are not Icarus's own. The new
/// value's ID is one no other set has for the module, nor any vehicle's checks (`checked`), which go by the ID alone.
/// Nothing is asked of the vehicle or written to it.
pub fn confirm(
    root: &Path,
    dir: &Path,
    checked: &dyn Fn(moddata::Place) -> Vec<String>,
    c: &Confirm,
    today: &str,
) -> Result<(Proposal, Named), String> {
    crate::guest::writes("a module-data set")?;
    let Confirm { set, store, n, .. } = *c;
    // as it is typed again
    let kept_as = match store {
        "latest" => String::new(),
        s => format!(" --store {s}"),
    };
    let p = labels::get_in(dir, store, n)?;
    if c.shown.is_some_and(|s| *s != p) {
        return Err(format!(
            "proposal {n} is another one now ({}): look at the list again",
            p.line()
        ));
    }
    if p.status == labels::DROPPED {
        return Err(format!(
            "proposal {n} is no longer made: its drive, read again, did not show it (icarus data proposals lists the rest)"
        ));
    }
    let f = p
        .field()
        .map_err(|why| format!("proposal {n} is {}\n{why}", p.line()))?;
    let name = c.name.trim();
    if name.is_empty() {
        return Err(format!(
            "proposal {n} is {}\nto confirm it, type its name: icarus data confirm {set} {n} --name TEXT{kept_as}",
            p.line()
        ));
    }
    let (mul, div, add) = match &p.scaling {
        None => (1.0, 1.0, 0.0),
        Some(s) => labels::layout(s, &p.unit).ok_or_else(|| {
            format!(
                "Icarus does not have the scaling {s:?}: lay the value out with icarus data name"
            )
        })?,
    };
    let (folder, info) = own_set(root, set)?;
    if !capture::made_here(&info.source) {
        return Err(format!(
            "{set} {}: its files are not Icarus's to add a value to. Confirm it in a set made from a capture or a sweep \
             that asks for the same (icarus import buslog, icarus obd discover)",
            origin(&info.source)
        ));
    }
    // a set of a database's cannot take it, and one that is gone cannot either: then SET is as I say
    if !p.set.is_empty()
        && p.set != set
        && own_set(root, &p.set).is_ok_and(|(_, i)| capture::made_here(&i.source))
    {
        return Err(format!(
            "proposal {n} was read with the set {}, not {set}: icarus data confirm {} {n} --name TEXT{kept_as}",
            p.set, p.set
        ));
    }
    let mut at: Vec<(PathBuf, ModuleDef, usize)> = Vec::new();
    let (files, unread) = module_files(&folder)?;
    for (path, m) in files {
        if m.module.label().eq_ignore_ascii_case(&f.module) {
            for (i, r) in m.requests.iter().enumerate() {
                if r.label().eq_ignore_ascii_case(&f.request) {
                    at.push((path.clone(), m.clone(), i));
                }
            }
        }
    }
    let (path, mut m, ri) = match at.len() {
        0 => {
            return Err(format!(
                "{set} does not ask {} for {}: confirm it in a set that does{}{}",
                f.module,
                f.request,
                if p.set.is_empty() || p.set == set {
                    String::new()
                } else {
                    format!(" (it was read with {})", p.set)
                },
                unread_too(&unread)
            ))
        }
        1 => at.remove(0),
        _ => {
            return Err(format!(
                "{set} asks {} for {} in more than one place (by model year, or in several files): add the value by hand \
                 to the one you mean, then icarus data check FILE.toml",
                f.module, f.request
            ))
        }
    };
    let r = &m.requests[ri];
    let field = f.byte..f.byte + f.bytes;
    // the bytes a value covers, as `naming::named_bytes` counts them
    let covers = |v: &ValueDef| {
        let bits = v.bit as usize + v.bits as usize;
        v.byte..v.byte + bits.div_ceil(8).max(1)
    };
    // as the set is shown: a name kept beside its files is one too
    let (_, shown, _) = moddata::read_dir(&folder)?;
    if let Some(v) = shown
        .iter()
        .filter(|o| moddata::place(o) == moddata::place(&m))
        .flat_map(|o| &o.requests)
        .filter(|o| (o.service, o.ident) == (r.service, r.ident))
        .flat_map(|o| &o.values)
        .filter(|v| !capture::placeholder(v))
        .find(|v| covers(v).start < field.end && field.start < covers(v).end)
    {
        return Err(format!(
            "{} is named already in {set}: {} ({}){}",
            p.place,
            v.name,
            v.id,
            // the whole answer under one name, not laid out yet
            if v.kind == md::ValueKind::Hex && covers(v).len() > field.len() {
                format!(
                    "; it stands for {} bytes: give it its own first (icarus data name {set} {} {} --name TEXT --byte N \
                     --bits 8)",
                    covers(v).len(),
                    f.module,
                    v.id
                )
            } else {
                String::new()
            }
        ));
    }
    let known = r
        .values
        .iter()
        .map(|v| covers(v).end)
        .chain(r.min_len)
        .chain(r.samples_data()?.iter().map(Vec::len))
        .chain(r.sample_data()?.map(|d| d.len()))
        .max()
        .unwrap_or(0);
    if field.end > known {
        return Err(format!(
            "{set} knows {known} byte(s) of that answer, and {} is past them",
            p.place
        ));
    }
    let ids = |m: &ModuleDef| -> Vec<String> {
        let values = m.requests.iter().flat_map(|r| &r.values);
        values.map(|v| v.id.clone()).collect()
    };
    let mut taken = ids(&m);
    taken.extend(checked(moddata::place(&m)));
    for d in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let d = d.path();
        if d != folder && d.join("set.toml").is_file() {
            for (_, o) in module_files(&d)?.0 {
                if moddata::place(&o) == moddata::place(&m) {
                    taken.extend(ids(&o));
                }
            }
        }
    }
    let id = match c.id {
        Some(id) if taken.iter().any(|t| t.eq_ignore_ascii_case(id)) => {
            return Err(format!(
                "a value of {} is called {id} already, in a set or in the values checked on a vehicle, and a check goes by \
                 the ID alone: give another --id",
                f.module
            ))
        }
        Some(id) => id.to_string(),
        None => id_from(name, &taken),
    };
    let bits = u16::try_from(f.bytes * 8).map_err(|_| format!("{}: too many bytes", p.place))?;
    let mut v = ValueDef::new(&id, name, f.byte, bits);
    (v.mul, v.div, v.add, v.unit) = (mul, div, add, p.unit.clone());
    v.note = format!(
        "named by hand on {today}, laid out as Icarus proposed it ({}){}; not checked",
        p.what,
        if p.set.is_empty() || p.set == set {
            String::new()
        } else {
            format!(" from reads with the set {}", p.set)
        }
    );
    let r = &mut m.requests[ri];
    r.min_len = r.min_len.max(Some(field.end));
    r.values.push(v);
    let (back, before) = write_module(&folder, &path, &mut m)?;
    let named = Named {
        set: set.to_string(),
        path,
        module: back,
        request: ri,
        id,
        before,
    };
    let p = labels::confirm_in(dir, store, n, &format!("{today} as {} in {set}", named.id))
        .map_err(|x| {
            format!(
                "{} is written in {set}, but the proposal could not be marked confirmed: {x}",
                named.id
            )
        })?;
    Ok((p, named))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_id_comes_from_the_name_typed() {
        assert_eq!(id_from("Engine speed", &[]), "ENGINE_SPEED");
        assert_eq!(id_from("  Tire 1 (LF), psi", &[]), "TIRE_1_LF_PSI");
        let taken = ["oil", "OIL_2"].map(String::from);
        assert_eq!(id_from("Oil", &taken), "OIL_3");
        assert_eq!(id_from("油", &[]), "VALUE");
    }
}
